//! Vozes prontas: muda o tom e o timbre de quem fala, cada um em separado.
//!
//! A fala é cortada em trechos de dois ciclos da voz. Os trechos saem mais
//! juntos ou mais afastados (tom) e mais curtos ou mais longos (timbre). A
//! melodia original é medida o tempo todo, então cada voz tem um tom próprio e
//! funciona parecido para qualquer pessoa.

use std::{
    f32::consts::PI,
    sync::atomic::{AtomicU8, Ordering::Relaxed},
};

use crate::{
    dsp::AtomicF32,
    voice::{Biquad, Limiter, Shape},
};

pub struct Preset {
    pub name: &'static str,
    pub about: &'static str,
    pub female: bool,
    /// Tom médio, em Hz.
    pitch: f32,
    /// Timbre: 1 é uma garganta masculina típica; maior soa mais leve.
    size: f32,
    /// Quanto da melodia da fala fica: 1 é a original.
    melody: f32,
    low_db: f32,
    high_db: f32,
}

const fn male(
    name: &'static str, about: &'static str, pitch: f32, size: f32, melody: f32, low_db: f32, high_db: f32,
) -> Preset {
    Preset { name, about, female: false, pitch, size, melody, low_db, high_db }
}
const fn female(
    name: &'static str, about: &'static str, pitch: f32, size: f32, melody: f32, low_db: f32, high_db: f32,
) -> Preset {
    Preset { name, about, female: true, pitch, size, melody, low_db, high_db }
}

pub const PRESETS: [Preset; 10] = [
    male("Carlos", "Grave e calma, de locutor", 100.0, 0.95, 0.9, 3.0, 1.0),
    male("Alex", "Natural e equilibrada", 122.0, 1.0, 1.0, 0.0, 1.0),
    male("Bruno", "Muito grave e encorpada", 84.0, 0.89, 0.8, 4.0, -1.0),
    male("Rafael", "Jovem e clara", 142.0, 1.05, 1.15, 0.0, 2.5),
    male("Heitor", "Firme, com pouca variação", 110.0, 0.97, 0.55, 1.5, 2.0),
    female("Ana", "Natural e equilibrada", 200.0, 1.17, 1.0, 0.0, 1.0),
    female("Sofia", "Jovem e brilhante", 232.0, 1.22, 1.15, -2.0, 3.0),
    female("Helena", "Madura e serena", 174.0, 1.13, 0.85, 1.5, 0.0),
    female("Laura", "Suave e tranquila", 208.0, 1.18, 0.7, 0.5, -2.0),
    female("Júlia", "Aguda e animada", 252.0, 1.25, 1.35, -2.0, 2.0),
];

/// Ajustes de cada voz, de 0 a 1. O meio é a voz como ela vem.
pub const KNOBS: [&str; 4] = ["Tom", "Timbre", "Entonação", "Brilho"];

pub struct Settings {
    /// 0 é a voz da própria pessoa; as outras são `PRESETS[n - 1]`.
    pub chosen: AtomicU8,
    pub knobs: [[AtomicF32; 4]; PRESETS.len()],
    /// Tom médio de quem fala, em Hz, aprendido ao longo do uso. 0: ainda não sabe.
    pub own_pitch: AtomicF32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            chosen: AtomicU8::new(0),
            knobs: std::array::from_fn(|_| std::array::from_fn(|_| AtomicF32::new(0.5))),
            own_pitch: AtomicF32::new(0.0),
        }
    }
}

impl Settings {
    pub fn preset(&self) -> Option<usize> {
        (self.chosen.load(Relaxed) as usize).checked_sub(1).filter(|i| *i < PRESETS.len())
    }
    pub fn copy_from(&self, other: &Self) {
        self.chosen.store(other.chosen.load(Relaxed), Relaxed);
        for (a, b) in self.knobs.iter().flatten().zip(other.knobs.iter().flatten()) {
            a.set(b.get());
        }
        self.own_pitch.set(other.own_pitch.get());
    }
}

/// O que o áudio precisa saber da voz escolhida.
#[derive(Clone, Copy, PartialEq)]
struct Target {
    pitch: f32,
    size: f32,
    melody: f32,
    low_db: f32,
    high_db: f32,
}

impl Target {
    fn new(preset: &Preset, knobs: [f32; 4]) -> Self {
        let [tone, size, melody, bright] = knobs.map(|v| v.clamp(0.0, 1.0) * 2.0 - 1.0);
        Self {
            pitch: preset.pitch * 2f32.powf(tone * 0.5), // até 6 semitons
            size: preset.size * 1.15f32.powf(size),
            melody: preset.melody * (1.0 + melody),
            low_db: preset.low_db,
            high_db: preset.high_db + 9.0 * bright,
        }
    }
}

