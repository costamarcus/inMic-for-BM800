//! Marca InCube: a logo e a animação da primeira abertura.

use std::{f32::consts::PI, path::PathBuf, time::Instant};

use eframe::egui::{self, Align2, Color32, FontId, Painter, Pos2, Shape, Stroke, pos2, vec2};

use crate::{BACKGROUND, SOFT, TEXT};

/// Nome interno da janela, igual ao do atalho no Linux.
pub const ID: &str = "inmic";
pub const APP: &str = "inMic for BM800";
pub const COPYRIGHT: &str = "© 2026 InCube";

const OUTLINE: Color32 = Color32::from_rgb(139, 92, 246);
const TOP: Color32 = Color32::from_rgb(167, 139, 250);
const LEFT: Color32 = Color32::from_rgb(124, 58, 237);
const RIGHT: Color32 = Color32::from_rgb(37, 99, 235);

// Tempos da animação, em segundos.
const LANDED: f32 = 1.4;
const NAMED: f32 = 1.8;
const LEAVING: f32 = 2.6;
const END: f32 = 2.9;

/// Logo parada. `size` é a largura do quadro de 120 unidades do SVG.
pub fn logo(p: &Painter, center: Pos2, size: f32) {
    let unit = size / 120.0;
    outline(p, center, unit, 1.0, 1.0);
    cube(p, center, unit, PI / 4.0, 1.0);
}

/// Contorno do cubo maior; `part` diz quanto dele já foi traçado.
fn outline(p: &Painter, center: Pos2, unit: f32, part: f32, alpha: f32) {
    let corner = |i: usize| {
        let [x, y] = [[0, -54], [47, -27], [47, 27], [0, 54], [-47, 27], [-47, -27]][i % 6];
        center + vec2(x as f32, y as f32) * unit
    };
    let stroke = Stroke::new(7.0 * unit, OUTLINE.gamma_multiply(alpha));
    if part >= 1.0 {
        p.add(Shape::closed_line((0..6).map(corner).collect(), stroke));
        return;
    }
    let sides = part * 6.0;
    let whole = sides as usize;
    let mut points: Vec<Pos2> = (0..=whole).map(corner).collect();
    points.push(corner(whole).lerp(corner(whole + 1), sides.fract()));
    p.add(Shape::line(points, stroke));
}

/// Cubo menor em 3D, visto de cima. Com `yaw` de 45° fica igual ao da logo.
fn cube(p: &Painter, center: Pos2, unit: f32, yaw: f32, alpha: f32) {
    let half = 26.0 * unit * (3.0f32 / 8.0).sqrt();
    let (tilt_sin, tilt_cos) = (1.0 / 3f32.sqrt(), (2.0f32 / 3.0).sqrt());
    let (sin, cos) = yaw.sin_cos();
    // Gira no eixo vertical e projeta; o último valor é a proximidade da tela.
    let view = |[x, y, z]: [f32; 3]| {
        let (x, z) = (x * cos + z * sin, z * cos - x * sin);
        [x, -y * tilt_cos + z * tilt_sin, y * tilt_sin + z * tilt_cos]
    };
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 5] = [
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
        ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
    ];
    for (normal, u, v) in faces {
        let seen = view(normal);
        if seen[2] <= 0.001 {
            continue;
        }
        let color = if normal[1] > 0.0 {
            TOP
        } else {
            // A cor segue a direção da face: roxa à esquerda, azul à direita.
            let side = (seen[0] * std::f32::consts::FRAC_1_SQRT_2 + 0.5).clamp(0.0, 1.0);
            LEFT.lerp_to_gamma(RIGHT, side)
        };
        let points = [(1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (-1.0, 1.0)]
            .map(|(a, b)| {
                let at = view([0, 1, 2].map(|i| normal[i] + u[i] * a + v[i] * b));
                center + vec2(at[0], at[1]) * half
            })
            .to_vec();
        p.add(Shape::convex_polygon(points, color.gamma_multiply(alpha), Stroke::NONE));
    }
}

/// Animação mostrada só na primeira vez que o programa abre neste computador.
pub struct Intro {
    /// Começa no primeiro quadro desenhado, não na carga do programa.
    start: Option<Instant>,
}

impl Intro {
    pub fn first_time() -> Option<Self> {
        let seen = seen_file()?;
        (!seen.exists()).then_some(Self { start: None })
    }

    /// Desenha um quadro. Devolve `false` quando termina; um clique ou uma
    /// tecla pula.
    pub fn show(&mut self, ui: &mut egui::Ui) -> bool {
        let start = *self.start.get_or_insert_with(|| {
            if let Some(file) = seen_file() {
                let _ = file.parent().map(std::fs::create_dir_all);
                let _ = std::fs::write(file, "");
            }
            Instant::now()
        });
        let t = start.elapsed().as_secs_f32();
        let skip = ui.input(|i| {
            i.pointer.any_pressed()
                || i.events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, .. }))
        });
        if t >= END || skip {
            return false;
        }
        let area = ui.max_rect();
        let p = ui.painter().with_clip_rect(area);
        p.rect_filled(area, 0.0, BACKGROUND);
        draw(&p, area.center() - vec2(0.0, 50.0), t);
        ui.ctx().request_repaint();
        true
    }
}

fn draw(p: &Painter, center: Pos2, t: f32) {
    let ramp = |from: f32, to: f32| ((t - from) / (to - from)).clamp(0.0, 1.0);
    let smooth = |x: f32| x * x * (3.0 - 2.0 * x);
    let alpha = 1.0 - smooth(ramp(LEAVING, END));
    let unit = 1.6;

    outline(p, center, unit, smooth(ramp(0.0, 0.8)), alpha);
    // O cubo desce girando uma volta e meia e para na posição da logo.
    let move_left = (1.0 - ramp(0.2, LANDED)).powi(3);
    let place = center - vec2(0.0, 230.0 * move_left);
    let grown = unit * (1.0 + 0.8 * move_left);
    let shown = smooth(ramp(0.2, 0.5)) * alpha;
    cube(p, place, grown, PI / 4.0 - 3.0 * PI * move_left, shown);

    let name = smooth(ramp(LANDED - 0.1, NAMED));
    let below = pos2(center.x, center.y + 140.0 + 12.0 * (1.0 - name));
    let write = |at: Pos2, text: &str, size: f32, color: Color32| {
        let color = color.gamma_multiply(name * alpha);
        p.text(at, Align2::CENTER_CENTER, text, FontId::proportional(size), color);
    };
    write(below, APP, 30.0, TEXT);
    write(below + vec2(0.0, 34.0), "por InCube", 17.0, SOFT);
}

pub fn config_folder() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "InCube", "inMic")?;
    Some(dirs.config_dir().to_owned())
}

fn seen_file() -> Option<PathBuf> {
    Some(config_folder()?.join("abertura-vista"))
}
