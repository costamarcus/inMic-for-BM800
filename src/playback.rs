//! Saída de som: abre a caixa ou o fone e toca gravações salvas.

use std::{
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

use cpal::{
    BufferSize, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use crate::audio;

/// Algo que fornece som em mono, uma amostra por vez.
pub trait Source: Send + 'static {
    /// Chamada uma vez por bloco, antes de `next`.
    fn update(&mut self) {}
    fn next(&mut self) -> f32;
}

/// Toca na saída padrão. `make` recebe a taxa da saída; `failed` é marcado se
/// ela parar de funcionar, por exemplo ao desconectar o fone.
pub fn play<S: Source>(
    make: impl FnOnce(u32) -> S,
    failed: Arc<AtomicBool>,
) -> Result<Stream, String> {
    // Uma conexão por saída: o PulseAudio recusa tocar em dois lugares na mesma.
    let device = audio::host().default_output_device().ok_or("Nenhuma saída de som encontrada.")?;
    play_on(&device, make, failed)
}

pub fn play_on<S: Source>(
    device: &cpal::Device,
    make: impl FnOnce(u32) -> S,
    failed: Arc<AtomicBool>,
) -> Result<Stream, String> {
    let fail = |e: cpal::Error| format!("Não foi possível tocar o som: {e}");
    let supported = device.default_output_config().map_err(fail)?;
    let format = supported.sample_format();
    let mut config: StreamConfig = supported.into();
    // O mutex nunca é disputado: só permite tentar abrir a saída duas vezes.
    let source = Arc::new(Mutex::new(make(config.sample_rate)));
    let attempt = |config| match format {
        SampleFormat::F32 => build::<f32, S>(device, config, &source, &failed),
        SampleFormat::I16 => build::<i16, S>(device, config, &source, &failed),
        SampleFormat::I24 => build::<cpal::I24, S>(device, config, &source, &failed),
        SampleFormat::I32 => build::<i32, S>(device, config, &source, &failed),
        _ => Err(cpal::ErrorKind::UnsupportedConfig.into()),
    };
    // Sem um bloco curto, o PulseAudio guarda uns 2 s de som: os ajustes
    // demorariam a ser ouvidos e o fim da gravação seria cortado.
    config.buffer_size = BufferSize::Fixed(config.sample_rate / 100);
    let stream = attempt(config).or_else(|_| {
        config.buffer_size = BufferSize::Default;
        attempt(config)
    });
    let stream = stream.map_err(fail)?;
    stream.play().map_err(fail)?;
    Ok(stream)
}

fn build<T, S>(
    device: &cpal::Device,
    config: StreamConfig,
    source: &Arc<Mutex<S>>,
    failed: &Arc<AtomicBool>,
) -> Result<Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
    S: Source,
{
    use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
    let channels = config.channels as usize;
    let (source, failed) = (source.clone(), failed.clone());
    device.build_output_stream(
        config,
        move |data: &mut [T], _: &_| {
            let Ok(mut source) = source.try_lock() else { return };
            source.update();
            for frame in data.chunks_mut(channels) {
                frame.fill(T::from_sample(source.next().clamp(-1.0, 1.0)));
            }
        },
        move |e: cpal::Error| {
            if !matches!(e.kind(), DeviceChanged | Xrun | RealtimeDenied) {
                failed.store(true, Relaxed);
            }
        },
        None,
    )
}

/// Converte da taxa da gravação para a da saída por interpolação linear.
pub struct Resampler {
    /// Amostras de entrada por amostra de saída.
    pub step: f32,
    fraction: f32,
    pair: [f32; 2],
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        Self { step: from as f32 / to as f32, fraction: 0.0, pair: [0.0; 2] }
    }
    pub fn next(&mut self, mut pull: impl FnMut() -> f32) -> f32 {
        self.fraction += self.step;
        while self.fraction >= 1.0 {
            self.fraction -= 1.0;
            self.pair = [self.pair[1], pull()];
        }
        let [a, b] = self.pair;
        a + (b - a) * self.fraction
    }
}

#[derive(Default)]
struct Progress {
    played: AtomicU64,
    /// O arquivo foi lido até o fim.
    read_all: AtomicBool,
    finished: AtomicBool,
    stop: AtomicBool,
}

