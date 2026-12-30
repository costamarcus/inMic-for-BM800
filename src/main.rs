#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod brand;
mod character;
#[cfg(target_os = "linux")]
mod desktop;
mod dsp;
mod effects;
mod instance;
mod live;
mod playback;
mod preview;
mod recorder;
mod store;
mod tray;
mod update;
mod virtual_mic;
mod voice;

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::Ordering::Relaxed,
        mpsc::{Receiver, channel},
    },
    time::{Duration, Instant},
};

use audio::{Capture, Mic};
use brand::Intro;
use character::{KNOBS, PRESETS};
use dsp::{GAIN_MAX_DB, GAIN_MIN_DB, Shared, linear_to_db};
use effects::Effect;
use eframe::egui::{self, Color32, RichText};
use instance::Instance;
use live::Monitor;
use playback::Playback;
use preview::Preview;
use recorder::Event;
use tray::{Action, Tray};
use update::Updater;
use virtual_mic::VirtualMic;

const BACKGROUND: Color32 = Color32::from_rgb(17, 16, 31);
const PANEL: Color32 = Color32::from_rgb(23, 22, 42);
const SURFACE: Color32 = Color32::from_rgb(35, 33, 60);
const SURFACE_HOVER: Color32 = Color32::from_rgb(48, 45, 82);
const PURPLE: Color32 = Color32::from_rgb(139, 82, 246);
const BLUE: Color32 = Color32::from_rgb(64, 145, 255);
const BLUE_DEEP: Color32 = Color32::from_rgb(42, 84, 190);
const TEXT: Color32 = Color32::from_rgb(233, 231, 250);
const SOFT: Color32 = Color32::from_rgb(168, 163, 204);
const FAINT: Color32 = Color32::from_rgb(112, 107, 150);
const ALERT: Color32 = Color32::from_rgb(255, 122, 162);
const MAIN_WIDTH: f32 = 360.0;
const PANEL_WIDTH: f32 = 360.0;
const METER_FLOOR_DB: f32 = -60.0;

fn main() -> eframe::Result {
    if std::env::args().any(|a| a == "--diagnostico") {
        let report = audio::diagnostics();
        println!("{report}");
        // No Windows o programa não tem terminal, então também salva em arquivo.
        #[cfg(windows)]
        let _ = std::fs::write("diagnostico.txt", report);
        return Ok(());
    }
    let Some(instance) = Instance::claim() else {
        return Ok(()); // a janela que já estava aberta vai aparecer
    };
    #[cfg(target_os = "linux")]
    desktop::register();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(brand::APP)
            .with_app_id(brand::ID)
            .with_inner_size([MAIN_WIDTH, 610.0])
            .with_icon(tray::window_icon())
            .with_min_inner_size([340.0, 610.0]),
        #[cfg(target_os = "linux")]
        event_loop_builder: Some(Box::new(prefer_x11)),
        ..Default::default()
    };
    let updater = Updater::default();
    let for_app = updater.clone();
    let result = eframe::run_native(brand::APP, options, Box::new(|cc| {
        theme(&cc.egui_ctx);
        Ok(Box::new(App::new(&cc.egui_ctx, for_app, &instance)))
    }));
    // Antes de abrir a versão nova, para ela não achar que esta continua aberta.
    drop(instance);
    if let update::State::Ready(ready) = updater.state()
        && let Err(e) = update::finish(&ready)
    {
        eprintln!("Não foi possível atualizar: {e}");
        #[cfg(windows)]
        show_error(&format!("Não foi possível atualizar: {e}"));
    }
    #[cfg(windows)]
    if let Err(e) = &result {
        show_error(&format!("Não foi possível abrir a janela: {e}"));
    }
    result
}

/// No Windows não há terminal: sem este aviso, o programa sumiria sem explicação.
#[cfg(windows)]
fn show_error(text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(owner: *mut std::ffi::c_void, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    const ICON_ERROR: u32 = 0x10;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, title) = (wide(text), wide("inMic: erro"));
    // SAFETY: os dois textos terminam em zero e continuam vivos durante a chamada.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), ICON_ERROR) };
}

/// No Wayland um programa não pode restaurar a própria janela minimizada, o que
/// o ícone da bandeja precisa fazer. Pelo X11 (XWayland) isso funciona.
#[cfg(target_os = "linux")]
fn prefer_x11(builder: &mut eframe::EventLoopBuilder<eframe::UserEvent>) {
    use winit::platform::x11::EventLoopBuilderExtX11;
    if std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()) {
        builder.with_x11();
    }
}

/// O que o painel lateral mostra.
#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Voices,
    Effects,
    Tuning,
}

struct App {
    updater: Updater,
    /// Janela com as novidades da versão nova.
    news: bool,
    tab: Tab,
    /// Ajustes como estão no disco.
    stored: String,
    last_store: Instant,
    tray: Option<Tray>,
    actions: Receiver<Action>,
    /// A janela está só na bandeja.
    hidden: bool,
    was_minimized: bool,
    host: cpal::Host,
    mics: Vec<Mic>,
    selected: Option<String>,
    capture: Option<Capture>,
    shared: Arc<Shared>,
    recording: bool,
    folder: PathBuf,
    last_saved: Option<PathBuf>,
    message: Option<(String, bool)>, // texto, é erro
    level_db: f32,
    clip_until: Option<Instant>,
    last_check: Instant,
    tuning: bool, // painel de ajustes e efeitos, à direita
    monitor: Option<Monitor>,
    preview: Option<Preview>,
    playback: Option<Playback>,
    virtual_mic: Option<VirtualMic>,
    intro: Option<Intro>,
}

