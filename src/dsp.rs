//! Tratamento do áudio, amostra por amostra. Nada aqui aloca memória nem
//! bloqueia, porque roda dentro do callback de áudio.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use crate::voice::{Settings, Voice};

pub const GAIN_MIN_DB: f32 = -20.0;
pub const GAIN_MAX_DB: f32 = 30.0;

pub fn db_to_linear(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

pub fn linear_to_db(v: f32) -> f32 {
    20.0 * v.max(1e-6).log10()
}

/// Um `f32` compartilhado entre a interface e o callback de áudio.
#[derive(Default)]
pub struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub fn new(v: f32) -> Self {
        Self(AtomicU32::new(v.to_bits()))
    }
    pub fn set(&self, v: f32) {
        self.0.store(v.to_bits(), Relaxed)
    }
    pub fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Relaxed))
    }
    /// Guarda o maior valor. Só vale para números não negativos, cuja ordem
    /// é a mesma da representação em bits.
    fn raise_to(&self, v: f32) {
        self.0.fetch_max(v.to_bits(), Relaxed);
    }
    fn take(&self) -> f32 {
        f32::from_bits(self.0.swap(0, Relaxed))
    }
}

/// Controles e medidores que a interface e o áudio compartilham.
pub struct Shared {
    pub gain_db: AtomicF32,
    pub muted: AtomicBool,
    pub voice: Settings,
    peak: AtomicF32,
    clipped: AtomicBool,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            gain_db: AtomicF32::new(0.0),
            muted: AtomicBool::new(false),
            voice: Settings::default(),
            peak: AtomicF32::default(),
            clipped: AtomicBool::new(false),
        }
    }
}

impl Shared {
    /// Maior pico desde a última leitura, já tratado e antes do mudo.
    pub fn take_peak(&self) -> f32 {
        self.peak.take()
    }
    pub fn take_clipped(&self) -> bool {
        self.clipped.swap(false, Relaxed)
    }
}

pub struct Processor {
    gain: f32,
    mute: f32,
    smoothing: f32,
    voice: Voice,
}

impl Processor {
    pub fn new(sample_rate: u32, shared: &Shared) -> Self {
        Self {
            gain: db_to_linear(shared.gain_db.get()),
            mute: if shared.muted.load(Relaxed) { 0.0 } else { 1.0 },
            // Transição de cerca de 5 ms, para mudar ganho e mudo sem estalos.
            smoothing: 1.0 - (-1.0 / (0.005 * sample_rate as f32)).exp(),
            voice: Voice::new(sample_rate, &shared.voice),
        }
    }

    /// Junta os canais em mono e aplica ganho, melhoria da voz e mudo.
    /// Entrega o som original e o resultado de cada amostra.
    pub fn process(
        &mut self,
        input: impl Iterator<Item = f32>,
        channels: usize,
        shared: &Shared,
        mut out: impl FnMut(f32, f32),
    ) {
        let gain_target = db_to_linear(shared.gain_db.get());
        let mute_target = if shared.muted.load(Relaxed) { 0.0 } else { 1.0 };
        self.voice.update(&shared.voice);
        let mut peak = 0f32;
        let mut clipped = false;
        let (mut sum, mut count) = (0f32, 0usize);
        for sample in input {
            sum += sample;
            count += 1;
            if count < channels {
                continue;
            }
            let mono = sum / channels as f32;
            (sum, count) = (0.0, 0);
            self.gain += (gain_target - self.gain) * self.smoothing;
            self.mute += (mute_target - self.mute) * self.smoothing;
            if mute_target == 0.0 && self.mute < 1e-4 {
                self.mute = 0.0; // silêncio de verdade
            }
            let v = self.voice.run(mono * self.gain);
            peak = peak.max(v.abs());
            // O limitador da melhoria segura o ganho alto, mas não recupera o
            // que já chegou estourado do microfone.
            clipped |= mono.abs() >= 0.999 || v.abs() >= 1.0;
            out(mono, v.clamp(-1.0, 1.0) * self.mute);
        }
        shared.peak.raise_to(peak);
        if clipped {
            shared.clipped.store(true, Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sem a melhoria da voz, para testar só ganho e mudo.
    fn plain() -> Shared {
        let s = Shared::default();
        s.voice.on.store(false, Relaxed);
        s
    }

    fn run(p: &mut Processor, s: &Shared, input: &[f32], ch: usize) -> Vec<f32> {
        let mut out = vec![];
        p.process(input.iter().copied(), ch, s, |_, v| out.push(v));
        out
    }

    #[test]
    fn gain_reaches_requested_value() {
        let s = plain();
        let mut p = Processor::new(48000, &s);
        s.gain_db.set(6.0206);
        let out = run(&mut p, &s, &[0.1; 48000], 1);
        assert!((out.last().unwrap() - 0.2).abs() < 1e-3);
        // A mudança é gradual: nenhum salto entre amostras, passado
        // o atraso inicial do tratamento.
        assert!(out[1000..].windows(2).all(|w| (w[1] - w[0]).abs() < 0.001));
    }

    #[test]
    fn mute_is_silent_but_meter_still_works() {
        let s = plain();
        let mut p = Processor::new(48000, &s);
        s.muted.store(true, Relaxed);
        let out = run(&mut p, &s, &[0.5; 48000], 1);
        assert_eq!(*out.last().unwrap(), 0.0);
        assert!((s.take_peak() - 0.5).abs() < 1e-3);
        assert_eq!(s.take_peak(), 0.0);
    }

    #[test]
    fn clipping_is_limited_and_reported() {
        let s = plain();
        s.gain_db.set(20.0);
        let mut p = Processor::new(48000, &s);
        let out = run(&mut p, &s, &[0.5; 4800], 1);
        assert_eq!(*out.last().unwrap(), 1.0);
        assert!(s.take_clipped());
        assert!(!s.take_clipped());
    }

    #[test]
    fn stereo_becomes_mono() {
        let s = plain();
        let mut p = Processor::new(48000, &s);
        let out = run(&mut p, &s, &[0.2, 0.4].repeat(4800), 2);
        assert_eq!(out.len(), 4800);
        assert!((out[4799] - 0.3).abs() < 1e-5);
    }
}
