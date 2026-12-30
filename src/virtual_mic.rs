//! Microfone virtual: entrega a voz tratada a outros programas.
//!
//! No Linux, cria uma saída interna e um microfone ligado a ela, pelo servidor
//! de som (PipeWire ou PulseAudio). No Windows, usa o VB-CABLE instalado.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};

use cpal::{Host, Stream, traits::HostTrait};

use crate::{
    audio::Capture,
    live::LiveSource,
    playback::play_on,
};

/// Nome que os outros programas mostram.
pub const NAME: &str = if cfg!(windows) { "CABLE Output" } else { "Microfone tratado" };

pub struct VirtualMic {
    stream: Option<Stream>,
    failed: Arc<AtomicBool>,
    route: system::Route,
}

impl VirtualMic {
    pub fn start(host: &Host, capture: Option<&Capture>) -> Result<Self, String> {
        let route = system::Route::create()?;
        let mut mic = Self { stream: None, failed: Arc::default(), route };
        if let Some(c) = capture {
            mic.attach(host, c)?;
        }
        Ok(mic)
    }

    /// Passa a enviar o som desta captura. Chamada também ao trocar de microfone.
    pub fn attach(&mut self, host: &Host, capture: &Capture) -> Result<(), String> {
        self.stream = None;
        self.failed = Arc::default();
        let device = self.route.output(host)?;
        let (live, rate) = (capture.live.clone(), capture.sample_rate);
        let make = |to| LiveSource::new(live, rate, to, 40);
        self.stream = Some(play_on(&device, make, self.failed.clone())?);
        self.route.pin_output();
        Ok(())
    }

    pub fn failed(&self) -> bool {
        self.failed.load(Relaxed)
    }
}

/// O próprio microfone virtual não pode ser escolhido como entrada.
pub fn is_ours(id: &str, name: &str) -> bool {
    id.contains(system::SOURCE) || name.contains(system::SOURCE)
}

fn find_output(host: &Host, matches: impl Fn(&str, &str) -> bool) -> Option<cpal::Device> {
    use cpal::traits::DeviceTrait;
    host.output_devices().ok()?.find(|d| {
        let id = d.id().map(|i| i.to_string()).unwrap_or_default();
        let name = d.description().map(|n| n.name().to_owned()).unwrap_or_default();
        matches(&id, &name)
    })
}

#[cfg(target_os = "linux")]
mod system {
    use std::{process::Command, time::Duration};

    pub const SOURCE: &str = "microfone_tratado";
    const SINK: &str = "microfone_saida_";

    /// Módulos carregados no servidor de som. São retirados ao descartar.
    pub struct Route {
        sink: String,
        modules: Vec<String>,
        previous_default: Option<String>,
    }

