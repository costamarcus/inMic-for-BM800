//! Ícone na bandeja do sistema: o cubo da InCube, com o estado do microfone.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
    mpsc::Sender,
};

use eframe::egui::{self, Color32};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::{ALERT, FAINT, PURPLE};

pub const NEEDS_EXTENSION: &str =
    "Seu sistema não mostra a bandeja. No GNOME, ative a extensão AppIndicator.";
pub const EXTENSION_URL: &str =
    "https://extensions.gnome.org/extension/615/appindicator-support/";

#[derive(Clone, Copy)]
pub enum Action {
    Show,
    Record,
    Mute,
    Quit,
}

#[derive(Clone, Copy, PartialEq)]
pub struct State {
    pub recording: bool,
    pub muted: bool,
    pub ready: bool,
}

pub struct Tray {
    icon: TrayIcon,
    record: MenuItem,
    mute: MenuItem,
    shown: Option<State>,
    /// Há uma área na tela que mostra o ícone.
    hosted: Arc<AtomicBool>,
}

impl Tray {
    pub fn new(ctx: &egui::Context, tx: Sender<Action>) -> Result<Self, Box<dyn std::error::Error>> {
        let show = MenuItem::new("Mostrar janela", true, None);
        let record = MenuItem::new("Gravar", false, None);
        let mute = MenuItem::new("Silenciar", true, None);
        let quit = MenuItem::new("Sair", true, None);
        let menu = Menu::new();
        let line = PredefinedMenuItem::separator;
        menu.append_items(&[&show, &line(), &record, &mute, &line(), &quit])?;

        let ids = [
            (show.id().clone(), Action::Show),
            (record.id().clone(), Action::Record),
            (mute.id().clone(), Action::Mute),
            (quit.id().clone(), Action::Quit),
        ];
        let (menu_tx, menu_ctx) = (tx.clone(), ctx.clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if let Some((_, action)) = ids.iter().find(|(id, _)| *id == e.id) {
                let _ = menu_tx.send(*action);
                menu_ctx.request_repaint(); // acorda a janela, mesmo minimizada
            }
        })));
        let click_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                let _ = tx.send(Action::Show);
                click_ctx.request_repaint();
            }
        }));

        let state = State { recording: false, muted: false, ready: false };
        let icon = TrayIconBuilder::new()
            .with_id("inmic")
            .with_title("inMic")
            .with_tooltip("inMic")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(tray_icon(state)?)
            .build()?;
        Ok(Self { icon, record, mute, shown: None, hosted: watch_host() })
    }

    /// Só assim a janela pode se esconder: sem ícone, não haveria como voltar.
    pub fn visible(&self) -> bool {
        self.hosted.load(Relaxed)
    }

    /// Reflete o estado no ícone e no menu, só quando algo muda.
    pub fn update(&mut self, state: State) {
        if self.shown == Some(state) {
            return;
        }
        self.shown = Some(state);
        self.record.set_text(if state.recording { "Parar gravação" } else { "Gravar" });
        self.record.set_enabled(state.ready);
        self.mute.set_text(if state.muted { "Ativar microfone" } else { "Silenciar" });
        let tip = match (state.recording, state.muted) {
            (true, true) => "inMic: gravando, mudo",
            (true, false) => "inMic: gravando",
            (false, true) => "inMic: mudo",
            (false, false) => "inMic",
        };
        let _ = self.icon.set_tooltip(Some(tip));
        if let Ok(icon) = tray_icon(state) {
            let _ = self.icon.set_icon(Some(icon));
        }
    }
}

fn tray_icon(state: State) -> Result<Icon, tray_icon::BadIcon> {
    let size = if cfg!(windows) { 32 } else { 64 };
    Icon::from_rgba(draw(size, state), size, size)
}

/// No Windows a bandeja sempre existe.
#[cfg(windows)]
fn watch_host() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(true))
}