/// Atraso da transformação. Cabe um trecho inteiro da voz mais grave medida.
const DELAY_S: f32 = 0.032;
const LOWEST: f32 = 70.0;
const HIGHEST: f32 = 450.0;

pub struct Character {
    rate: f32,
    wanted: Option<usize>,
    current: Option<usize>,
    target: Target,
    next_target: Target,
    fade: f32,
    tracker: Tracker,
    input: Vec<f32>,
    output: Vec<f32>,
    now: u64,
    /// Centro do último trecho lido da entrada e do próximo a escrever.
    mark: f64,
    next: f64,
    half: f64,
    voiced: bool,
    low: Biquad,
    high: Biquad,
    limiter: Limiter,
}

impl Character {
    pub fn new(rate: f32) -> Self {
        let target = Target::new(&PRESETS[0], [0.5; 4]);
        let size = (rate * 0.15) as usize;
        Self {
            rate,
            wanted: None,
            current: None,
            target,
            next_target: target,
            fade: 1.0,
            tracker: Tracker::new(rate),
            input: vec![0.0; size],
            output: vec![0.0; size],
            now: size as u64,
            mark: 0.0,
            next: 0.0,
            half: 0.0,
            voiced: false,
            low: Biquad::new(Shape::LowShelf, 200.0, 0.0, rate),
            high: Biquad::new(Shape::HighShelf, 4000.0_f32.min(rate * 0.4), 0.0, rate),
            limiter: Limiter::new(rate),
        }
    }

    pub fn update(&mut self, s: &Settings) {
        // Na primeira vez, aproveita o tom aprendido antes; depois, guarda o novo.
        if self.tracker.own == 0.0 {
            self.tracker.recall(s.own_pitch.get());
        } else {
            s.own_pitch.set(self.tracker.own);
        }
        self.wanted = s.preset();
        if let Some(i) = self.wanted {
            self.next_target = Target::new(&PRESETS[i], s.knobs[i].each_ref().map(AtomicF32::get));
            if self.wanted == self.current && self.next_target != self.target {
                self.apply_target();
            }
        }
    }

    fn apply_target(&mut self) {
        self.target = self.next_target;
        let t = self.target;
        self.low.retune(Biquad::new(Shape::LowShelf, 200.0, t.low_db, self.rate));
        let high = 4000.0_f32.min(self.rate * 0.4);
        self.high.retune(Biquad::new(Shape::HighShelf, high, t.high_db, self.rate));
    }

    pub fn run(&mut self, x: f32) -> f32 {
        self.now += 1;
        let at = self.index(self.now);
        self.input[at] = x;
        self.tracker.push(x);

        // Some e volta em 10 ms ao trocar de voz, para não estalar.
        let step = 1.0 / (0.01 * self.rate);
        if self.wanted != self.current {
            self.fade -= step;
            if self.fade <= 0.0 {
                self.fade = 0.0;
                self.switch();
            }
        } else if self.fade < 1.0 {
            self.fade = (self.fade + step).min(1.0);
        }
        if self.current.is_none() {
            return if self.fade < 1.0 { x * self.fade } else { x };
        }
        while self.now as f64 >= self.next - self.half {
            self.grain();
        }
        let y = std::mem::take(&mut self.output[at]);
        let y = self.high.run(self.low.run(y));
        self.limiter.run(y) * self.fade
    }

    fn switch(&mut self) {
        self.current = self.wanted;
        self.output.fill(0.0);
        self.voiced = false;
        self.next = self.now as f64 + 1.0;
        self.half = 0.0;
        self.mark = self.now as f64 - (DELAY_S * self.rate) as f64;
        self.apply_target();
    }

    fn index(&self, n: u64) -> usize {
        (n % self.input.len() as u64) as usize
    }
    fn at(&self, n: i64) -> f32 {
        self.input[self.index(n.max(0) as u64)]
    }

