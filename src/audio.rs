//! Lista de microfones e captura.

use std::sync::{
    Arc, Mutex,
    mpsc::{Receiver, channel},
};

use cpal::{
    BufferSize, Device, ErrorKind, FromSample, Host, I24, Sample, SampleFormat, SizedSample,
    Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};

use crate::{
    dsp::{Processor, Shared},
    live::Live,
    recorder::{Feed, Recorder},
    virtual_mic::is_ours,
};

pub const DISCONNECTED: &str = "O microfone foi desconectado. Reconecte e atualize a lista.";

#[derive(Clone)]
pub struct Mic {
    pub id: String,
    pub name: String,
    device: Device,
}

/// No Linux usa o servidor de som (PipeWire ou PulseAudio), que mostra nomes
/// legíveis e divide o microfone com outros programas. Sem ele, usa ALSA.
pub fn host() -> Host {
    #[cfg(target_os = "linux")]
    if let Ok(h) = cpal::host_from_id(cpal::HostId::PulseAudio) {
        return h;
    }
    cpal::default_host()
}

pub fn list(host: &Host) -> Result<Vec<Mic>, String> {
    let devices = host.input_devices().map_err(|e| e.to_string())?;
    Ok(devices
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            // "Monitor" é o som que sai do computador, não um microfone.
            if id.ends_with(".monitor") {
                return None;
            }
            let name = device.description().ok()?.name().to_owned();
            if is_ours(&id, &name) {
                return None;
            }
            Some(Mic { id, name, device })
        })
        .collect())
}

pub fn default_id(host: &Host) -> Option<String> {
    Some(host.default_input_device()?.id().ok()?.to_string())
}

pub struct Capture {
    pub stream: Stream,
    pub recorder: Recorder,
    pub sample_rate: u32,
    /// Som original, para o teste de antes e depois.
    pub raw: rtrb::Consumer<f32>,
    /// Som tratado, para o microfone virtual.
    pub live: Live,
    /// O mesmo som, para o retorno ao vivo.
    pub monitor: Live,
    errors: Receiver<String>,
}

impl Capture {
    pub fn open(mic: &Mic, shared: &Arc<Shared>) -> Result<Self, String> {
        let supported = input_config(&mic.device).map_err(explain)?;
        let format = supported.sample_format();
        let sample_rate = supported.sample_rate();
        let mut config: StreamConfig = supported.into();
        config.buffer_size = BufferSize::Fixed(sample_rate / 100); // 10 ms
        let attempt = |config| match format {
            SampleFormat::F32 => build::<f32>(mic, config, shared),
            SampleFormat::I16 => build::<i16>(mic, config, shared),
            SampleFormat::I24 => build::<I24>(mic, config, shared),
            SampleFormat::I32 => build::<i32>(mic, config, shared),
            SampleFormat::U8 => build::<u8>(mic, config, shared),
            other => Err(format!("Formato de áudio não suportado: {other}")),
        };
        // Nem todo aparelho aceita 10 ms; nesse caso vale o padrão do sistema.
        attempt(config).or_else(|_| {
            config.buffer_size = BufferSize::Default;
            attempt(config)
        })
    }

    /// Erro que interrompeu a captura, se houve algum.
    pub fn error(&self) -> Option<String> {
        self.errors.try_recv().ok()
    }
}

/// Prefere 48 kHz, a taxa em que a redução de ruído trabalha melhor.
fn input_config(device: &Device) -> Result<cpal::SupportedStreamConfig, cpal::Error> {
    let default = device.default_input_config()?;
    if default.sample_rate() == 48_000 {
        return Ok(default);
    }
    let better = device.supported_input_configs()?.find_map(|range| {
        (range.channels() == default.channels() && range.sample_format() == default.sample_format())
            .then(|| range.try_with_sample_rate(48_000))
            .flatten()
    });
    Ok(better.unwrap_or(default))
}