impl App {
    fn new(ctx: &egui::Context, updater: Updater, instance: &Instance) -> Self {
        let (tx, actions) = channel();
        let (show, wake) = (tx.clone(), ctx.clone());
        instance.listen(move || {
            let _ = show.send(Action::Show);
            wake.request_repaint();
        });
        let shared = Arc::<Shared>::default();
        store::load(&shared);
        updater.check(true);
        let folder = directories::UserDirs::new()
            .map(|d| d.audio_dir().or(d.document_dir()).unwrap_or(d.home_dir()).to_owned())
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Microfone");
        let mut app = Self {
            updater,
            news: false,
            tab: Tab::Voices,
            stored: store::to_text(&shared),
            last_store: Instant::now(),
            // Sem bandeja no sistema, o programa funciona do mesmo jeito.
            tray: Tray::new(ctx, tx).inspect_err(|e| eprintln!("Bandeja indisponível: {e}")).ok(),
            actions,
            hidden: false,
            was_minimized: false,
            host: audio::host(),
            mics: vec![],
            selected: None,
            capture: None,
            shared,
            recording: false,
            folder,
            last_saved: None,
            message: None,
            level_db: METER_FLOOR_DB,
            clip_until: None,
            last_check: Instant::now(),
            tuning: false,
            monitor: None,
            preview: None,
            playback: None,
            virtual_mic: None,
            intro: Intro::first_time(),
        };
        virtual_mic::remove_leftovers();
        app.refresh();
        app
    }

    /// Atualiza a lista e mantém o microfone atual se ele ainda existir.
    fn refresh(&mut self) {
        self.message = None;
        match audio::list(&self.host) {
            Ok(mics) => self.mics = mics,
            Err(e) => {
                self.mics.clear();
                self.message = Some((format!("Não foi possível listar os microfones: {e}"), true));
            }
        }
        let exists = |id: &String| self.mics.iter().any(|m| m.id == *id);
        let id = self
            .selected
            .clone()
            .filter(exists)
            .or_else(|| audio::default_id(&self.host).filter(exists))
            .or_else(|| self.mics.first().map(|m| m.id.clone()));
        match id {
            Some(id) => self.select(id),
            None => {
                self.close_capture();
                self.selected = None;
            }
        }
    }

    fn select(&mut self, id: String) {
        self.close_capture();
        if let Some(mic) = self.mics.iter().find(|m| m.id == id) {
            match Capture::open(mic, &self.shared) {
                Ok(c) => {
                    self.capture = Some(c);
                    virtual_mic::pin_capture(&id);
                }
                Err(e) => self.message = Some((e, true)),
            }
        }
        self.selected = Some(id);
        if let (Some(v), Some(c)) = (&mut self.virtual_mic, &self.capture)
            && let Err(e) = v.attach(&self.host, c)
        {
            self.virtual_mic = None;
            self.message = Some((e, true));
        }
    }

    fn set_virtual_mic(&mut self, on: bool) {
        self.message = None;
        self.virtual_mic = None;
        if on {
            match VirtualMic::start(&self.host, self.capture.as_ref()) {
                Ok(v) => {
                    self.virtual_mic = Some(v);
                    if let Some(id) = &self.selected {
                        virtual_mic::pin_capture(id);
                    }
                }
                Err(e) => self.message = Some((e, true)),
            }
        }
    }

    /// Fecha a captura. Uma gravação em andamento é salva antes.
    fn close_capture(&mut self) {
        self.preview = None;
        self.monitor = None;
        if let Some(Capture { recorder, stream, .. }) = self.capture.take() {
            drop(stream);
            for e in recorder.finish() {
                self.on_event(e);
            }
        }
        self.recording = false;
        self.level_db = METER_FLOOR_DB;
    }

    fn on_event(&mut self, event: Event) {
        self.recording = false;
        self.message = Some(match event {
            Event::Saved { path, lost } => {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.last_saved = Some(path);
                if lost == 0 {
                    (format!("Gravação salva: {name}"), false)
                } else {
                    (format!("{name} foi salva, mas perdeu {lost} amostras."), true)
                }
            }
            Event::Failed(e) => (e, true),
        });
    }

    fn toggle_recording(&mut self) {
        let Some(c) = &self.capture else { return };
        if self.recording {
            c.recorder.stop();
        } else {
            let name = chrono::Local::now().format("Gravação %Y-%m-%d %H-%M-%S.wav").to_string();
            c.recorder.start(self.folder.join(name));
            self.playback = None; // para não gravar o próprio som
            self.message = None;
            self.recording = true;
        }
    }

    /// Ao minimizar, a janela sai da barra de tarefas e fica só na bandeja.
    fn follow_minimize(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let minimized = ctx.input(|i| i.viewport().minimized) == Some(true);
        let now = minimized && !self.was_minimized;
        self.was_minimized = minimized;
        if !now || self.hidden {
            return;
        }
        if self.tray.as_ref().is_some_and(Tray::visible) {
            self.hidden = true;
            self.message.take_if(|(text, _)| text == tray::NEEDS_EXTENSION);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            #[cfg(target_os = "linux")]
            desktop::withdraw(frame);
            #[cfg(not(target_os = "linux"))]
            let _ = frame;
        } else {
            self.message = Some((tray::NEEDS_EXTENSION.into(), false));
        }
    }

    /// Guarda os ajustes no disco quando mudaram.
    fn store(&mut self) {
        self.last_store = Instant::now();
        let text = store::to_text(&self.shared);
        if text != self.stored {
            store::save(&text);
            self.stored = text;
        }
    }