    /// Copia um trecho da entrada para a saída.
    fn grain(&mut self) {
        let rate = self.rate;
        let delay = (DELAY_S * rate) as f64;
        let latest = self.next - delay;
        // Compara a pessoa com a voz escolhida.
        let own = self.tracker.own;
        let own_size = 1.0 + 0.17 * smooth((own - 135.0) / 70.0);
        let stretch = (self.target.size / own_size).clamp(0.6, 1.6);

        let (period, spacing, half) = match self.tracker.pitch {
            Some(f0) => {
                let period = rate / f0;
                let wanted = self.target.pitch * (f0 / own).powf(self.target.melody);
                let ratio = (wanted / f0).clamp(0.35, 3.5);
                (period, period / ratio, period / stretch)
            }
            None => {
                let period = 0.006 * rate;
                (period, period, period)
            }
        };
        if self.tracker.pitch.is_some() {
            self.follow_cycles(latest, period);
        } else {
            self.mark = latest;
            self.voiced = false;
        }

        // Todo o trecho já precisa ter chegado, e o começo não pode ter passado.
        let mut half = half.min(DELAY_S * rate / (1.0 + stretch) - 2.0);
        let room = (self.next - self.now as f64) as f32;
        if half > room {
            half = half.min(room.max(0.9 * half));
            self.next = self.next.max(self.now as f64 + half as f64);
        }
        let gain = (spacing / half).sqrt().min(1.2);
        let from = (self.next - half as f64).ceil() as u64;
        let to = (self.next + half as f64).floor() as u64;
        for n in from.max(self.now)..=to {
            let d = (n as f64 - self.next) as f32;
            let window = 0.5 + 0.5 * (PI * d / half).cos();
            let place = self.mark + (d * stretch) as f64;
            let whole = place.floor();
            let v = self.interpolate(whole as i64, (place - whole) as f32);
            let i = self.index(n);
            self.output[i] += v * window * gain;
        }
        self.next += spacing as f64;
        self.half = half as f64;
    }

    /// Anda de ciclo em ciclo até o mais recente que já chegou inteiro.
    fn follow_cycles(&mut self, latest: f64, period: f32) {
        let period = period as f64;
        let far = latest - self.mark > 4.0 * period;
        if !self.voiced || far {
            // Começo de um trecho com voz: centra no ponto mais forte do ciclo.
            let start = (latest - period) as i64;
            let peak = (start..latest as i64)
                .max_by(|&a, &b| self.strength(a, period).total_cmp(&self.strength(b, period)));
            self.mark = peak.unwrap_or(start) as f64;
            self.voiced = true;
            return;
        }
        while self.mark + period <= latest {
            let reach = (period * 0.12) as i64 + 1;
            let guess = (self.mark + period) as i64;
            let mut best = (f32::MIN, guess);
            for c in guess - reach..=guess + reach {
                let score = self.likeness(self.mark as i64, c, period as i64);
                if score > best.0 {
                    best = (score, c);
                }
            }
            self.mark = best.1 as f64;
        }
    }

    /// Energia bem perto de um ponto.
    fn strength(&self, at: i64, period: f64) -> f32 {
        let r = (period * 0.1) as i64;
        (at - r..=at + r).step_by(3).map(|i| self.at(i).powi(2)).sum()
    }

    /// Semelhança entre dois ciclos, com leve preferência por centros fortes.
    fn likeness(&self, a: i64, b: i64, period: i64) -> f32 {
        let (mut ab, mut aa, mut bb, mut center) = (0.0, 1e-9, 1e-9, 0.0);
        let half = period / 2;
        for d in (-half..=half).step_by(4) {
            let (x, y) = (self.at(a + d), self.at(b + d));
            ab += x * y;
            aa += x * x;
            bb += y * y;
            if d.abs() * 5 < period {
                center += y * y;
            }
        }
        ab / (aa * bb as f32).sqrt() + 0.1 * center / bb
    }

    /// Curva de Hermite entre quatro amostras.
    fn interpolate(&self, i: i64, t: f32) -> f32 {
        let [a, b, c, d] = [-1, 0, 1, 2].map(|k| self.at(i + k));
        let c1 = 0.5 * (c - a);
        let c2 = a - 2.5 * b + 2.0 * c - 0.5 * d;
        let c3 = 0.5 * (d - a) + 1.5 * (b - c);
        ((c3 * t + c2) * t + c1) * t + b
    }
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Mede o tom da fala 100 vezes por segundo, num som reduzido a cerca de 8 kHz.
struct Tracker {
    filters: [Biquad; 2],
    every: usize,
    skip: usize,
    rate: f32,
    data: Vec<f32>,
    pos: usize,
    hop: usize,
    wait: usize,
    recent: [f32; 3],
    /// Tom de agora; `None` em pausas e consoantes sem voz.
    pitch: Option<f32>,
    /// Tom médio da pessoa.
    own: f32,
    heard: f32,
}

impl Tracker {
    fn new(rate: f32) -> Self {
        let every = (rate / 8000.0).round().max(1.0) as usize;
        let low = rate / every as f32;
        let cut = |q| Biquad::new(Shape::LowPass { q }, 900.0, 0.0, rate);
        Self {
            filters: [cut(0.541), cut(1.307)],
            every,
            skip: 0,
            rate: low,
            data: vec![0.0; (low * 0.025) as usize + (low / LOWEST) as usize + 2],
            pos: 0,
            hop: (low * 0.01) as usize,
            wait: 0,
            recent: [0.0; 3],
            pitch: None,
            own: 0.0,
            heard: 0.0,
        }
    }

