//! Leva o som tratado da captura para uma saída, sem parar: o microfone virtual
//! ou o fone de quem está ajustando a voz.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering::Relaxed},
};

use cpal::{Host, Stream};

use crate::{
    audio::Capture,
    playback::{Resampler, Source, play},
};

/// Som já tratado que sai da captura. Só um lado lê por vez.
pub type Live = Arc<Mutex<rtrb::Consumer<f32>>>;

/// Retorno ao vivo: a pessoa ouve a própria voz já tratada.
pub struct Monitor {
    _stream: Stream,
    failed: Arc<AtomicBool>,
}

impl Monitor {
    pub fn start(host: &Host, capture: &Capture) -> Result<Self, String> {
        let failed = Arc::new(AtomicBool::new(false));
        let (live, rate) = (capture.monitor.clone(), capture.sample_rate);
        // Reserva menor que a do microfone virtual, para o atraso incomodar menos.
        let make = |to| LiveSource::new(live, rate, to, 25);
        Ok(Self { _stream: play(host, make, failed.clone())?, failed })
    }
    pub fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }
}

/// Os relógios do microfone e da saída nunca andam iguais. A velocidade varia
/// até 0,5% para manter a reserva perto do alvo, sem cortes nem atraso crescente.
pub struct LiveSource {
    live: Live,
    resampler: Resampler,
    base: f32,
    target: f32,
    fill: f32,
    waiting: bool,
}

impl LiveSource {
    pub fn new(live: Live, from: u32, to: u32, reserve_ms: u32) -> Self {
        let target = (from * reserve_ms / 1000) as f32;
        let base = from as f32 / to as f32;
        Self { live, resampler: Resampler::new(from, to), base, target, fill: target, waiting: true }
    }
}

impl Source for LiveSource {
    fn update(&mut self) {
        let Ok(mut live) = self.live.try_lock() else { return };
        let available = live.slots();
        // Som acumulado enquanto ninguém lia: fica só o mais recente.
        if available as f32 > self.target * 5.0 {
            let excess = available - self.target as usize;
            if let Ok(old) = live.read_chunk(excess) {
                old.commit_all();
            }
            self.fill = self.target;
        }
        let available = live.slots() as f32;
        if self.waiting && available >= self.target {
            self.waiting = false;
            self.fill = available;
        }
        self.fill += (available - self.fill) * 0.02;
        let error = (self.fill - self.target) / self.target;
        self.resampler.step = self.base * (1.0 + (error * 0.005).clamp(-0.005, 0.005));
    }

    fn next(&mut self) -> f32 {
        if self.waiting {
            return 0.0;
        }
        let Self { live, resampler, waiting, .. } = self;
        let Ok(mut live) = live.try_lock() else { return 0.0 };
        resampler.next(|| {
            live.pop().unwrap_or_else(|_| {
                *waiting = true;
                0.0
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simula 60 s com o microfone 0,1% mais rápido que a saída.
    #[test]
    fn follows_a_faster_clock_without_gaps() {
        let (mut tx, rx) = rtrb::RingBuffer::new(48_000);
        let mut source = LiveSource::new(Arc::new(Mutex::new(rx)), 48_000, 48_000, 40);
        let (mut owed, mut silent, mut most) = (0.0f64, 0, 0);
        for block in 0..3000 {
            owed += 960.0 * 1.001;
            while owed >= 1.0 {
                tx.push(0.5).unwrap();
                owed -= 1.0;
            }
            source.update();
            for _ in 0..960 {
                let v = source.next();
                if block > 10 && v < 0.49 {
                    silent += 1;
                }
            }
            most = most.max(source.live.lock().unwrap().slots());
        }
        assert_eq!(silent, 0);
        assert!(most < 48_000 / 5, "atraso de {most} amostras");
    }
}