    fn poll(&mut self, dt: f32) {
        if self.last_store.elapsed() > Duration::from_secs(3) {
            self.store();
        }
        if let Some(p) = &self.playback {
            if p.failed() {
                self.message = Some(("A saída de som parou de funcionar.".into(), true));
            }
            if p.failed() || p.finished() {
                self.playback = None;
            }
        }
        if self.virtual_mic.as_ref().is_some_and(VirtualMic::failed) {
            self.virtual_mic = None;
            self.message = Some(("O microfone virtual parou. Ligue de novo.".into(), true));
        }
        if self.monitor.as_ref().is_some_and(Monitor::failed) {
            self.monitor = None;
            self.message = Some(("A saída de som parou de funcionar.".into(), true));
        }
        let Some(c) = &mut self.capture else { return };
        if let Some(p) = &mut self.preview
            && let Err(e) = p.poll(c, &self.shared)
        {
            self.preview = None;
            self.message = Some((e, true));
        }
        let mut error = c.error();
        // No Linux, o servidor de som passa a captura para outro microfone sem
        // avisar quando o atual é desconectado. Por isso confere a cada 2 s.
        if cfg!(target_os = "linux") && self.last_check.elapsed() > Duration::from_secs(2) {
            self.last_check = Instant::now();
            if let Some(id) = &self.selected
                && let Ok(mics) = audio::list(&self.host)
                && !mics.iter().any(|m| m.id == *id)
            {
                error = Some(audio::DISCONNECTED.into());
            }
        }
        let event = c.recorder.poll();
        let peak_db = linear_to_db(self.shared.take_peak());
        // Sobe na hora e desce 30 dB por segundo.
        self.level_db = peak_db.max(self.level_db - 30.0 * dt).clamp(METER_FLOOR_DB, 0.0);
        if self.shared.take_clipped() {
            self.clip_until = Some(Instant::now() + Duration::from_secs(1));
        }
        if let Some(e) = event {
            self.on_event(e);
        }
        if let Some(e) = error {
            let was_recording = self.recording;
            self.close_capture();
            let extra = if was_recording { " O que já estava gravado foi salvo." } else { "" };
            self.message = Some((format!("{e}{extra}"), true));
        }
    }

    fn mic_menu(&mut self, ui: &mut egui::Ui) {
        let current = self
            .mics
            .iter()
            .find(|m| Some(&m.id) == self.selected.as_ref())
            .map_or("Nenhum microfone encontrado".to_owned(), |m| m.name.clone());
        let (mut chosen, mut refresh) = (None, false);
        ui.add_enabled_ui(!self.recording, |ui| {
            egui::ComboBox::from_id_salt("mic")
                .width(ui.available_width())
                .truncate()
                .selected_text(current)
                .show_ui(ui, |ui| {
                    for m in &self.mics {
                        let on = Some(&m.id) == self.selected.as_ref();
                        if ui.selectable_label(on, &m.name).clicked() && !on {
                            chosen = Some(m.id.clone());
                        }
                    }
                    ui.separator();
                    refresh = ui.selectable_label(false, "Atualizar lista").clicked();
                });
        });
        if refresh {
            self.refresh();
        } else if let Some(id) = chosen {
            self.message = None;
            self.select(id);
        }
    }

