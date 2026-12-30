//! Procura versões novas nas releases do GitHub e atualiza o programa.
//!
//! Nada é baixado sem a pessoa pedir. O arquivo só é usado se conferir com a
//! soma SHA-256 publicada na mesma release.

use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde_json::Value;
use sha2::{Digest, Sha256};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const PAGE: &str = "https://github.com/costamarcus/inMic-for-BM800/releases";
const API: &str = "https://api.github.com/repos/costamarcus/inMic-for-BM800/releases/latest";
const FILES: &str = "https://github.com/costamarcus/inMic-for-BM800/releases/download/";
const SUMS: &str = "SHA256SUMS.txt";
const SUFFIX: &str = if cfg!(windows) { "-instalador-windows.exe" } else { "-linux.tar.gz" };
const MAX_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    file: String,
    url: String,
    sums: String,
}

#[derive(Clone, Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    Latest,
    Available(Release),
    Downloading(Release, f32),
    /// Baixado e conferido. Falta fechar o programa e chamar `finish`.
    Ready(Ready),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Ready {
    /// Windows: o instalador. Linux: o programa novo, ao lado do atual.
    file: PathBuf,
    program: PathBuf,
}

#[derive(Clone, Default)]
pub struct Updater(Arc<Mutex<State>>);

impl Updater {
    pub fn state(&self) -> State {
        self.0.lock().map(|s| s.clone()).unwrap_or_default()
    }
    fn set(&self, state: State) {
        if let Ok(mut s) = self.0.lock() {
            *s = state;
        }
    }

    /// `quiet`: ao abrir o programa, ficar sem internet não é motivo de aviso.
    pub fn check(&self, quiet: bool) {
        self.set(State::Checking);
        let me = self.clone();
        std::thread::spawn(move || {
            me.set(match latest(API, FILES) {
                Ok(r) if newer(&r.version, VERSION) => State::Available(r),
                Ok(_) => State::Latest,
                Err(e) => {
                    eprintln!("Procura de atualização: {e}");
                    if quiet { State::Idle } else { State::Failed(e) }
                }
            });
        });
    }

    pub fn download(&self, release: Release) {
        self.set(State::Downloading(release.clone(), 0.0));
        let me = self.clone();
        std::thread::spawn(move || {
            let progress = |p| me.set(State::Downloading(release.clone(), p));
            let ready = std::env::current_exe()
                .map_err(|e| e.to_string())
                .and_then(|program| prepare(&release, &program, progress));
            me.set(match ready {
                Ok(r) => State::Ready(r),
                Err(e) => State::Failed(e),
            });
        });
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(600)))
        // Certificados do sistema: há antivírus e redes de empresa com os seus.
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .user_agent(format!("inMic/{VERSION}"))
        .build()
        .into()
}

fn get(url: &str) -> Result<ureq::Body, String> {
    let response = agent().get(url).call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => "Ainda não há uma release publicada.".to_owned(),
        ureq::Error::StatusCode(c) => format!("O GitHub respondeu com o erro {c}."),
        e => {
            eprintln!("{url}: {e}");
            "Não consegui falar com o GitHub. Confira a internet.".to_owned()
        }
    })?;
    Ok(response.into_body())
}

/// Lê a última release. Só aceita arquivos que comecem com `files`.
fn latest(api: &str, files: &str) -> Result<Release, String> {
    let text = get(api)?.read_to_string().map_err(|e| e.to_string())?;
    parse(&text, files)
}

fn parse(text: &str, files: &str) -> Result<Release, String> {
    let json: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let version = json["tag_name"].as_str().unwrap_or_default().to_owned();
    if numbers(&version).is_none() {
        return Err("A última release tem uma versão que não reconheço.".into());
    }
    let find = |wanted: &dyn Fn(&str) -> bool| {
        json["assets"].as_array()?.iter().find_map(|a| {
            let (name, url) = (a["name"].as_str()?, a["browser_download_url"].as_str()?);
            (wanted(name) && url.starts_with(files)).then(|| (name.to_owned(), url.to_owned()))
        })
    };
    // Logo depois de publicada, a release fica alguns minutos sem os arquivos.
    let missing = "A versão nova ainda está sem os arquivos. Tente daqui a pouco.";
    let (file, url) = find(&|n| n.ends_with(SUFFIX)).ok_or(missing)?;
    let (_, sums) = find(&|n| n == SUMS).ok_or(missing)?;
    let notes = json["body"].as_str().unwrap_or_default().replace('\r', "");
    Ok(Release { version, notes, file, url, sums })
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let all = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(all)
}

fn newer(a: &str, b: &str) -> bool {
    numbers(a) > numbers(b)
}

/// Baixa, confere e deixa tudo pronto para a troca.
fn prepare(r: &Release, program: &Path, progress: impl Fn(f32)) -> Result<Ready, String> {
    let sums = get(&r.sums)?.read_to_string().map_err(|e| e.to_string())?;
    let expected = sums
        .lines()
        .filter_map(|l| l.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim().trim_start_matches('*') == r.file)
        .map(|(sum, _)| sum.to_lowercase())
        .ok_or("A release não traz a soma de conferência do arquivo.")?;

    let body = get(&r.url)?;
    let total = body.content_length().unwrap_or(0);
    let mut reader = body.into_reader().take(MAX_BYTES);
    let (mut data, mut block) = (Vec::new(), [0; 64 * 1024]);
    loop {
        let n = reader.read(&mut block).map_err(|_| "A internet caiu durante o download.")?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&block[..n]);
        if total > 0 {
            progress(data.len() as f32 / total as f32);
        }
    }
    let sum: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if sum != expected {
        return Err("O arquivo baixado não confere com o publicado. Nada foi trocado.".into());
    }
    store(&r.file, &data, program)
}

