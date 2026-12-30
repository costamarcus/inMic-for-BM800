//! Melhoria da voz: corte de graves, redução de ruído, equalizador,
//! compressor, limitador, voz pronta e efeito, nessa ordem.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

use nnnoiseless::DenoiseState;

use crate::{
    character::{self, Character},
    dsp::{AtomicF32, db_to_linear, linear_to_db},
    effects::{Effect, Effects},
};

pub const EQ_RANGE_DB: f32 = 12.0;
const FRAME: usize = DenoiseState::FRAME_SIZE;
/// O redutor de ruído devolve cada bloco com um bloco de atraso.
const DELAY: usize = 2 * FRAME;
const CEILING: f32 = 0.891; // -1 dB

/// Ajustes compartilhados entre a janela e o áudio.
pub struct Settings {
    pub on: AtomicBool,
    pub low_cut: AtomicBool,
    pub noise: AtomicF32,      // 0 a 1
    pub compressor: AtomicF32, // 0 a 1
    pub low_db: AtomicF32,
    pub mid_db: AtomicF32,
    pub high_db: AtomicF32,
    /// Um `Effect`. Vale mesmo com a melhoria desligada.
    pub effect: AtomicU8,
    pub effect_amount: AtomicF32, // 0 a 1
    pub character: character::Settings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            on: AtomicBool::new(true),
            low_cut: AtomicBool::new(true),
            noise: AtomicF32::new(0.85),
            compressor: AtomicF32::new(0.4),
            low_db: AtomicF32::new(0.0),
            mid_db: AtomicF32::new(0.0),
            high_db: AtomicF32::new(0.0),
            effect: AtomicU8::new(Effect::None as u8),
            effect_amount: AtomicF32::new(0.5),
            character: character::Settings::default(),
        }
    }
}

impl Settings {
    pub fn copy_from(&self, other: &Self) {
        self.on.store(other.on.load(Relaxed), Relaxed);
        self.low_cut.store(other.low_cut.load(Relaxed), Relaxed);
        self.noise.set(other.noise.get());
        self.compressor.set(other.compressor.get());
        self.low_db.set(other.low_db.get());
        self.mid_db.set(other.mid_db.get());
        self.high_db.set(other.high_db.get());
        self.effect.store(other.effect.load(Relaxed), Relaxed);
        self.effect_amount.set(other.effect_amount.get());
        self.character.copy_from(&other.character);
    }
}

#[derive(Clone, Copy)]
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

pub enum Shape {
    HighPass { q: f32 },
    LowPass { q: f32 },
    LowShelf,
    Peak { q: f32 },
    HighShelf,
}

impl Biquad {
    /// Fórmulas do "Audio EQ Cookbook", de Robert Bristow-Johnson.
    pub fn new(shape: Shape, freq: f32, db: f32, rate: f32) -> Self {
        let w = 2.0 * std::f32::consts::PI * freq / rate;
        let (sin, cos) = w.sin_cos();
        let a = 10f32.powf(db / 40.0);
        let shelf = sin * std::f32::consts::SQRT_2 * a.sqrt(); // 2·√A·alfa, com S = 1
        let (b, a) = match shape {
            Shape::HighPass { q } => {
                let al = sin / (2.0 * q);
                let k = (1.0 + cos) / 2.0;
                ([k, -2.0 * k, k], [1.0 + al, -2.0 * cos, 1.0 - al])
            }
            Shape::LowPass { q } => {
                let al = sin / (2.0 * q);
                let k = (1.0 - cos) / 2.0;
                ([k, 2.0 * k, k], [1.0 + al, -2.0 * cos, 1.0 - al])
            }
            Shape::Peak { q } => {
                let al = sin / (2.0 * q);
                (
                    [1.0 + al * a, -2.0 * cos, 1.0 - al * a],
                    [1.0 + al / a, -2.0 * cos, 1.0 - al / a],
                )
            }
            Shape::LowShelf => (
                [
                    a * ((a + 1.0) - (a - 1.0) * cos + shelf),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - shelf),
                ],
                [
                    (a + 1.0) + (a - 1.0) * cos + shelf,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - shelf,
                ],
            ),
            Shape::HighShelf => (
                [
                    a * ((a + 1.0) + (a - 1.0) * cos + shelf),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - shelf),
                ],
                [
                    (a + 1.0) - (a - 1.0) * cos + shelf,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - shelf,
                ],
            ),
        };
        Self { b: b.map(|v| v / a[0]), a: [a[1] / a[0], a[2] / a[0]], z: [0.0; 2] }
    }

    /// Troca a curva sem zerar a memória, para não estalar.
    pub fn retune(&mut self, new: Self) {
        (self.b, self.a) = (new.b, new.a);
    }

    pub fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Não deixa o som passar do teto: baixa na hora e volta aos poucos.
