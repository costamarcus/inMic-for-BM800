//! Ícone na bandeja do sistema, com o mesmo desenho usado na janela.

use std::sync::{
    Arc,
    mpsc::{Receiver, channel},
};

use eframe::egui::{self, Color32};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use crate::{ALERT, FAINT, PURPLE};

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
    actions: Receiver<Action>,
}

impl Tray {
    pub fn new(ctx: &egui::Context) -> Result<Self, Box<dyn std::error::Error>> {
        let show = MenuItem::new("Mostrar janela", true, None);
        let record = MenuItem::new("Gravar", false, None);
        let mute = MenuItem::new("Silenciar", true, None);
        let quit = MenuItem::new("Sair", true, None);
        let menu = Menu::new();
        let line = PredefinedMenuItem::separator;
        menu.append_items(&[&show, &line(), &record, &mute, &line(), &quit])?;

        let (tx, actions) = channel();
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
            .with_id("microfone")
            .with_title("Microfone")
            .with_tooltip("Microfone")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(tray_icon(state)?)
            .build()?;
        Ok(Self { icon, record, mute, shown: None, actions })
    }

    pub fn next_action(&self) -> Option<Action> {
        self.actions.try_recv().ok()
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
            (true, true) => "Microfone: gravando, mudo",
            (true, false) => "Microfone: gravando",
            (false, true) => "Microfone: mudo",
            (false, false) => "Microfone",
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

pub fn window_icon() -> egui::IconData {
    let state = State { recording: false, muted: false, ready: true };
    egui::IconData { rgba: draw(128, state), width: 128, height: 128 }
}

/// Desenha o microfone em RGBA: roxo, rosa ao gravar, cinza e riscado no mudo.
fn draw(size: u32, state: State) -> Vec<u8> {
    use egui::{Pos2, pos2};
    let back = match (state.recording, state.muted) {
        (true, _) => ALERT,
        (false, true) => FAINT,
        (false, false) => PURPLE,
    };
    let segment = |p: Pos2, a: Pos2, b: Pos2| {
        let t = ((p - a).dot(b - a) / (b - a).length_sq()).clamp(0.0, 1.0);
        p.distance(a + t * (b - a))
    };
    let color_at = |p: Pos2| -> Option<Color32> {
        if p.distance(pos2(0.5, 0.5)) > 0.5 {
            return None;
        }
        if state.muted {
            let d = segment(p, pos2(0.27, 0.27), pos2(0.73, 0.73));
            if d < 0.035 {
                return Some(Color32::WHITE);
            } else if d < 0.075 {
                return Some(back);
            }
        }
        let body = segment(p, pos2(0.5, 0.3), pos2(0.5, 0.46)) < 0.105;
        let cradle = p.y > 0.46 && (p.distance(pos2(0.5, 0.46)) - 0.19).abs() < 0.03;
        let stem = segment(p, pos2(0.5, 0.66), pos2(0.5, 0.77)) < 0.03;
        let white = body || cradle || stem;
        Some(if white { Color32::WHITE } else { back })
    };
    const SUB: u32 = 4; // 4 x 4 pontos por pixel, para bordas suaves
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut hits) = ([0u32; 3], 0u32);
            for i in 0..SUB * SUB {
                let at = |v: u32, s: u32| (v as f32 + (s as f32 + 0.5) / SUB as f32) / size as f32;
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
