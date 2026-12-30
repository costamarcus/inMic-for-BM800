#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod audio;
mod dsp;
mod recorder;

use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};

use audio::{Capture, Mic};
use dsp::{GAIN_MAX_DB, GAIN_MIN_DB, Shared, linear_to_db};
use eframe::egui::{self, Color32, RichText};
use recorder::Event;

const RED: Color32 = Color32::from_rgb(214, 64, 69);
const YELLOW: Color32 = Color32::from_rgb(226, 178, 60);
const GREEN: Color32 = Color32::from_rgb(70, 170, 105);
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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([480.0, 440.0])
            .with_min_inner_size([400.0, 400.0]),
        ..Default::default()
    };
    eframe::run_native("Microfone", options, Box::new(|_| Ok(Box::new(App::new()))))
}

struct App {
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
}

impl App {
    fn new() -> Self {
        let folder = directories::UserDirs::new()
            .map(|d| d.audio_dir().or(d.document_dir()).unwrap_or(d.home_dir()).to_owned())
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Microfone");
        let mut app = Self {
            host: audio::host(),
            mics: vec![],
            selected: None,
            capture: None,
            shared: Arc::default(),
            recording: false,
            folder,
            last_saved: None,
            message: None,
            level_db: METER_FLOOR_DB,
            clip_until: None,
            last_check: Instant::now(),
        };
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
                Ok(c) => self.capture = Some(c),
                Err(e) => self.message = Some((e, true)),
            }
        }
        self.selected = Some(id);
    }

    /// Fecha a captura. Uma gravação em andamento é salva antes.
    fn close_capture(&mut self) {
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
            self.message = None;
            self.recording = true;
        }
    }

    fn poll(&mut self, dt: f32) {
        let Some(c) = &self.capture else { return };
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

    fn meter(&self, ui: &mut egui::Ui, muted: bool) {
        let size = egui::vec2(ui.available_width(), 22.0);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let p = ui.painter();
        p.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
        let color = match self.level_db {
            _ if muted => Color32::GRAY,
            l if l > -3.0 => RED,
            l if l > -12.0 => YELLOW,
            _ => GREEN,
        };
        let mut bar = rect;
        bar.set_width(rect.width() * (1.0 - self.level_db / METER_FLOOR_DB));
        p.rect_filled(bar, 4.0, color);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.poll(ui.input(|i| i.stable_dt).min(0.2));
        ui.ctx().request_repaint_after(Duration::from_millis(33));
        egui::CentralPanel::default().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.spacing_mut().button_padding = egui::vec2(12.0, 7.0);

            ui.horizontal(|ui| {
                let current = self
                    .mics
                    .iter()
                    .find(|m| Some(&m.id) == self.selected.as_ref())
                    .map_or("Nenhum microfone encontrado".to_owned(), |m| m.name.clone());
                let mut chosen = None;
                ui.add_enabled_ui(!self.recording, |ui| {
                    egui::ComboBox::from_id_salt("mic")
                        .width(ui.available_width() - 110.0)
                        .truncate()
                        .selected_text(current)
                        .show_ui(ui, |ui| {
                            for m in &self.mics {
                                let on = Some(&m.id) == self.selected.as_ref();
                                if ui.selectable_label(on, &m.name).clicked() && !on {
                                    chosen = Some(m.id.clone());
                                }
                            }
                        });
                    if ui.button("Atualizar").clicked() {
                        self.refresh();
                    }
                });
                if let Some(id) = chosen {
                    self.message = None;
                    self.select(id);
                }
            });

            let mut muted = self.shared.muted.load(Relaxed);
            ui.horizontal(|ui| {
                ui.label("Nível");
                if muted {
                    ui.colored_label(RED, "Mudo: a gravação fica em silêncio");
                } else if self.clip_until.is_some_and(|t| t > Instant::now()) {
                    ui.colored_label(RED, "Som estourando. Baixe o ganho.");
                } else if self.capture.is_some() {
                    ui.weak(format!("{:.0} dB", self.level_db));
                }
            });
            self.meter(ui, muted);

            ui.horizontal(|ui| {
                ui.label("Ganho");
                let mut gain = self.shared.gain_db.get();
                ui.spacing_mut().slider_width = (ui.available_width() - 170.0).max(80.0);
                let slider = egui::Slider::new(&mut gain, GAIN_MIN_DB..=GAIN_MAX_DB)
                    .suffix(" dB")
                    .fixed_decimals(1);
                if ui.add(slider).changed() {
                    self.shared.gain_db.set(gain);
                }
                if ui.button("Zerar").clicked() {
                    self.shared.gain_db.set(0.0);
                }
            });

            ui.horizontal(|ui| {
                let text = if muted { "Ativar microfone" } else { "Silenciar" };
                if ui.button(text).clicked() {
                    muted = !muted;
                    self.shared.muted.store(muted, Relaxed);
                }
                let (text, fill) = if self.recording {
                    ("Parar gravação", ui.visuals().widgets.inactive.weak_bg_fill)
                } else {
                    ("Gravar", RED)
                };
                let text = RichText::new(text).strong().color(if self.recording {
                    ui.visuals().strong_text_color()
                } else {
                    Color32::WHITE
                });
                let button = egui::Button::new(text).fill(fill);
                if ui.add_enabled(self.capture.is_some(), button).clicked() {
                    self.toggle_recording();
                }
                if self.recording && let Some(c) = &self.capture {
                    let s = c.recorder.seconds() as u64;
                    ui.colored_label(RED, format!("Gravando {:02}:{:02}", s / 60, s % 60));
                }
            });

            ui.separator();
            if let Some((text, is_error)) = &self.message {
                let color = if *is_error { RED } else { GREEN };
                ui.colored_label(color, text);
            }
            ui.horizontal(|ui| {
                if let Some(path) = &self.last_saved
                    && ui.button("Ouvir a última").clicked()
                    && let Err(e) = open::that_detached(path)
                {
                    self.message = Some((format!("Não foi possível abrir: {e}"), true));
                }
                if ui.button("Abrir pasta").clicked() {
                    let r = std::fs::create_dir_all(&self.folder)
                        .and_then(|_| open::that_detached(&self.folder));
                    if let Err(e) = r {
                        self.message = Some((format!("Não foi possível abrir: {e}"), true));
                    }
                }
            });
            ui.weak(format!("Pasta: {}", self.folder.display()));
            if let Some(c) = &self.capture {
                ui.weak(format!("WAV mono, 24 bits, {} Hz", c.sample_rate));
            }
        });
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.close_capture();
    }
}