pub struct Limiter {
    gain: f32,
    release: f32,
}

impl Limiter {
    pub fn new(rate: f32) -> Self {
        Self { gain: 1.0, release: 1.0 - (-1.0 / (0.08 * rate)).exp() }
    }
    pub fn run(&mut self, x: f32) -> f32 {
        self.gain += (1.0 - self.gain) * self.release;
        if x.abs() * self.gain > CEILING {
            self.gain = CEILING / x.abs();
        }
        x * self.gain
    }
}

pub struct Voice {
    character: Character,
    effects: Effects,
    rate: f32,
    denoiser: Option<Box<DenoiseState<'static>>>,
    low_cut: [Biquad; 2],
    eq: [Biquad; 3],
    eq_db: [f32; 3],
    // Entrada ainda não processada e saída já pronta, em blocos.
    input: [f32; FRAME],
    output: [f32; FRAME],
    pos: usize,
    /// Som original, atrasado para casar com o tratado.
    raw: [f32; DELAY],
    raw_pos: usize,
    filtered: [f32; FRAME],
    /// Baixa o som nas pausas da fala, onde a rede deixa passar chiado.
    gate: f32,
    gate_target: f32,
    gate_hold: u32,
    gate_open: f32,
    gate_close: f32,
    mix: f32,
    mix_step: f32,
    envelope: f32,
    attack: f32,
    release: f32,
    limiter: Limiter,
    // Valores do bloco atual
    on: bool,
    cut: bool,
    noise: f32,
    threshold: f32,
    slope: f32,
    makeup: f32,
}

impl Voice {
    pub fn new(sample_rate: u32, settings: &Settings) -> Self {
        let rate = sample_rate as f32;
        let coef = |ms: f32| 1.0 - (-1000.0 / (ms * rate)).exp();
        // Dois filtros em série formam um corte de 24 dB por oitava.
        let cut = |q| Biquad::new(Shape::HighPass { q }, 80.0, 0.0, rate);
        let mut v = Self {
            character: Character::new(rate),
            effects: Effects::new(rate),
            rate,
            denoiser: denoise_supported(sample_rate).then(DenoiseState::new),
            low_cut: [cut(0.541), cut(1.307)],
            eq: Self::eq_curves([0.0; 3], rate),
            eq_db: [0.0; 3],
            input: [0.0; FRAME],
            output: [0.0; FRAME],
            pos: 0,
            raw: [0.0; DELAY],
            raw_pos: 0,
            filtered: [0.0; FRAME],
            gate: 1.0,
            gate_target: 1.0,
            gate_hold: 0,
            gate_open: coef(3.0),
            gate_close: coef(80.0),
            mix: if settings.on.load(Relaxed) { 1.0 } else { 0.0 },
            mix_step: 1.0 / (0.02 * rate),
            envelope: 0.0,
            attack: coef(5.0),
            release: coef(120.0),
            limiter: Limiter::new(rate),
            on: true,
            cut: true,
            noise: 0.0,
            threshold: 0.0,
            slope: 0.0,
            makeup: 0.0,
        };
        v.update(settings);
        v
    }

    fn eq_curves([low, mid, high]: [f32; 3], rate: f32) -> [Biquad; 3] {
        [
            Biquad::new(Shape::LowShelf, 180.0, low, rate),
            Biquad::new(Shape::Peak { q: 0.7 }, 1500.0, mid, rate),
            Biquad::new(Shape::HighShelf, 6000.0_f32.min(rate * 0.4), high, rate),
        ]
    }

