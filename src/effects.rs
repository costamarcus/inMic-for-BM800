//! Efeitos de voz, aplicados depois da melhoria.

use std::f32::consts::PI;

use crate::voice::{Biquad, Shape};

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
pub enum Effect {
    None,
    Deep,
    High,
    Robot,
    Echo,
    Radio,
}

impl Effect {
    pub const ALL: [Self; 6] =
        [Self::None, Self::Deep, Self::High, Self::Robot, Self::Echo, Self::Radio];

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "Sem efeito",
            Self::Deep => "Voz grave",
            Self::High => "Voz aguda",
            Self::Robot => "Robô",
            Self::Echo => "Eco",
            Self::Radio => "Rádio",
        }
    }
    pub fn from_u8(v: u8) -> Self {
        Self::ALL.get(v as usize).copied().unwrap_or(Self::None)
    }
}

/// Memória circular com leitura em posição fracionária.
struct Line {
    data: Vec<f32>,
    pos: usize,
}

impl Line {
    fn new(len: usize) -> Self {
        Self { data: vec![0.0; len], pos: 0 }
    }
    fn push(&mut self, v: f32) {
        self.pos = (self.pos + 1) % self.data.len();
        self.data[self.pos] = v;
    }
    /// Valor de `delay` amostras atrás.
    fn read(&self, delay: f32) -> f32 {
        let n = self.data.len();
        let whole = delay as usize;
        let a = self.data[(self.pos + n - whole) % n];
        let b = self.data[(self.pos + n - whole - 1) % n];
        a + (b - a) * (delay - whole as f32)
    }
}

pub struct Effects {
    rate: f32,
    current: Effect,
    wanted: Effect,
    amount: f32,
    /// Some ao trocar de efeito e volta em seguida, para não estalar.
    fade: f32,
    line: Line,
    phase: f32,
    band: [Biquad; 4],
    limiter: f32,
    limiter_release: f32,
}

impl Effects {
    pub fn new(rate: f32) -> Self {
        let high = |q| Biquad::new(Shape::HighPass { q }, 400.0, 0.0, rate);
        let low = |q| Biquad::new(Shape::LowPass { q }, 3000.0, 0.0, rate);
        Self {
            rate,
            current: Effect::None,
            wanted: Effect::None,
            amount: 0.5,
            fade: 1.0,
            line: Line::new((rate * 0.5) as usize),
            phase: 0.0,
            band: [high(0.541), high(1.307), low(0.541), low(1.307)],
            limiter: 1.0,
            limiter_release: 1.0 - (-1.0 / (0.08 * rate)).exp(),
        }
    }

    pub fn update(&mut self, effect: Effect, amount: f32) {
        self.wanted = effect;
        self.amount = amount;
    }

    pub fn run(&mut self, x: f32) -> f32 {
        let step = 1.0 / (0.01 * self.rate);
        if self.wanted != self.current {
            self.fade -= step;
            if self.fade <= 0.0 {
                self.fade = 0.0;
                self.current = self.wanted;
                self.line.data.fill(0.0);
                self.phase = 0.0;
            }
        } else if self.fade < 1.0 {
            self.fade = (self.fade + step).min(1.0);
        }
        let a = self.amount;
        let y = match self.current {
            Effect::None => return x * self.fade,
            Effect::Deep => self.pitch(x, -2.0 - 6.0 * a),
            Effect::High => self.pitch(x, 2.0 + 6.0 * a),
            Effect::Robot => {
                // Eco curtíssimo e repetido dá o timbre metálico; a modulação
                // em 50 Hz achata a melodia da fala.
                let metal = x + self.line.read(0.009 * self.rate) * (0.4 + 0.4 * a);
                self.line.push(metal);
                self.phase = (self.phase + 50.0 / self.rate).fract();
                let ring = metal * (2.0 * PI * self.phase).sin() * 1.4;
                (metal + (ring - metal) * (0.4 + 0.6 * a)) * 0.7
            }
            Effect::Echo => {
                let back = self.line.read(0.28 * self.rate);
                self.line.push(x + back * (0.2 + 0.4 * a));
                x + back * (0.3 + 0.5 * a)
            }
            Effect::Radio => {
                let narrow = self.band.iter_mut().fold(x, |v, f| f.run(v));
                let drive = 2.0 + 14.0 * a;
                (narrow * drive).tanh() / drive.sqrt() * 0.9
            }
        };
        self.limiter += (1.0 - self.limiter) * self.limiter_release;
        if y.abs() * self.limiter > 0.891 {
            self.limiter = 0.891 / y.abs();
        }
        y * self.limiter * self.fade
    }