    /// Botão de gravar, com o nível do som desenhado como um anel em volta.
    fn dial(&mut self, ui: &mut egui::Ui, muted: bool, clipping: bool) {
        let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(188.0), egui::Sense::hover());
        let center = rect.center();
        let ring = 86.0;
        let enabled = self.capture.is_some();
        let button = egui::Rect::from_center_size(center, egui::Vec2::splat(116.0));
        let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
        let response = ui.interact(button, ui.scope_id().with("gravar"), sense);
        let label = if self.recording { "Parar gravação" } else { "Gravar" };
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Button, enabled, label)
        });

        // O anel começa embaixo à esquerda e dá três quartos de volta.
        let level = 1.0 - self.level_db / METER_FLOOR_DB;
        let point = |t: f32| {
            let angle = std::f32::consts::PI * (0.75 + 1.5 * t);
            center + ring * egui::Vec2::angled(angle)
        };
        let p = ui.painter();
        const STEPS: usize = 120;
        let track: Vec<_> = (0..=STEPS).map(|i| point(i as f32 / STEPS as f32)).collect();
        p.add(egui::Shape::line(track, egui::Stroke::new(6.0, SURFACE)));
        for i in 0..(level * STEPS as f32).round() as usize {
            let t = i as f32 / STEPS as f32;
            let color = match () {
                _ if muted => FAINT,
                _ if clipping => ALERT,
                _ => BLUE.lerp_to_gamma(PURPLE, t),
            };
            // Os trechos se sobrepõem um pouco para o anel não ter emendas.
            let end = point((t + 1.6 / STEPS as f32).min(1.0));
            p.line_segment([point(t), end], egui::Stroke::new(6.0, color));
        }

        let fill = match () {
            _ if !enabled => SURFACE,
            _ if response.hovered() => PURPLE.lerp_to_gamma(Color32::WHITE, 0.12),
            _ => PURPLE,
        };
        p.circle_filled(center, 58.0, fill);
        if response.has_focus() {
            p.circle_stroke(center, 64.0, egui::Stroke::new(2.0, BLUE));
        }
        let ink = if enabled { Color32::WHITE } else { FAINT };
        if self.recording {
            let square = egui::Rect::from_center_size(center, egui::Vec2::splat(30.0));
            p.rect_filled(square, 6.0, ink);
        } else {
            p.circle_filled(center, 16.0, ink);
        }
        if response.on_hover_text(label).clicked() {
            self.toggle_recording();
        }
    }

    fn gain(&self, ui: &mut egui::Ui) {
        let mut gain = self.shared.gain_db.get();
        ui.horizontal(|ui| {
            ui.label("Ganho");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let value = RichText::new(match gain {
                    0.0 => "0 dB".to_owned(),
                    g => format!("{g:+.1} dB"),
                }).color(TEXT);
                let reset = egui::Button::new(value).frame(false);
                if ui.add(reset).on_hover_text("Clique para voltar a 0 dB").clicked() {
                    gain = 0.0;
                }
            });
        });
        ui.spacing_mut().slider_width = ui.available_width();
        ui.add(
            egui::Slider::new(&mut gain, GAIN_MIN_DB..=GAIN_MAX_DB)
                .step_by(0.5)
                .show_value(false)
                .trailing_fill(true),
        );
        self.shared.gain_db.set(gain);
    }

    fn voice_row(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let on = &self.shared.voice.on;
            let mut value = on.load(Relaxed);
            if switch(ui, &mut value, "Melhorar voz").changed() {
                on.store(value, Relaxed);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut button = egui::Button::new("Vozes e efeitos");
                if self.tuning {
                    button = button.fill(BLUE_DEEP);
                }
                if ui.add(button).clicked() {
                    self.toggle_tuning(ui.ctx());
                }
            });
        });
    }

    /// Abre ou fecha o painel, alargando a janela para a direita.
    fn toggle_tuning(&mut self, ctx: &egui::Context) {
        self.tuning = !self.tuning;
        let mut size = ctx.content_rect().size();
        if self.tuning {
            size.x += PANEL_WIDTH;
        } else {
            size.x = (size.x - PANEL_WIDTH).max(MAIN_WIDTH);
            self.preview = None;
            self.monitor = None;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }

    /// Original, masculina ou feminina, e as cinco vozes de cada.
    fn voices_tab(&mut self, ui: &mut egui::Ui) {
        let c = &self.shared.voice.character;
        let chosen = c.preset();
        let group = chosen.map(|i| PRESETS[i].female);
        row(ui, |ui| {
            ui.label(RichText::new("Voz").color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (name, value) in [("Feminina", Some(true)), ("Masculina", Some(false)), ("Minha", None)] {
                    if option(ui, name, group == value) && group != value {
                        let first = value.map(|f| PRESETS.iter().position(|p| p.female == f));
                        let n = first.flatten().map_or(0, |i| i + 1);
                        c.chosen.store(n as u8, Relaxed);
                    }
                }
            });
        });
        let Some(chosen) = chosen else {
            ui.add_space(8.0);
            ui.label("Sua voz, sem transformação. Escolha Masculina ou Feminina para ver as vozes prontas.");
            return;
        };
        let names: Vec<_> =
            (0..PRESETS.len()).filter(|&i| PRESETS[i].female == PRESETS[chosen].female).collect();
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.columns(names.len(), |cols| {
            for (ui, &i) in cols.iter_mut().zip(&names) {
                if chip(ui, PRESETS[i].name, i == chosen) {
                    c.chosen.store(i as u8 + 1, Relaxed);
                }
            }
        });
        let knobs = &c.knobs[chosen];
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            ui.label(PRESETS[chosen].about);
            let changed = knobs.iter().any(|k| (k.get() - 0.5).abs() > 0.001);
            if changed {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let text = RichText::new("Restaurar").color(BLUE);
                    let button = egui::Button::new(text).frame(false);
                    if ui.add(button).on_hover_text("Volta a voz ao jeito original").clicked() {
                        knobs.iter().for_each(|k| k.set(0.5));
                    }
                });
            }
        });
        for (name, knob) in KNOBS.iter().zip(knobs) {
            tune(ui, name, knob, 0.0..=1.0, 0.01, percent);
        }
    }

    fn effects_tab(&mut self, ui: &mut egui::Ui) {
        let setting = &self.shared.voice.effect;
        let current = Effect::from_u8(setting.load(Relaxed));
        for line in Effect::ALL.chunks(3) {
            ui.columns(3, |cols| {
                for (ui, &effect) in cols.iter_mut().zip(line) {
                    if chip(ui, effect.name(), effect == current) {
                        setting.store(effect as u8, Relaxed);
                    }
                }
            });
        }
        ui.add_enabled_ui(current != Effect::None, |ui| {
            tune(ui, "Intensidade", &self.shared.voice.effect_amount, 0.0..=1.0, 0.01, percent);
        });
        ui.label("O efeito entra depois da voz escolhida.");
    }

    fn monitor_row(&mut self, ui: &mut egui::Ui) {
        let mut on = self.monitor.is_some();
        ui.add_enabled_ui(self.capture.is_some(), |ui| {
            if switch(ui, &mut on, "Ouvir minha voz ao vivo").changed() {
                self.set_monitor(on);
            }
        });
        ui.label("Use fones: com caixas de som, dá microfonia.");
    }

    fn set_monitor(&mut self, on: bool) {
        self.monitor = None;
        if let (true, Some(c)) = (on, &self.capture) {
            self.message = None;
            self.preview = None;
            self.playback = None;
            match Monitor::start(c) {
                Ok(m) => self.monitor = Some(m),
                Err(e) => self.message = Some((e, true)),
            }
        }
    }

    fn virtual_row(&mut self, ui: &mut egui::Ui) {
        let mut on = self.virtual_mic.is_some();
        if switch(ui, &mut on, "Usar em outros programas").changed() {
            self.set_virtual_mic(on);
        }
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        ui.columns(3, |cols| {
            let tabs = [("Vozes", Tab::Voices), ("Efeitos", Tab::Effects), ("Ajustes", Tab::Tuning)];
            for (ui, (name, tab)) in cols.iter_mut().zip(tabs) {
                if heading(ui, name, self.tab == tab) {
                    self.tab = tab;
                }
            }
        });
        ui.add_space(6.0);
        // A parte de baixo não muda de lugar ao trocar de aba.
        let size = egui::vec2(ui.available_width(), 372.0);
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(size);
            match self.tab {
                Tab::Voices => self.voices_tab(ui),
                Tab::Effects => self.effects_tab(ui),
                Tab::Tuning => self.tuning_tab(ui),
            }
        });
        self.monitor_row(ui);
        ui.add_space(4.0);
        self.preview_controls(ui);
    }

    fn tuning_tab(&mut self, ui: &mut egui::Ui) {
        let v = &self.shared.voice;
        let rate = self.capture.as_ref().map_or(48_000, |c| c.sample_rate);
        let db = |x: f32| if x == 0.0 { "0 dB".into() } else { format!("{x:+.0} dB") };
        let eq = -voice::EQ_RANGE_DB..=voice::EQ_RANGE_DB;
        ui.add_enabled_ui(voice::denoise_supported(rate), |ui| {
            tune(ui, "Reduzir ruído", &v.noise, 0.0..=1.0, 0.01, percent);
        })
        .response
        .on_disabled_hover_text("Este microfone não trabalha em 44,1 ou 48 kHz.");
        tune(ui, "Nivelar volume", &v.compressor, 0.0..=1.0, 0.01, percent);
        tune(ui, "Graves", &v.low_db, eq.clone(), 1.0, db);
        tune(ui, "Médios", &v.mid_db, eq.clone(), 1.0, db);
        tune(ui, "Agudos", &v.high_db, eq, 1.0, db);
        let mut cut = v.low_cut.load(Relaxed);
        row(ui, |ui| {
            if switch(ui, &mut cut, "Cortar ronco e batidas na mesa").changed() {
                v.low_cut.store(cut, Relaxed);
            }
        });
    }

    fn preview_controls(&mut self, ui: &mut egui::Ui) {
        let wide = |ui: &mut egui::Ui, text: &str, fill: Color32| {
            let size = egui::vec2(ui.available_width(), 38.0);
            let text = RichText::new(text).color(Color32::WHITE);
            ui.vertical_centered(|ui| ui.add(egui::Button::new(text).fill(fill).min_size(size)))
                .inner
                .clicked()
        };
        match &self.preview {
            None => {
                let ready = self.capture.is_some();
                let mut start = false;
                ui.add_enabled_ui(ready, |ui| start = wide(ui, "Comparar antes e depois", SURFACE));
                ui.label("Grava 5 segundos e repete, sem salvar.");
                if start && let Some(c) = &mut self.capture {
                    self.message = None;
                    self.playback = None;
                    self.monitor = None;
                    self.preview = Some(Preview::start(c));
                }
            }
            Some(p @ Preview::Listening { .. }) => {
                let left = p.seconds_left().unwrap_or(0).max(1);
                if wide(ui, &format!("Fale agora: {left} s"), BLUE_DEEP) {
                    self.preview = None;
                }
                ui.label("Clique para cancelar.");
            }
            Some(Preview::Playing { after, .. }) => {
                let on = after.load(Relaxed);
                let mut stop = false;
                ui.columns(3, |c| {
                    if wide(&mut c[0], "Antes", if on { SURFACE } else { PURPLE }) {
                        after.store(false, Relaxed);
                    }
                    if wide(&mut c[1], "Depois", if on { PURPLE } else { SURFACE }) {
                        after.store(true, Relaxed);
                    }
                    stop = wide(&mut c[2], "Parar", SURFACE);
                });
                ui.label("Mexa nos ajustes e ouça a diferença na hora.");
                if stop {
                    self.preview = None;
                }
            }
        }
    }

    fn actions(&mut self, ui: &mut egui::Ui, muted: bool) {
        ui.columns(3, |cols| {
            let wide = |ui: &mut egui::Ui, enabled: bool, text: &str, on: bool| {
                let mut b = egui::Button::new(text).min_size(egui::vec2(ui.available_width(), 34.0));
                if on {
                    b = b.fill(BLUE_DEEP);
                }
                ui.vertical_centered(|ui| ui.add_enabled(enabled, b)).inner
            };
            let text = if muted { "Ativar" } else { "Silenciar" };
            if wide(&mut cols[0], true, text, muted).clicked() {
                self.shared.muted.store(!muted, Relaxed);
            }
            let playing = self.playback.is_some();
            let can_play = self.last_saved.is_some() && !self.recording;
            let text = if playing { "Parar" } else { "Ouvir" };
            if wide(&mut cols[1], can_play, text, playing)
                .on_hover_text("Toca a última gravação")
                .clicked()
            {
                self.toggle_playback();
            }
            if wide(&mut cols[2], true, "Pasta", false)
                .on_hover_text(self.folder.display().to_string())
                .clicked()
            {
                self.open_folder();
            }
        });
    }

    /// Toca dentro do programa, sem depender de outro aplicativo instalado.
    fn toggle_playback(&mut self) {
        if self.playback.take().is_some() {
            return;
        }
        let Some(path) = &self.last_saved else { return };
        self.monitor = None;
        match Playback::start(path) {
            Ok(p) => {
                self.playback = Some(p);
                self.message = None;
            }
            Err(e) => self.message = Some((e, true)),
        }
    }

    /// Direitos à esquerda e versão à direita, que também procura atualização.
    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            let (mark, _) = ui.allocate_exact_size(egui::vec2(18.0, 20.0), egui::Sense::hover());
            brand::logo(ui.painter(), mark.center(), 18.0);
            ui.label(RichText::new(brand::COPYRIGHT).size(12.0).color(FAINT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (text, color) = match self.updater.state() {
                    update::State::Idle => (format!("Versão {}", update::VERSION), FAINT),
                    update::State::Checking => ("Procurando…".into(), FAINT),
                    update::State::Latest => (format!("Versão {}, a mais nova", update::VERSION), FAINT),
                    update::State::Available(r) => (format!("Atualizar para {}", r.version), BLUE),
                    update::State::Downloading(_, p) => (format!("Baixando {}", percent(p)), BLUE),
                    update::State::Ready(_) => ("Atualizando…".into(), BLUE),
                    update::State::Failed(_) => ("Atualização falhou".into(), ALERT),
                };
                let button = egui::Button::new(RichText::new(text).size(12.0).color(color)).frame(false);
                if ui.add(button).on_hover_text("Procurar atualização").clicked() {
                    match self.updater.state() {
                        update::State::Idle | update::State::Latest => self.updater.check(false),
                        update::State::Checking | update::State::Ready(_) => {}
                        _ => self.news = true,
                    }
                }
            });
        });
    }

    /// Novidades da versão nova e o botão de atualizar.
    fn news_window(&mut self, ctx: &egui::Context) {
        let state = self.updater.state();
        if let update::State::Ready(_) = state
            && !self.recording
        {
            // A troca acontece em `main`, depois que tudo aqui foi fechado.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if !self.news {
            return;
        }
        let frame = egui::Frame::new().fill(PANEL).corner_radius(16.0).inner_margin(20.0);
        let modal = egui::Modal::new(egui::Id::unique("novidades")).frame(frame).show(ctx, |ui| {
            ui.set_width(280.0);
            let title = |ui: &mut egui::Ui, text: &str| {
                ui.label(RichText::new(text).size(18.0).color(TEXT));
            };
            match &state {
                update::State::Available(r) | update::State::Downloading(r, _) => {
                    title(ui, &format!("Versão {}", r.version));
                    let height = 300.0;
                    egui::ScrollArea::vertical().max_height(height).show(ui, |ui| notes(ui, &r.notes));
                    ui.add_space(8.0);
                    if let update::State::Downloading(_, p) = &state {
                        ui.add(egui::ProgressBar::new(*p).fill(PURPLE).text(percent(*p)));
                        ui.label("O inMic fecha e abre de novo no final.");
                    } else {
                        if self.recording {
                            ui.label("Pare a gravação para atualizar.");
                        }
                        ui.columns(2, |c| {
                            if chip(&mut c[0], "Depois", false) {
                                self.news = false;
                            }
                            let update = c[1].add_enabled_ui(!self.recording, |ui| {
                                chip(ui, "Atualizar agora", true)
                            });
                            if update.inner {
                                self.updater.download(r.clone());
                            }
                        });
                    }
                }
                update::State::Failed(e) => {
                    title(ui, "Não deu para atualizar");
                    ui.label(e);
                    ui.hyperlink_to("Baixar pela página do GitHub", update::PAGE);
                    ui.columns(2, |c| {
                        if chip(&mut c[0], "Fechar", false) {
                            self.news = false;
                        }
                        if chip(&mut c[1], "Tentar de novo", true) {
                            self.updater.check(false);
                        }
                    });
                }
                update::State::Checking => {
                    ui.label("Procurando atualização…");
                }
                _ => self.news = false,
            }
        });
        if modal.should_close() {
            self.news = false;
        }
    }

    fn open_folder(&mut self) {
        let opened = std::fs::create_dir_all(&self.folder)
            .and_then(|_| open::that_detached(&self.folder));
        if let Err(e) = opened {
            eprintln!("Não foi possível abrir a pasta: {e}");
            let text = format!("Não consegui abrir a pasta. Ela fica em {}", self.folder.display());
            self.message = Some((text, true));
        }
    }
}