    /// Lê os ajustes. Chamada uma vez por bloco do sistema de áudio.
    pub fn update(&mut self, s: &Settings) {
        let effect = Effect::from_u8(s.effect.load(Relaxed));
        self.effects.update(effect, s.effect_amount.get());
        self.character.update(&s.character);
        self.on = s.on.load(Relaxed);
        self.cut = s.low_cut.load(Relaxed);
        self.noise = s.noise.get();
        let db = [s.low_db.get(), s.mid_db.get(), s.high_db.get()];
        if db != self.eq_db {
            self.eq_db = db;
            for (now, new) in self.eq.iter_mut().zip(Self::eq_curves(db, self.rate)) {
                now.retune(new);
            }
        }
        let amount = s.compressor.get();
        self.threshold = -12.0 - 18.0 * amount;
        self.slope = 1.0 - 1.0 / (1.0 + 3.0 * amount);
        // Devolve metade do volume que o compressor tira dos trechos fortes.
        self.makeup = -self.threshold * self.slope * 0.5;
    }

    pub fn run(&mut self, x: f32) -> f32 {
        let enhanced = self.enhance(x);
        self.effects.run(self.character.run(enhanced))
    }

    fn enhance(&mut self, x: f32) -> f32 {
        let raw = std::mem::replace(&mut self.raw[self.raw_pos], x);
        self.raw_pos = (self.raw_pos + 1) % DELAY;

        let mut filtered = x;
        for f in &mut self.low_cut {
            let y = f.run(filtered);
            filtered = if self.cut { y } else { filtered };
        }
        self.input[self.pos] = filtered;
        let wet = self.output[self.pos];
        self.pos += 1;
        if self.pos == FRAME {
            self.pos = 0;
            self.clean_frame();
        }

        let target = if self.on { 1.0 } else { 0.0 };
        self.mix += (target - self.mix).clamp(-self.mix_step, self.mix_step);
        if self.mix == 0.0 {
            return raw;
        }
        let k = if self.gate_target > self.gate { self.gate_open } else { self.gate_close };
        self.gate += (self.gate_target - self.gate) * k;
        let wet = wet * self.gate;
        let shaped = self.eq.iter_mut().fold(wet, |v, f| f.run(v));
        let treated = self.dynamics(shaped);
        raw + (treated - raw) * self.mix
    }

    fn clean_frame(&mut self) {
        // O original atrasa um bloco para somar em fase com o limpo.
        let before = std::mem::replace(&mut self.filtered, self.input);
        self.output = before;
        let active = self.on || self.mix > 0.0;
        let Some(d) = self.denoiser.as_mut().filter(|_| active && self.noise > 0.0) else {
            self.gate_target = 1.0;
            return;
        };
        const SCALE: f32 = 32768.0; // a rede espera a faixa de 16 bits
        let input = self.input.map(|v| v * SCALE);
        let mut clean = [0.0; FRAME];
        let speech = d.process_frame(&mut clean, &input);
        // Fica aberto por 300 ms depois da fala, para não cortar finais.
        if speech > 0.2 {
            self.gate_hold = 30;
        } else {
            self.gate_hold = self.gate_hold.saturating_sub(1);
        }
        self.gate_target =
            if self.gate_hold > 0 { 1.0 } else { db_to_linear(-10.0 * self.noise) };
        for (out, c) in self.output.iter_mut().zip(clean) {
            *out += (c / SCALE - *out) * self.noise;
        }
    }

    fn dynamics(&mut self, x: f32) -> f32 {
        let level = x.abs();
        let k = if level > self.envelope { self.attack } else { self.release };
        self.envelope += (level - self.envelope) * k;
        const KNEE: f32 = 8.0;
        let over = linear_to_db(self.envelope) - self.threshold;
        let reduction = if over <= -KNEE / 2.0 {
            0.0
        } else if over < KNEE / 2.0 {
            self.slope * (over + KNEE / 2.0).powi(2) / (2.0 * KNEE)
        } else {
            self.slope * over
        };
        let y = x * db_to_linear(self.makeup - reduction);
        self.limiter.run(y)
    }
}