/// Uma gravação tocando. Para quando é descartada.
pub struct Playback {
    _stream: Stream,
    progress: Arc<Progress>,
    failed: Arc<AtomicBool>,
    sample_rate: u32,
}

impl Playback {
    pub fn start(path: &Path) -> Result<Self, String> {
        let progress = Arc::new(Progress::default());
        let failed = Arc::new(AtomicBool::new(false));
        let (samples, sample_rate) = read_in_background(path, progress.clone())?;
        let shared = progress.clone();
        let make = |to| FileSource {
            samples,
            progress: shared,
            resampler: Resampler::new(sample_rate, to),
            tail: to * 3 / 10,
        };
        let stream = play(make, failed.clone())?;
        Ok(Self { _stream: stream, progress, failed, sample_rate })
    }

    pub fn seconds(&self) -> u64 {
        self.progress.played.load(Relaxed) / self.sample_rate as u64
    }
    pub fn finished(&self) -> bool {
        self.progress.finished.load(Relaxed)
    }
    pub fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.progress.stop.store(true, Relaxed);
    }
}

/// Lê o arquivo aos poucos numa thread, para gravações longas não encherem a
/// memória nem o disco atrasar o som.
fn read_in_background(
    path: &Path,
    progress: Arc<Progress>,
) -> Result<(rtrb::Consumer<f32>, u32), String> {
    let mut wav = hound::WavReader::open(path)
        .map_err(|e| format!("Não foi possível ler a gravação: {e}"))?;
    let spec = wav.spec();
    if spec.channels != 1 || spec.sample_format != hound::SampleFormat::Int {
        return Err("Formato de gravação não suportado.".into());
    }
    let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
    let (mut tx, rx) = rtrb::RingBuffer::new(spec.sample_rate as usize * 2);
    std::thread::spawn(move || {
        // Um erro no meio encerra a leitura; toca o que foi lido.
        for sample in wav.samples::<i32>().map_while(Result::ok) {
            while tx.is_full() {
                if progress.stop.load(Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = tx.push(sample as f32 * scale);
        }
        progress.read_all.store(true, std::sync::atomic::Ordering::Release);
    });
    Ok((rx, spec.sample_rate))
}

struct FileSource {
    samples: rtrb::Consumer<f32>,
    progress: Arc<Progress>,
    resampler: Resampler,
    /// Silêncio no fim, em amostras, para a saída tocar o que ainda guarda.
    tail: u32,
}

impl Source for FileSource {
    fn update(&mut self) {
        // A ordem importa: só acabou se a leitura terminou antes de esvaziar.
        let read_all = self.progress.read_all.load(std::sync::atomic::Ordering::Acquire);
        if read_all && self.samples.is_empty() && self.tail == 0 {
            self.progress.finished.store(true, Relaxed);
        }
    }
    fn next(&mut self) -> f32 {
        let Self { samples, progress, resampler, tail } = self;
        resampler.next(|| match samples.pop() {
            Ok(v) => {
                progress.played.fetch_add(1, Relaxed);
                v
            }
            Err(_) => {
                if progress.read_all.load(Relaxed) {
                    *tail = tail.saturating_sub(1);
                }
                0.0
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_recording_to_the_end() {
        let path = std::env::temp_dir().join(format!("microfone-ouvir-{}.wav", std::process::id()));
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        // Mais longo que a fila de 2 segundos.
        for _ in 0..8000 * 5 {
            w.write_sample(4_194_304).unwrap();
        }
        w.finalize().unwrap();

        let progress = Arc::new(Progress::default());
        let (samples, rate) = read_in_background(&path, progress.clone()).unwrap();
        let mut source = FileSource {
            samples,
            progress: progress.clone(),
            resampler: Resampler::new(rate, 8000),
            tail: 800,
        };
        let mut half = 0;
        while !progress.finished.load(Relaxed) {
            source.update();
            for _ in 0..400 {
                half += (source.next() == 0.5) as usize;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(progress.played.load(Relaxed), 8000 * 5);
        assert!(half >= 8000 * 5 - 200, "{half}");
        std::fs::remove_file(path).unwrap();
    }
}