    fn recall(&mut self, own: f32) {
        if (LOWEST..HIGHEST).contains(&own) {
            self.own = own;
            self.heard = 200.0;
        }
    }

    fn push(&mut self, x: f32) {
        let y = self.filters.iter_mut().fold(x, |v, f| f.run(v));
        self.skip += 1;
        if self.skip < self.every {
            return;
        }
        self.skip = 0;
        self.data[self.pos] = y;
        self.pos = (self.pos + 1) % self.data.len();
        self.wait += 1;
        if self.wait >= self.hop {
            self.wait = 0;
            self.measure();
        }
    }

    fn measure(&mut self) {
        self.recent.rotate_left(1);
        self.recent[2] = self.detect().unwrap_or(0.0);
        // O valor do meio de três ignora um erro isolado.
        let mut sorted = self.recent;
        sorted.sort_by(f32::total_cmp);
        self.pitch = (sorted[1] > 0.0).then_some(sorted[1]);
        if let Some(f0) = self.pitch {
            // Média das primeiras medidas; depois acompanha com 8 s de memória.
            self.heard = (self.heard + 1.0).min(800.0);
            let log = if self.own > 0.0 { self.own.ln() } else { f0.ln() };
            self.own = (log + (f0.ln() - log) / self.heard).exp();
        }
    }