    /// Muda o tom lendo a memória em outra velocidade. Duas leituras, com meia
    /// janela de diferença, se alternam para esconder a emenda.
    fn pitch(&mut self, x: f32, semitones: f32) -> f32 {
        self.line.push(x);
        let window = 0.05 * self.rate;
        let ratio = 2f32.powf(semitones / 12.0);
        self.phase = (self.phase + (1.0 - ratio) / window).rem_euclid(1.0);
        let mut out = 0.0;
        for offset in [0.0, 0.5] {
            let p = (self.phase + offset).fract();
            let weight = (PI * p).sin().powi(2);
            out += self.line.read(1.0 + p * window) * weight;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 48_000;

    fn sine(freq: f32) -> Vec<f32> {
        (0..RATE * 2).map(|i| 0.3 * (2.0 * PI * freq * i as f32 / RATE as f32).sin()).collect()
    }
    fn run(effect: Effect, amount: f32, x: &[f32]) -> Vec<f32> {
        let mut fx = Effects::new(RATE as f32);
        fx.update(effect, amount);
        x.iter().map(|&v| fx.run(v)).collect()
    }
    /// Energia de uma frequência no segundo final.
    fn power(x: &[f32], freq: f32) -> f32 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in x[RATE..].iter().enumerate() {
            let w = 2.0 * PI * freq * i as f32 / RATE as f32;
            re += v * w.cos();
            im += v * w.sin();
        }
        (re * re + im * im).sqrt() / RATE as f32
    }

    #[test]
    fn no_effect_changes_nothing() {
        let x = sine(200.0);
        assert_eq!(run(Effect::None, 1.0, &x), x);
    }

    #[test]
    fn pitch_goes_the_right_way() {
        // O pico pode cair entre os passos da emenda, então mede uma faixa.
        let band = |x: &[f32], f: f32| (-20..=20).map(|d| power(x, f + d as f32)).sum::<f32>();
        let x = sine(400.0);
        let deep = run(Effect::Deep, 0.5, &x); // -5 semitons: 300 Hz
        assert!(band(&deep, 300.0) > 3.0 * band(&deep, 400.0));
        let high = run(Effect::High, 0.5, &x); // +5 semitons: 534 Hz
        assert!(band(&high, 534.0) > 3.0 * band(&high, 400.0));
    }

    #[test]
    fn echo_repeats_later() {
        let mut x = vec![0.0; RATE];
        x[1000] = 0.5;
        let y = run(Effect::Echo, 0.5, &x);
        let at = 1000 + (0.28 * RATE as f32) as usize;
        assert!(y[at - 3..at + 4].iter().any(|v| *v > 0.2));
    }

    #[test]
    fn radio_cuts_lows() {
        let low = run(Effect::Radio, 0.0, &sine(100.0));
        let mid = run(Effect::Radio, 0.0, &sine(1000.0));
        assert!(power(&low, 100.0) < power(&mid, 1000.0) / 20.0);
    }

    #[test]
    fn never_overloads() {
        let loud: Vec<f32> = sine(180.0).iter().map(|v| v * 3.3).collect();
        for effect in Effect::ALL {
            for amount in [0.0, 1.0] {
                let y = run(effect, amount, &loud);
                assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 1.0), "{effect:?}");
            }
        }
    }
}