/// Mostra as notas da release: títulos, itens e texto corrido.
fn notes(ui: &mut egui::Ui, text: &str) {
    for line in text.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
        let clean = line.replace("**", "").replace('`', "");
        if clean.starts_with('#') {
            ui.add_space(6.0);
            ui.label(RichText::new(clean.trim_start_matches('#').trim()).color(TEXT));
        } else if let Some(item) = clean.trim_start().strip_prefix("- ") {
            ui.label(format!("• {item}"));
        } else {
            ui.label(clean);
        }
    }
}

fn percent(x: f32) -> String {
    format!("{:.0}%", x * 100.0)
}

/// Faixa arredondada que agrupa um ajuste.
fn row(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(BACKGROUND).corner_radius(12.0).inner_margin(egui::Margin::symmetric(14, 4)).show(ui, |ui| {
        let size = egui::vec2(ui.available_width(), 40.0);
        ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_size(size);
            add(ui);
        });
    });
}

/// Uma das opções lado a lado de uma linha.
fn option(ui: &mut egui::Ui, name: &str, on: bool) -> bool {
    let (fill, ink) = if on { (SURFACE_HOVER, TEXT) } else { (Color32::TRANSPARENT, SOFT) };
    let mut button = egui::Button::new(RichText::new(name).color(ink)).selected(on);
    button = button.fill(fill).min_size(egui::vec2(0.0, 32.0));
    ui.spacing_mut().button_padding.x = 9.0;
    ui.add(button).clicked()
}