    fn detect(&self) -> Option<f32> {
        let n = self.data.len();
        let at = |i: usize| self.data[(self.pos + i) % n];
        let longest = (self.rate / LOWEST) as usize;
        let shortest = (self.rate / HIGHEST) as usize;
        let window = n - longest - 2;
        let energy = |from: usize| (from..from + window).map(|i| at(i).powi(2)).sum::<f32>();
        // Compara o fim do som com ele mesmo, um ciclo antes.
        let base = n - window;
        let own = energy(base);
        if own / (window as f32) < 1e-6 {
            return None;
        }
        let mut scores = [0.0f32; 256];
        let count = (longest + 2 - shortest).min(scores.len());
        for (k, score) in scores.iter_mut().enumerate().take(count) {
            let from = base - (shortest + k);
            let cross: f32 = (0..window).map(|i| at(base + i) * at(from + i)).sum();
            *score = cross / (own * energy(from) + 1e-12).sqrt();
        }
        let best = scores[..count].iter().copied().fold(0.0, f32::max);
        if best < 0.65 {
            return None;
        }
        // O primeiro pico quase tão bom quanto o melhor: evita cair uma oitava.
        let k = (1..count - 1).find(|&k| {
            scores[k] >= 0.9 * best && scores[k] >= scores[k - 1] && scores[k] >= scores[k + 1]
        })?;
        let (a, b, c) = (scores[k - 1], scores[k], scores[k + 1]);
        let bend = a - 2.0 * b + c;
        let shift = if bend < -1e-6 { 0.5 * (a - c) / bend } else { 0.0 };
        Some(self.rate / ((shortest + k) as f32 + shift.clamp(-0.5, 0.5)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 48_000;

    /// Vogal: pulsos num tom, passados por três ressonâncias (formantes).
    fn vowel(f0: f32, size: f32, seconds: usize) -> Vec<f32> {
        let mut phase = 0.0;
        let mut res = [(700.0, 80.0), (1200.0, 90.0), (2600.0, 120.0)].map(|(f, bw)| {
            let r = (-PI * bw / RATE as f32).exp();
            (2.0 * r * (2.0 * PI * f * size / RATE as f32).cos(), -r * r, 0.0f32, 0.0f32)
        });
        let mut low = 0.0;
        let x: Vec<f32> = (0..RATE * seconds)
            .map(|_| {
                phase += f0 / RATE as f32;
                let pulse = if phase >= 1.0 { phase -= 1.0; 1.0 } else { 0.0 };
                low += (pulse - low) * 0.2;
                res.iter_mut().fold(low, |v, (a, b, y1, y2)| {
                    let y = v + *a * *y1 + *b * *y2;
                    (*y2, *y1) = (*y1, y);
                    y * 0.05
                })
            })
            .collect();
        let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        x.iter().map(|v| v * 0.4 / peak).collect()
    }
    fn run(chosen: usize, knobs: [f32; 4], x: &[f32]) -> Vec<f32> {
        let s = Settings::default();
        s.chosen.store(chosen as u8, Relaxed);
        if chosen > 0 {
            for (a, b) in s.knobs[chosen - 1].iter().zip(knobs) {
                a.set(b);
            }
        }
        let mut c = Character::new(RATE as f32);
        x.chunks(480)
            .flat_map(|block| {
                c.update(&s);
                block.iter().map(|&v| c.run(v)).collect::<Vec<_>>()
            })
            .collect()
    }
    fn pitch_of(x: &[f32]) -> f32 {
        let mut t = Tracker::new(RATE as f32);
        x[x.len() / 2..].iter().for_each(|&v| t.push(v));
        t.own
    }
    /// Força em uma frequência, medida em faixas largas o bastante para não
    /// depender dos harmônicos.
    fn strongest(x: &[f32], from: f32, to: f32) -> f32 {
        let x = &x[x.len() / 2..x.len() / 2 + RATE / 2];
        let power = |f: f32| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, v) in x.iter().enumerate() {
                let (s, c) = (2.0 * PI * f * i as f32 / RATE as f32).sin_cos();
                re += v * c;
                im += v * s;
            }
            re * re + im * im
        };
        // Centro de massa da energia na faixa.
        let (mut sum, mut weighted) = (0.0, 0.0);
        let mut f = from;
        while f < to {
            let p = power(f);
            sum += p;
            weighted += p * f;
            f += 4.0;
        }
        weighted / sum
    }

    #[test]
    fn five_of_each_with_different_names() {
        assert_eq!(PRESETS.iter().filter(|p| p.female).count(), 5);
        let mut names: Vec<_> = PRESETS.iter().map(|p| p.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 10);
    }

    #[test]
    fn own_voice_is_untouched() {
        let x = vowel(120.0, 1.0, 1);
        assert_eq!(run(0, [0.5; 4], &x), x);
    }

    #[test]
    fn every_voice_reaches_its_pitch_from_any_speaker() {
        for (f0, size) in [(95.0, 1.0), (125.0, 1.0), (215.0, 1.17)] {
            let x = vowel(f0, size, 2);
            for (i, p) in PRESETS.iter().enumerate() {
                let got = pitch_of(&run(i + 1, [0.5; 4], &x));
                assert!((got / p.pitch - 1.0).abs() < 0.03, "{} de {f0}: {got}", p.name);
            }
        }
    }

    #[test]
    fn timbre_moves_without_the_pitch() {
        let x = vowel(120.0, 1.0, 2);
        let small = run(2, [0.5, 0.0, 0.5, 0.5], &x);
        let large = run(2, [0.5, 1.0, 0.5, 0.5], &x);
        assert!((pitch_of(&small) / pitch_of(&large) - 1.0).abs() < 0.02);
        // De −13% a +15%, a primeira ressonância vai de uns 610 a 805 Hz.
        let (a, b) = (strongest(&small, 400.0, 900.0), strongest(&large, 400.0, 900.0));
        let (a3, b3) = (strongest(&small, 2000.0, 3400.0), strongest(&large, 2000.0, 3400.0));
        assert!(b > a + 80.0 && b3 > a3 + 150.0, "{a} {b} {a3} {b3}");
    }

    #[test]
    fn tone_knob_moves_six_semitones() {
        let x = vowel(120.0, 1.0, 2);
        let up = pitch_of(&run(2, [1.0, 0.5, 0.5, 0.5], &x));
        assert!((up / (122.0 * 2f32.sqrt()) - 1.0).abs() < 0.03, "{up}");
    }

    #[test]
    fn extremes_stay_safe_and_audible() {
        let rms = |x: &[f32]| (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt();
        let mut seed = 1u32;
        let hiss: Vec<f32> = (0..RATE)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed as f32 / u32::MAX as f32 - 0.5) * 0.4
            })
            .collect();
        for x in [vowel(75.0, 1.0, 1), vowel(400.0, 1.2, 1), hiss, vec![0.0; RATE]] {
            for i in 1..=PRESETS.len() {
                for k in [0.0, 0.5, 1.0] {
                    let y = run(i, [k; 4], &x);
                    assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
                    let (a, b) = (rms(&x[RATE / 2..]), rms(&y[RATE / 2..]));
                    assert!(b < 4.0 * a + 1e-6 && b >= a / 4.0, "{i} {k}: {a} {b}");
                }
            }
        }
    }
}