    fn pactl(args: &[&str]) -> Result<String, String> {
        let out = Command::new("pactl").env("LC_ALL", "C").args(args).output().map_err(|_| {
            "Falta o comando pactl. Instale o pacote pulseaudio-utils.".to_owned()
        })?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned());
        }
        let why = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        Err(format!("O servidor de som recusou o microfone virtual: {why}"))
    }

    /// Prende a captura ao microfone escolhido. Sem isso, o PipeWire a leva
    /// junto quando o microfone padrão muda, e o programa ouviria a si mesmo.
    /// Só vale depois da mudança: prender ao padrão atual é o mesmo que segui-lo.
    pub fn pin_capture(id: &str) {
        let source = id.split_once(':').map_or(id, |(_, name)| name);
        if let Some(stream) = newest_stream("source-outputs", "Source Output #") {
            let _ = pactl(&["move-source-output", &stream, source]);
        }
    }

    /// Número do fluxo mais recente aberto por este programa.
    fn newest_stream(kind: &str, title: &str) -> Option<String> {
        let list = pactl(&["list", kind]).ok()?;
        newest_of(&list, title, &format!("cpal-pulseaudio-{}\"", std::process::id()))
    }

    fn newest_of(list: &str, title: &str, owner: &str) -> Option<String> {
        list.split(title)
            .skip(1)
            .filter(|block| block.contains(owner))
            .filter_map(|block| block.lines().next()?.trim().parse::<u32>().ok())
            .max()
            .map(|n| n.to_string())
    }

    impl Route {
        /// Prende o envio à saída interna, para a voz nunca ir parar nas caixas
        /// de som se a saída padrão mudar.
        pub fn pin_output(&self) {
            if let Some(stream) = newest_stream("sink-inputs", "Sink Input #") {
                let _ = pactl(&["move-sink-input", &stream, &self.sink]);
            }
        }

        pub fn create() -> Result<Self, String> {
            remove_leftovers();
            let previous_default = pactl(&["get-default-source"])
                .ok()
                .filter(|s| !s.is_empty() && !s.starts_with('@') && s != SOURCE);
            let sink = format!("{SINK}{}", std::process::id());
            // A partir daqui, um erro descarta `route` e retira o que foi criado.
            let mut route = Self { sink, modules: vec![], previous_default };
            route.load(&[
                "module-null-sink",
                &format!("sink_name={}", route.sink),
                "rate=48000",
                "channels=1",
                "sink_properties='device.description=\"Microfone (interno)\"'",
            ])?;
            route.load(&[
                "module-remap-source",
                &format!("source_name={SOURCE}"),
                &format!("master={}.monitor", route.sink),
                "source_properties='device.description=\"Microfone tratado\"'",
            ])?;
            // Assim, programas que usam o microfone padrão já recebem a voz tratada.
            pactl(&["set-default-source", SOURCE])?;
            Ok(route)
        }

        fn load(&mut self, args: &[&str]) -> Result<(), String> {
            let args: Vec<&str> = std::iter::once("load-module").chain(args.iter().copied()).collect();
            self.modules.push(pactl(&args)?);
            Ok(())
        }

        pub fn output(&self, host: &cpal::Host) -> Result<cpal::Device, String> {
            // O servidor pode levar um instante para anunciar a saída nova.
            for _ in 0..20 {
                if let Some(d) = super::find_output(host, |id, _| id.ends_with(&self.sink)) {
                    return Ok(d);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err("O microfone virtual precisa do PipeWire ou do PulseAudio.".into())
        }
    }

    impl Drop for Route {
        fn drop(&mut self) {
            // Só devolve o padrão se a pessoa não escolheu outro nesse meio-tempo.
            if let Some(previous) = &self.previous_default
                && pactl(&["get-default-source"]).is_ok_and(|now| now == SOURCE)
            {
                let _ = pactl(&["set-default-source", previous]);
            }
            for id in self.modules.iter().rev() {
                let _ = pactl(&["unload-module", id]);
            }
        }
    }

    /// Retira o que sobrou de uma execução que não terminou direito.
    pub fn remove_leftovers() {
        let Ok(list) = pactl(&["list", "short", "modules"]) else { return };
        for line in list.lines().rev() {
            if let Some((module, pid)) = parse_module(line)
                && !still_running(pid)
            {
                let _ = pactl(&["unload-module", module]);
            }
        }
    }

    /// Confere pelo executável, porque o número pode já ser de outro programa.
    fn still_running(pid: u32) -> bool {
        let name = |link: &str| {
            let path = std::fs::read_link(link).ok()?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            // O sistema acrescenta isto quando o arquivo foi substituído.
            Some(name.trim_end_matches(" (deleted)").to_owned())
        };
        name(&format!("/proc/{pid}/exe")).is_some_and(|n| Some(n) == name("/proc/self/exe"))
    }

    /// Número do módulo e do processo que o criou, se for um dos nossos.
    fn parse_module(line: &str) -> Option<(&str, u32)> {
        let (_, rest) = line.split_once(SINK)?;
        let digits = rest.split(|c: char| !c.is_ascii_digit()).next()?;
        Some((line.split_whitespace().next()?, digits.parse().ok()?))
    }

    #[cfg(test)]
    mod tests {
        use super::{newest_of, parse_module};

        #[test]
        fn finds_only_our_newest_stream() {
            let list = "Sink Input #7\n\tapplication.name = \"cpal-pulseaudio-12\"\nSink Input #9\n\tapplication.name = \"cpal-pulseaudio-12\"\nSink Input #11\n\tapplication.name = \"cpal-pulseaudio-123\"\n";
            let owner = "cpal-pulseaudio-12\"";
            assert_eq!(newest_of(list, "Sink Input #", owner).as_deref(), Some("9"));
        }

        #[test]
        fn recognizes_only_our_modules() {
            let ours = "536870917\tmodule-remap-source\tsource_name=microfone_tratado master=microfone_saida_321.monitor\t";
            assert_eq!(parse_module(ours), Some(("536870917", 321)));
            assert_eq!(parse_module("5\tmodule-null-sink\tsink_name=outra\t"), None);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod system {
    pub const SOURCE: &str = "CABLE Output";

    pub struct Route;

    impl Route {
        pub fn create() -> Result<Self, String> {
            Ok(Self)
        }
        pub fn pin_output(&self) {}
        pub fn output(&self, host: &cpal::Host) -> Result<cpal::Device, String> {
            super::find_output(host, |_, name| name.contains("CABLE Input"))
                .ok_or_else(|| super::NEEDS_CABLE.into())
        }
    }

    pub fn remove_leftovers() {}
    pub fn pin_capture(_: &str) {}
}

pub use system::{pin_capture, remove_leftovers};

/// Aviso para quem ainda não tem o VB-CABLE. A janela mostra o link ao lado.
pub const NEEDS_CABLE: &str = "Falta instalar o VB-CABLE, da VB-Audio (gratuito, aceita doações).";
pub const CABLE_URL: &str = "https://vb-audio.com/Cable/";