#[cfg(windows)]
fn store(name: &str, data: &[u8], program: &Path) -> Result<Ready, String> {
    let file = std::env::temp_dir().join(name);
    std::fs::write(&file, data).map_err(|e| format!("Não consegui salvar o instalador: {e}"))?;
    Ok(Ready { file, program: program.to_owned() })
}

/// O programa novo fica na mesma pasta do atual, para a troca ser imediata.
#[cfg(not(windows))]
fn store(_: &str, data: &[u8], program: &Path) -> Result<Ready, String> {
    use std::os::unix::fs::PermissionsExt;
    let folder = program.parent().ok_or("Não encontrei a pasta do programa.")?;
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(data));
    let mut new = Vec::new();
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let is_program = entry.path().is_ok_and(|p| p.file_name() == Some("inmic".as_ref()));
        if is_program && entry.header().entry_type().is_file() {
            entry.read_to_end(&mut new).map_err(|e| e.to_string())?;
        }
    }
    if new.is_empty() {
        return Err("O pacote da release não traz o programa.".into());
    }
    let file = folder.join(".inmic-novo");
    std::fs::write(&file, new)
        .and_then(|_| std::fs::set_permissions(&file, PermissionsExt::from_mode(0o755)))
        .map_err(|e| format!("Não consegui gravar em {}: {e}", folder.display()))?;
    Ok(Ready { file, program: program.to_owned() })
}

/// Troca a versão e abre a nova. Chamada depois que a janela fechou.
pub fn finish(ready: &Ready) -> std::io::Result<()> {
    use std::process::Command;
    if cfg!(windows) {
        // O instalador espera este processo sair e abre o programa no final.
        Command::new(&ready.file).args(["/S", "/ATUALIZAR"]).spawn()?;
    } else {
        std::fs::rename(&ready.file, &ready.program)?;
        Command::new(&ready.program).spawn()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(tag: &str, base: &str) -> String {
        let asset = |n: &str| format!(r#"{{"name":"{n}","browser_download_url":"{base}{tag}/{n}"}}"#);
        format!(
            r#"{{"tag_name":"{tag}","body":"Novo\r\n- a","assets":[{},{},{}]}}"#,
            asset(&format!("inMic-for-BM800-{tag}-linux.tar.gz")),
            asset(&format!("inMic-for-BM800-{tag}-instalador-windows.exe")),
            asset(SUMS),
        )
    }

    #[test]
    fn compares_versions_by_number() {
        assert!(newer("0.0.10", "0.0.9") && newer("v1.0.0", "0.9.9"));
        assert!(!newer("0.0.2", "0.0.2") && !newer("0.0.1", "0.0.2") && !newer("nova", "0.0.1"));
    }

    #[test]
    fn reads_a_release_and_refuses_other_places() {
        let r = parse(&json("0.0.3", FILES), FILES).unwrap();
        assert_eq!((r.version.as_str(), r.notes.as_str()), ("0.0.3", "Novo\n- a"));
        assert!(r.file.ends_with(SUFFIX));
        assert!(parse(&json("0.0.3", "https://exemplo.com/"), FILES).is_err());
        assert!(parse(r#"{"tag_name":"0.0.3","assets":[]}"#, FILES).is_err());
    }

    #[test]
    fn this_version_has_notes() {
        let notes = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("docs/notas/{VERSION}.md"));
        assert!(notes.exists(), "escreva {}", notes.display());
    }

    /// Serve os caminhos pedidos, um por conexão.
    #[cfg(not(windows))]
    fn serve(files: Vec<(String, Vec<u8>)>) -> String {
        use std::io::{BufRead, BufReader, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in server.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                let path = first.split(' ').nth(1).unwrap().trim_start_matches('/').to_owned();
                let (code, data) = match files.iter().find(|f| f.0 == path) {
                    Some(f) => ("200 OK", f.1.as_slice()),
                    None => ("404 Not Found", &[][..]),
                };
                let head = format!(
                    "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(data).unwrap();
            }
        });
        base
    }

    #[cfg(not(windows))]
    #[test]
    fn downloads_checks_and_swaps_the_program() {
        let folder = std::env::temp_dir().join(format!("inmic-teste-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let program = folder.join("inmic");
        std::fs::write(&program, "velho").unwrap();
        let opened = folder.join("abriu");
        let script = format!("#!/bin/sh\necho sim > '{}'\n", opened.display());

        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_size(script.len() as u64);
        header.set_mode(0o755);
        tar.append_data(&mut header, "pasta/inmic", script.as_bytes()).unwrap();
        let package = tar.into_inner().unwrap().finish().unwrap();
        let name = format!("inMic-for-BM800-9.0.0{SUFFIX}");
        let sum: String = Sha256::digest(&package).iter().map(|b| format!("{b:02x}")).collect();

        for good in [false, true] {
            let sum = if good { sum.clone() } else { "0".repeat(64) };
            let base = serve(vec![
                (format!("9.0.0/{name}"), package.clone()),
                (format!("9.0.0/{SUMS}"), format!("{sum}  {name}\n").into_bytes()),
            ]);
            let release = parse(&json("9.0.0", &base), &base).unwrap();
            let ready = prepare(&release, &program, |_| {});
            assert_eq!(std::fs::read_to_string(&program).unwrap(), "velho");
            if good {
                finish(&ready.unwrap()).unwrap();
            } else {
                assert!(ready.unwrap_err().contains("não confere"));
            }
        }
        assert_eq!(std::fs::read_to_string(&program).unwrap(), script);
        for _ in 0..100 {
            if opened.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(opened.exists());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