/// No Linux depende do ambiente. O GNOME puro, por exemplo, precisa da extensão
/// AppIndicator. Confere sempre, porque a barra pode abrir depois ou reiniciar.
#[cfg(not(windows))]
fn watch_host() -> Arc<AtomicBool> {
    let hosted = Arc::new(AtomicBool::new(false));
    let shared = Arc::downgrade(&hosted);
    std::thread::spawn(move || {
        let Ok(bus) = zbus::blocking::Connection::session() else { return };
        while let Some(hosted) = shared.upgrade() {
            let name = "org.kde.StatusNotifierWatcher";
            let property = (name, "IsStatusNotifierHostRegistered");
            let answer = bus.call_method(
                Some(name),
                "/StatusNotifierWatcher",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &property,
            );
            let found = answer.is_ok_and(|a| {
                a.body().deserialize::<zbus::zvariant::Value>().is_ok_and(|v| v == true.into())
            });
            hosted.store(found, Relaxed);
            drop(hosted);
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    });
    hosted
}

pub fn window_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/inmic.png")).unwrap_or_default()
}

/// Desenha o cubo em RGBA: cinza no mudo, com uma bolinha rosa ao gravar.
fn draw(size: u32, state: State) -> Vec<u8> {
    use egui::{Pos2, pos2};
    let segment = |p: Pos2, a: Pos2, b: Pos2| {
        let t = ((p - a).dot(b - a) / (b - a).length_sq()).clamp(0.0, 1.0);
        p.distance(a + t * (b - a))
    };
    let outline = [(0.0, -54.0), (47.0, -27.0), (47.0, 27.0), (0.0, 54.0), (-47.0, 27.0), (-47.0, -27.0)]
        .map(|(x, y)| pos2(x, y));
    let paint = |c: Color32| if state.muted { FAINT.lerp_to_gamma(c, 0.12) } else { c };
    let dot = pos2(36.0, 36.0);
    let color_at = |p: Pos2| -> Option<Color32> {
        if state.recording {
            let d = p.distance(dot);
            if d < 21.0 {
                return Some(ALERT);
            } else if d < 27.0 {
                return None; // um respiro em volta da bolinha
            }
        }
        if state.muted && segment(p, pos2(-44.0, -44.0), pos2(44.0, 44.0)) < 5.5 {
            return Some(Color32::WHITE);
        }
        if (0..6).any(|i| segment(p, outline[i], outline[(i + 1) % 6]) < 5.0) {
            return Some(paint(PURPLE.lerp_to_gamma(Color32::WHITE, 0.15)));
        }
        // O cubo de dentro: a face de cima e as duas laterais.
        let (x, y) = (p.x.abs(), p.y);
        let slope = x * 14.0 / 24.0;
        if x <= 24.0 && y >= slope - 28.0 && y <= -slope {
            Some(paint(Color32::from_rgb(185, 162, 255)))
        } else if x <= 24.0 && y > -slope && y <= 28.0 - slope {
            let side = if p.x < 0.0 { Color32::from_rgb(131, 68, 240) } else { Color32::from_rgb(47, 116, 255) };
            Some(paint(side))
        } else {
            None
        }
    };
    const SUB: u32 = 4; // 4 x 4 pontos por pixel, para bordas suaves
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut hits) = ([0u32; 3], 0u32);
            for i in 0..SUB * SUB {
                let at = |v: u32, s: u32| {
                    ((v as f32 + (s as f32 + 0.5) / SUB as f32) / size as f32 - 0.5) * 120.0
                };
                if let Some(c) = color_at(pos2(at(x, i % SUB), at(y, i / SUB))) {
                    sum[0] += c.r() as u32;
                    sum[1] += c.g() as u32;
                    sum[2] += c.b() as u32;
                    hits += 1;
                }
            }
            let n = hits.max(1);
            out.extend(sum.map(|v| (v / n) as u8));
            out.push((hits * 255 / (SUB * SUB)) as u8);
        }
    }
    out
}