fn build<T>(mic: &Mic, config: StreamConfig, shared: &Arc<Shared>) -> Result<Capture, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let (recorder, mut feed): (Recorder, Feed) = Recorder::new(config.sample_rate);
    let (tx, errors) = channel();
    let (mut raw_tx, raw) = rtrb::RingBuffer::new(config.sample_rate as usize);
    let (mut live_tx, live) = rtrb::RingBuffer::new(config.sample_rate as usize);
    let (mut monitor_tx, monitor) = rtrb::RingBuffer::new(config.sample_rate as usize);
    let shared = shared.clone();
    let mut processor = Processor::new(config.sample_rate, &shared);
    let channels = config.channels as usize;
    let stream = mic
        .device
        .build_input_stream(
            config,
            move |data: &[T], _: &_| {
                let input = data.iter().map(|&s| f32::from_sample(s));
                processor.process(input, channels, &shared, |original, v| {
                    let _ = raw_tx.push(original); // cheio quando ninguém está testando
                    let _ = live_tx.push(v);
                    let _ = monitor_tx.push(v);
                    feed.push(v);
                });
            },
            move |e: cpal::Error| match e.kind() {
                // Avisos: a captura continua.
                ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied => {}
                _ => {
                    let _ = tx.send(explain(e));
                }
            },
            None,
        )
        .map_err(explain)?;
    stream.play().map_err(explain)?;
    let (live, monitor) = (Arc::new(Mutex::new(live)), Arc::new(Mutex::new(monitor)));
    let sample_rate = config.sample_rate;
    Ok(Capture { stream, recorder, sample_rate, raw, live, monitor, errors })
}

pub fn explain(e: cpal::Error) -> String {
    match e.kind() {
        ErrorKind::DeviceNotAvailable => DISCONNECTED.into(),
        ErrorKind::DeviceBusy => "Outro programa está usando o microfone.".into(),
        ErrorKind::PermissionDenied => {
            "O sistema bloqueou o acesso ao microfone. Verifique as permissões de privacidade.".into()
        }
        _ => format!("Erro no microfone: {e}"),
    }
}

/// Texto do `--diagnostico`: microfones, formatos e ganho no aparelho.
pub fn diagnostics() -> String {
    let host = host();
    let mut out = format!("Sistema de áudio: {:?}\n", host.id());
    let default = default_id(&host);
    match list(&host) {
        Err(e) => out += &format!("Erro ao listar: {e}\n"),
        Ok(mics) => {
            for m in mics {
                let mark = if Some(&m.id) == default.as_ref() { " (padrão)" } else { "" };
                out += &format!("\n{}{mark}\n  id: {}\n", m.name, m.id);
                match m.device.default_input_config() {
                    Ok(c) => {
                        out += &format!(
                            "  {} Hz, {} canal(is), {}\n",
                            c.sample_rate(),
                            c.channels(),
                            c.sample_format()
                        )
                    }
                    Err(e) => out += &format!("  sem formato: {e}\n"),
                }
                #[cfg(target_os = "linux")]
                if let Some(hw) = hardware_gain(&m.id) {
                    out += &format!("  ganho no aparelho: {}\n", if hw { "sim" } else { "não" });
                }
            }
        }
    }
    out
}

/// O servidor de som marca com HW_VOLUME_CTRL as entradas com ganho próprio.
#[cfg(target_os = "linux")]
fn hardware_gain(id: &str) -> Option<bool> {
    let out = std::process::Command::new("pactl")
        .env("LC_ALL", "C")
        .args(["list", "sources"])
        .output()
        .ok()?;
    parse_hardware_gain(&String::from_utf8_lossy(&out.stdout), id)
}

#[cfg(target_os = "linux")]
fn parse_hardware_gain(text: &str, id: &str) -> Option<bool> {
    let mut ours = false;
    for line in text.lines().map(str::trim) {
        if let Some(name) = line.strip_prefix("Name: ") {
            ours = id.ends_with(name);
        } else if ours && let Some(flags) = line.strip_prefix("Flags:") {
            return Some(flags.contains("HW_VOLUME_CTRL"));
        }
    }
    None
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn reads_hardware_gain_flag() {
        let t = "Source #1\n\tName: a\n\tFlags: LATENCY\nSource #2\n\tName: usb\n\tFlags: HARDWARE HW_VOLUME_CTRL\n";
        assert_eq!(super::parse_hardware_gain(t, "pulseaudio:usb"), Some(true));
        assert_eq!(super::parse_hardware_gain(t, "pulseaudio:a"), Some(false));
        assert_eq!(super::parse_hardware_gain(t, "pulseaudio:x"), None);
    }
}