/// Botão que ocupa a coluna toda e fica roxo quando escolhido.
fn chip(ui: &mut egui::Ui, name: &str, on: bool) -> bool {
    let size = egui::vec2(ui.available_width(), 34.0);
    ui.spacing_mut().button_padding.x = 2.0;
    let ink = if on { Color32::WHITE } else { TEXT };
    let button = egui::Button::new(RichText::new(name).color(ink))
        .fill(if on { PURPLE } else { SURFACE })
        .min_size(size);
    ui.vertical_centered(|ui| ui.add(button)).inner.clicked()
}

/// Aba do painel, com um traço embaixo da atual.
fn heading(ui: &mut egui::Ui, name: &str, on: bool) -> bool {
    let size = egui::vec2(ui.available_width(), 34.0);
    let text = RichText::new(name).color(if on { TEXT } else { SOFT });
    let button = egui::Button::new(text).fill(Color32::TRANSPARENT).min_size(size);
    let r = ui.vertical_centered(|ui| ui.add(button)).inner;
    if on {
        let y = r.rect.bottom() + 1.0;
        let x = egui::Rangef::point(r.rect.center().x).expand(22.0);
        ui.painter().hline(x, y, egui::Stroke::new(2.0, PURPLE));
    }
    r.clicked()
}

/// Uma linha com nome, controle e valor. Dois cliques voltam ao meio.
fn tune(
    ui: &mut egui::Ui,
    name: &str,
    target: &dsp::AtomicF32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    show: impl Fn(f32) -> String,
) {
    row(ui, |ui| {
        let left = egui::Layout::left_to_right(egui::Align::Center);
        ui.allocate_ui_with_layout(egui::vec2(98.0, 40.0), left, |ui| {
            ui.set_min_width(98.0);
            ui.label(RichText::new(name).color(TEXT));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut value = target.get();
            let width = 48.0;
            let (area, _) = ui.allocate_exact_size(egui::vec2(width, 40.0), egui::Sense::hover());
            if ticks(ui, name, &mut value, range, step) {
                target.set(value);
            }
            let font = egui::FontId::proportional(14.0);
            let at = area.right_center();
            let ink = if ui.is_enabled() { TEXT } else { FAINT };
            ui.painter().text(at, egui::Align2::RIGHT_CENTER, show(value), font, ink);
        });
    });
}