/// A rede foi treinada em 48 kHz; em 44,1 kHz a diferença é pequena.
pub fn denoise_supported(sample_rate: u32) -> bool {
    (44_100..=48_000).contains(&sample_rate)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48000;

    fn settings(noise: f32, comp: f32) -> Settings {
        let s = Settings::default();
        s.noise.set(noise);
        s.compressor.set(comp);
        s
    }
    fn process(s: &Settings, x: &[f32]) -> Vec<f32> {
        let mut v = Voice::new(RATE, s);
        x.iter().map(|&x| v.run(x)).collect()
    }
    fn sine(freq: f32, amp: f32) -> Vec<f32> {
        (0..RATE)
            .map(|i| amp * (2.0 * std::f32::consts::PI * freq * i as f32 / RATE as f32).sin())
            .collect()
    }
    /// Nível da segunda metade, em dB, comparado à entrada.
    fn change_db(s: &Settings, x: &[f32]) -> f32 {
        let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
        let y = process(s, x);
        linear_to_db(rms(&y[x.len() / 2..]) / rms(&x[x.len() / 2..]))
    }

    #[test]
    fn off_only_delays() {
        let s = settings(1.0, 1.0);
        s.on.store(false, Relaxed);
        let x = sine(300.0, 0.4);
        let y = process(&s, &x);
        assert_eq!(y[DELAY..], x[..x.len() - DELAY]);
    }

    #[test]
    fn low_cut_removes_rumble_and_keeps_voice() {
        let s = settings(0.0, 0.0);
        assert!(change_db(&s, &sine(30.0, 0.1)) < -30.0);
        assert!(change_db(&s, &sine(300.0, 0.1)).abs() < 0.3);
    }

    #[test]
    fn equalizer_moves_only_its_band() {
        let s = settings(0.0, 0.0);
        s.high_db.set(6.0);
        assert!((change_db(&s, &sine(15000.0, 0.05)) - 6.0).abs() < 0.5);
        assert!(change_db(&s, &sine(300.0, 0.05)).abs() < 0.3);
    }

    #[test]
    fn compressor_brings_loud_and_quiet_closer() {
        let s = settings(0.0, 1.0);
        let quiet = change_db(&s, &sine(300.0, 0.01));
        let loud = change_db(&s, &sine(300.0, 0.8));
        assert!(quiet > 5.0 && loud < quiet - 10.0, "{quiet} {loud}");
    }

    #[test]
    fn limiter_holds_the_ceiling() {
        let s = settings(0.0, 0.0);
        s.mid_db.set(12.0);
        let y = process(&s, &sine(1500.0, 1.0));
        assert!(y.iter().all(|v| v.abs() <= CEILING + 1e-4));
    }

    #[test]
    fn steady_hiss_drops_even_when_the_network_misses_it() {
        let mut seed = 1u32;
        let hiss: Vec<f32> = (0..RATE * 8)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.02
            })
            .collect();
        let change = change_db(&settings(1.0, 0.0), &hiss);
        assert!(change < -9.0, "{change}");
    }

    /// Garante que original e limpo se somam em fase.
    #[test]
    fn denoiser_delay_matches() {
        let mut d = DenoiseState::new();
        // Sinal parecido com voz: harmônicos de 150 Hz com sílabas.
        let x: Vec<f32> = (0..FRAME * 200)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let tone: f32 = (1..20)
                    .map(|h| (2.0 * std::f32::consts::PI * 150.0 * h as f32 * t).sin() / h as f32)
                    .sum();
                tone * 4000.0 * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 4.0 * t).sin())
            })
            .collect();
        let mut y = vec![0.0; x.len()];
        for (o, i) in y.chunks_mut(FRAME).zip(x.chunks(FRAME)) {
            d.process_frame(o, i);
        }
        let score = |lag: usize| -> f32 { (20000..60000).map(|i| y[i] * x[i - lag]).sum() };
        let best = (0..FRAME * 3).max_by(|&a, &b| score(a).total_cmp(&score(b))).unwrap();
        // O bloco de saída é escrito quando o de entrada termina.
        // A folga cobre a leve defasagem do filtro interno do redutor.
        assert!(best.abs_diff(DELAY - FRAME) <= 2, "{best}");
    }
}
