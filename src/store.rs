//! Guarda os ajustes entre uma abertura e outra, num arquivo `nome=valor`.
//! O mudo não é guardado, para ninguém abrir o programa sem som sem saber.

use std::{path::PathBuf, sync::atomic::Ordering::Relaxed};

use crate::{
    brand,
    character::PRESETS,
    dsp::{AtomicF32, GAIN_MAX_DB, GAIN_MIN_DB, Shared},
    effects::Effect,
    voice::EQ_RANGE_DB,
};

fn file() -> Option<PathBuf> {
    Some(brand::config_folder()?.join("ajustes"))
}

/// Cada número guardado, com seu nome e limites.
fn numbers(s: &Shared) -> Vec<(String, &AtomicF32, f32, f32)> {
    let v = &s.voice;
    let eq = EQ_RANGE_DB;
    let mut all = vec![
        ("ganho".to_owned(), &s.gain_db, GAIN_MIN_DB, GAIN_MAX_DB),
        ("ruido".to_owned(), &v.noise, 0.0, 1.0),
        ("nivelar".to_owned(), &v.compressor, 0.0, 1.0),
        ("graves".to_owned(), &v.low_db, -eq, eq),
        ("medios".to_owned(), &v.mid_db, -eq, eq),
        ("agudos".to_owned(), &v.high_db, -eq, eq),
        ("intensidade".to_owned(), &v.effect_amount, 0.0, 1.0),
        ("meu-tom".to_owned(), &v.character.own_pitch, 0.0, 450.0),
    ];
    for (preset, knobs) in PRESETS.iter().zip(&v.character.knobs) {
        for (i, knob) in knobs.iter().enumerate() {
            all.push((format!("{}-{i}", preset.name), knob, 0.0, 1.0));
        }
    }
    all
}

pub fn to_text(s: &Shared) -> String {
    let v = &s.voice;
    let mut text = format!(
        "melhorar={}\ncortar-ronco={}\nefeito={}\nvoz={}\n",
        v.on.load(Relaxed) as u8,
        v.low_cut.load(Relaxed) as u8,
        v.effect.load(Relaxed),
        v.character.chosen.load(Relaxed),
    );
    for (name, value, ..) in numbers(s) {
        text += &format!("{name}={}\n", value.get());
    }
    text
}

/// Ignora o que não entende, para aceitar arquivos de outras versões.
fn apply(text: &str, s: &Shared) {
    let v = &s.voice;
    let numbers = numbers(s);
    for (name, value) in text.lines().filter_map(|l| l.split_once('=')) {
        let Ok(value) = value.parse::<f32>() else { continue };
        if !value.is_finite() {
            continue;
        }
        match name {
            "melhorar" => v.on.store(value != 0.0, Relaxed),
            "cortar-ronco" => v.low_cut.store(value != 0.0, Relaxed),
            "efeito" => v.effect.store(Effect::from_u8(value as u8) as u8, Relaxed),
            "voz" if value as usize <= PRESETS.len() => {
                v.character.chosen.store(value as u8, Relaxed)
            }
            _ => {
                if let Some((_, target, min, max)) = numbers.iter().find(|n| n.0 == name) {
                    target.set(value.clamp(*min, *max));
                }
            }
        }
    }
}

pub fn load(s: &Shared) {
    if let Some(text) = file().and_then(|f| std::fs::read_to_string(f).ok()) {
        apply(&text, s);
    }
}

pub fn save(text: &str) {
    let Some(file) = file() else { return };
    // Grava ao lado e troca, para nunca deixar um arquivo pela metade.
    let part = file.with_extension("parte");
    let saved = std::fs::create_dir_all(file.parent().unwrap_or(&file))
        .and_then(|_| std::fs::write(&part, text))
        .and_then(|_| std::fs::rename(&part, &file));
    if let Err(e) = saved {
        eprintln!("Não consegui guardar os ajustes: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_every_setting() {
        let a = Shared::default();
        a.voice.character.chosen.store(7, Relaxed);
        a.voice.on.store(false, Relaxed);
        a.voice.effect.store(Effect::Echo as u8, Relaxed);
        for (i, (_, value, min, max)) in numbers(&a).into_iter().enumerate() {
            value.set(min + (max - min) * (i as f32 * 0.37).fract());
        }
        let b = Shared::default();
        apply(&to_text(&a), &b);
        assert_eq!(to_text(&a), to_text(&b));
    }

    #[test]
    fn ignores_nonsense() {
        let s = Shared::default();
        let before = to_text(&s);
        apply("voz=99\nganho=NaN\nqualquer=1\nsem valor\nruido=abc\n", &s);
        assert_eq!(to_text(&s), before);
        apply("ganho=900", &s);
        assert_eq!(s.gain_db.get(), GAIN_MAX_DB);
    }
}