/// Controle deslizante com marcações. Devolve se o valor mudou.
fn ticks(
    ui: &mut egui::Ui,
    name: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
) -> bool {
    let (min, max) = (*range.start(), *range.end());
    let size = egui::vec2(ui.available_width(), 36.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
    let inner = rect.shrink2(egui::vec2(6.0, 0.0));
    let before = *value;
    if response.double_clicked() {
        *value = (min + max) / 2.0;
    } else if let Some(p) = response.interact_pointer_pos().filter(|_| response.dragged() || response.clicked()) {
        *value = egui::remap_clamp(p.x, inner.x_range(), min..=max);
        response.request_focus();
    }
    if response.has_focus() {
        // As setas mexem no valor em vez de mudar de controle.
        ui.memory_mut(|m| {
            let filter = egui::EventFilter { horizontal_arrows: true, ..Default::default() };
            m.set_focus_lock_filter(response.id, filter);
        });
        let by = |key| ui.input(|i| i.num_presses(key)) as f32;
        let jump = (step * 5.0).min((max - min) / 20.0).max(step);
        *value += jump * (by(egui::Key::ArrowRight) - by(egui::Key::ArrowLeft));
    }
    *value = ((*value / step).round() * step).clamp(min, max);
    response.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), *value as f64, name));

    let t = egui::remap(*value, min..=max, 0.0..=1.0);
    let x = egui::lerp(inner.x_range(), t);
    let y = rect.center().y;
    let p = ui.painter();
    const COUNT: usize = 11;
    for i in 0..COUNT {
        let at = egui::lerp(inner.x_range(), i as f32 / (COUNT - 1) as f32);
        // As marcações perto do valor ficam mais claras.
        let near = (1.0 - (at - x).abs() / (inner.width() * 0.35)).clamp(0.0, 1.0);
        let color = SURFACE_HOVER.lerp_to_gamma(SOFT, near);
        p.vline(at, egui::Rangef::point(y).expand(7.0), egui::Stroke::new(1.5, color));
    }
    let hot = response.hovered() || response.dragged() || response.has_focus();
    let tall = if hot { 26.0 } else { 23.0 };
    let pill = egui::Rect::from_center_size(egui::pos2(x, y), egui::vec2(8.0, tall));
    let color = if ui.is_enabled() { BLUE.lerp_to_gamma(PURPLE, t) } else { FAINT };
    p.rect_filled(pill, 4.0, color);
    if response.has_focus() {
        p.rect_stroke(pill.expand(2.0), 6.0, egui::Stroke::new(1.0, BLUE), egui::StrokeKind::Outside);
    }
    *value != before
}

/// Chave liga e desliga, com o texto ao lado.
fn switch(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = ui.painter().layout_no_wrap(label.to_owned(), font, TEXT);
    let size = egui::vec2(38.0 + 10.0 + text.size().x, 28.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, label)
    });
    let t = ui.ctx().animate_bool(response.id, *on);
    let track = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - 10.0),
        egui::vec2(38.0, 20.0),
    );
    let p = ui.painter();
    p.rect_filled(track, 10.0, SURFACE_HOVER.lerp_to_gamma(PURPLE, t));
    if response.has_focus() {
        p.rect_stroke(track, 10.0, egui::Stroke::new(1.5, BLUE), egui::StrokeKind::Outside);
    }
    let x = egui::lerp(track.left() + 10.0..=track.right() - 10.0, t);
    p.circle_filled(egui::pos2(x, track.center().y), 7.0, Color32::WHITE);
    let at = egui::pos2(track.right() + 10.0, rect.center().y - text.size().y / 2.0);
    p.galley(at, text, TEXT);
    response
}

