//! Teste de antes e depois: grava alguns segundos do som original e repete,
//! com ou sem a melhoria. Os ajustes valem na hora, enquanto o trecho toca.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};

use cpal::{
    FromSample, Host, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use crate::{
    audio::Capture,
    dsp::{Shared, db_to_linear},
    voice::{Settings, Voice},
};

pub const SECONDS: usize = 5;

pub enum Preview {
    Listening { sound: Vec<f32>, sample_rate: u32 },
    Playing { _stream: Stream, after: Arc<AtomicBool> },
}

impl Preview {
    pub fn start(capture: &mut Capture) -> Self {
        while capture.raw.pop().is_ok() {} // descarta o som antigo
        let sample_rate = capture.sample_rate;
        Self::Listening { sound: Vec::with_capacity(sample_rate as usize * SECONDS), sample_rate }
    }

    /// Avança a gravação do teste e, quando completa, começa a tocar.
    pub fn poll(
        &mut self,
        capture: &mut Capture,
        host: &Host,
        shared: &Arc<Shared>,
    ) -> Result<(), String> {
        let Self::Listening { sound, sample_rate } = self else { return Ok(()) };
        let total = *sample_rate as usize * SECONDS;
        while sound.len() < total && let Ok(v) = capture.raw.pop() {
            sound.push(v);
        }
        if sound.len() == total {
            let after = Arc::new(AtomicBool::new(true));
            let sound = std::mem::take(sound);
            let stream = play(host, sound, *sample_rate, shared.clone(), after.clone())?;
            *self = Self::Playing { _stream: stream, after };
        }
        Ok(())
    }

    pub fn seconds_left(&self) -> Option<usize> {
        match self {
            Self::Listening { sound, sample_rate } => {
                Some(SECONDS - sound.len() / *sample_rate as usize)
            }
            Self::Playing { .. } => None,
        }
    }
}

fn play(
    host: &Host,
    sound: Vec<f32>,
    sample_rate: u32,
    shared: Arc<Shared>,
    after: Arc<AtomicBool>,
) -> Result<Stream, String> {
    let fail = |e: cpal::Error| format!("Não foi possível tocar o teste: {e}");
    let device = host.default_output_device().ok_or("Nenhuma saída de som encontrada.")?;
    let supported = device.default_output_config().map_err(fail)?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let player = Player::new(sound, sample_rate, config.sample_rate, shared, after);
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, player),
        SampleFormat::I16 => build::<i16>(&device, config, player),
        SampleFormat::I24 => build::<cpal::I24>(&device, config, player),
        SampleFormat::I32 => build::<i32>(&device, config, player),
        other => return Err(format!("Saída de som não suportada: {other}")),
    }
    .map_err(fail)?;
    stream.play().map_err(fail)?;
    Ok(stream)
}

fn build<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut player: Player,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &_| {
            player.update();
            for frame in data.chunks_mut(channels) {
                frame.fill(T::from_sample(player.next()));
            }
        },
        |_| {},
        None,
    )
}

struct Player {
    sound: Vec<f32>,
    pos: usize,
    voice: Voice,
    gain: f32,
    shared: Arc<Shared>,
    after: Arc<AtomicBool>,
    settings: Settings,
    // Converte da taxa do microfone para a da saída por interpolação linear.
    step: f32,
    fraction: f32,
    pair: [f32; 2],
}

impl Player {
    fn new(
        mut sound: Vec<f32>,
        from: u32,
        to: u32,
        shared: Arc<Shared>,
        after: Arc<AtomicBool>,
    ) -> Self {
        // Suaviza as pontas, para a repetição não estalar.
        let edge = (from as usize / 100).min(sound.len() / 2);
        let len = sound.len();
        for i in 0..edge {
            let fade = i as f32 / edge as f32;
            sound[i] *= fade;
            sound[len - 1 - i] *= fade;
        }
        let settings = Settings::default();
        Self {
            voice: Voice::new(from, &settings),
            sound,
            pos: 0,
            gain: 1.0,
            shared,
            after,
            settings,
            step: from as f32 / to as f32,
            fraction: 0.0,
            pair: [0.0; 2],
        }
    }

    fn update(&mut self) {
        self.gain = db_to_linear(self.shared.gain_db.get());
        // Os mesmos ajustes da janela, mas quem liga e desliga é o teste.
        self.settings.copy_from(&self.shared.voice);
        self.settings.on.store(self.after.load(Relaxed), Relaxed);
        self.voice.update(&self.settings);
    }

    fn next(&mut self) -> f32 {
        self.fraction += self.step;
        while self.fraction >= 1.0 {
            self.fraction -= 1.0;
            let x = self.sound[self.pos] * self.gain;
            self.pos = (self.pos + 1) % self.sound.len();
            self.pair = [self.pair[1], self.voice.run(x)];
        }
        let [a, b] = self.pair;
        (a + (b - a) * self.fraction).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_original_at_another_rate() {
        let sound: Vec<f32> = (0..44_100)
            .map(|i| 0.3 * (2.0 * std::f32::consts::PI * 100.0 * i as f32 / 44_100.0).sin())
            .collect();
        let after = Arc::new(AtomicBool::new(false));
        let mut p = Player::new(sound, 44_100, 48_000, Arc::default(), after);
        p.update();
        let out: Vec<f32> = (0..96_000).map(|_| p.next()).collect();
        // Um segundo na segunda volta: ainda 100 ciclos, e sem estouro.
        let ups = out[48_000..].windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((99..=101).contains(&ups), "{ups}");
        assert!(out.iter().all(|v| v.abs() < 0.31));
    }
}