fn theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 8.0);
        for font in style.text_styles.values_mut() {
            font.size = font.size.max(14.0);
        }
        let v = &mut style.visuals;
        v.panel_fill = BACKGROUND;
        v.window_fill = SURFACE;
        v.window_stroke = egui::Stroke::NONE;
        v.extreme_bg_color = SURFACE;
        v.selection.bg_fill = BLUE_DEEP;
        v.selection.stroke = egui::Stroke::new(1.0, TEXT);
        let w = &mut v.widgets;
        for (state, fill, text) in [
            (&mut w.noninteractive, SURFACE, SOFT),
            (&mut w.inactive, SURFACE, TEXT),
            (&mut w.hovered, SURFACE_HOVER, Color32::WHITE),
            (&mut w.active, SURFACE_HOVER, Color32::WHITE),
            (&mut w.open, SURFACE_HOVER, Color32::WHITE),
        ] {
            state.weak_bg_fill = fill;
            state.bg_fill = fill;
            state.bg_stroke = egui::Stroke::NONE;
            state.fg_stroke = egui::Stroke::new(1.0, text);
            state.corner_radius = 10.into();
            state.expansion = 0.0;
        }
        // Contorno visível para quem navega pelo teclado.
        w.active.bg_stroke = egui::Stroke::new(1.5, BLUE);
        w.hovered.bg_stroke = egui::Stroke::new(1.0, FAINT);
    });
}

impl eframe::App for App {
    /// Roda mesmo com a janela minimizada, quando `ui` não é chamada.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.poll(ctx.input(|i| i.stable_dt).min(0.2));
        self.follow_minimize(ctx, frame);
        while let Ok(action) = self.actions.try_recv() {
            match action {
                Action::Show => {
                    self.hidden = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                Action::Record => self.toggle_recording(),
                Action::Mute => {
                    self.shared.muted.fetch_xor(true, Relaxed);
                }
                Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }
        if let Some(tray) = &mut self.tray {
            tray.update(tray::State {
                recording: self.recording,
                muted: self.shared.muted.load(Relaxed),
                ready: self.capture.is_some(),
            });
        }
        ctx.request_repaint_after(Duration::from_millis(33));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if let Some(intro) = &mut self.intro {
            if intro.show(ui) {
                return;
            }
            self.intro = None;
        }
        let muted = self.shared.muted.load(Relaxed);
        let clipping = self.clip_until.is_some_and(|t| t > Instant::now());
        let frame = egui::Frame::new().fill(BACKGROUND).inner_margin(24.0);
        // Enquanto a janela ainda não alargou, o painel espera.
        if self.tuning && ui.available_width() > MAIN_WIDTH + PANEL_WIDTH - 60.0 {
            egui::Panel::right("ajustes")
                .exact_size(PANEL_WIDTH)
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(PANEL).inner_margin(24.0))
                .show(ui, |ui| self.side_panel(ui));
        }
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            self.mic_menu(ui);
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                self.dial(ui, muted, clipping);
                let seconds = match (&self.capture, &self.playback) {
                    (Some(c), _) if self.recording => c.recorder.seconds() as u64,
                    (_, Some(p)) => p.seconds(),
                    _ => 0,
                };
                let time = format!("{:02}:{:02}", seconds / 60, seconds % 60);
                let active = self.recording || self.playback.is_some();
                let color = if active { TEXT } else { FAINT };
                ui.label(RichText::new(time).size(28.0).color(color));
                let hint = format!("Nos outros programas, escolha o microfone \"{}\"", virtual_mic::NAME);
                // Uma linha só para avisos; os que pedem ação vêm primeiro.
                let (text, color) = match &self.message {
                    Some((text, true)) => (text.as_str(), ALERT),
                    _ if muted && self.virtual_mic.is_some() => {
                        ("Mudo: nada é gravado nem enviado", SOFT)
                    }
                    _ if muted => ("Mudo: a gravação fica em silêncio", SOFT),
                    _ if clipping => ("Som estourando. Baixe o ganho.", ALERT),
                    Some((text, false)) => (text.as_str(), SOFT),
                    None if self.virtual_mic.is_some() && !self.recording => (hint.as_str(), SOFT),
                    None => ("", SOFT),
                };
                ui.allocate_ui(egui::vec2(ui.available_width(), 54.0), |ui| {
                    ui.set_min_height(54.0);
                    ui.label(RichText::new(text).color(color));
                    if text == virtual_mic::NEEDS_CABLE {
                        ui.hyperlink_to("Baixar o VB-CABLE", virtual_mic::CABLE_URL);
                    } else if text == tray::NEEDS_EXTENSION {
                        ui.hyperlink_to("Abrir a extensão", tray::EXTENSION_URL);
                    }
                });
            });
            self.gain(ui);
            ui.add_space(6.0);
            self.voice_row(ui);
            self.virtual_row(ui);
            ui.add_space(8.0);
            self.actions(ui, muted);
            ui.add_space(4.0);
            self.footer(ui);
        });
        self.news_window(ui.ctx());
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.virtual_mic = None; // devolve o microfone padrão do sistema
        self.close_capture();
        self.store();
    }
}
