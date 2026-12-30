//! Gravação em WAV numa thread própria, para o disco nunca atrasar o áudio.

use std::{
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

enum Command {
    Start(PathBuf),
    Stop,
}

pub enum Event {
    Saved { path: PathBuf, lost: u64 },
    Failed(String),
}

/// O que o callback de áudio usa para entregar amostras à gravação.
pub struct Feed {
    ring: rtrb::Producer<f32>,
    state: Arc<State>,
}

#[derive(Default)]
struct State {
    active: AtomicBool,
    written: AtomicU64,
    lost: AtomicU64,
}

impl Feed {
    pub fn push(&mut self, v: f32) {
        if self.state.active.load(SeqCst) && self.ring.push(v).is_err() {
            self.state.lost.fetch_add(1, SeqCst);
        }
    }
}

pub struct Recorder {
    commands: Option<Sender<Command>>,
    events: Receiver<Event>,
    state: Arc<State>,
    sample_rate: u32,
    thread: Option<JoinHandle<()>>,
}

impl Recorder {
    pub fn new(sample_rate: u32) -> (Self, Feed) {
        // Folga de 10 segundos caso o disco demore a responder.
        let (producer, consumer) = rtrb::RingBuffer::new(sample_rate as usize * 10);
        let state = Arc::new(State::default());
        let (commands, command_rx) = channel();
        let (event_tx, events) = channel();
        let worker = Worker {
            ring: consumer,
            state: state.clone(),
            sample_rate,
            events: event_tx,
        };
        let thread = std::thread::spawn(move || worker.run(command_rx));
        let recorder = Self {
            commands: Some(commands),
            events,
            state: state.clone(),
            sample_rate,
            thread: Some(thread),
        };
        (recorder, Feed { ring: producer, state })
    }

    pub fn start(&self, path: PathBuf) {
        self.send(Command::Start(path));
    }
    pub fn stop(&self) {
        self.send(Command::Stop);
    }
    fn send(&self, c: Command) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(c);
        }
    }
    pub fn poll(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
    pub fn seconds(&self) -> f64 {
        self.state.written.load(SeqCst) as f64 / self.sample_rate as f64
    }
    /// Fecha o arquivo em andamento e devolve os avisos que restaram.
    pub fn finish(mut self) -> Vec<Event> {
        self.join();
        self.events.try_iter().collect()
    }
    fn join(&mut self) {
        self.commands = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.join();
    }
}

struct Worker {
    ring: rtrb::Consumer<f32>,
    state: Arc<State>,
    sample_rate: u32,
    events: Sender<Event>,
}

type Wav = hound::WavWriter<BufWriter<File>>;

impl Worker {
    fn run(mut self, commands: Receiver<Command>) {
        let mut current: Option<(Wav, PathBuf)> = None;
        let mut last_flush = Instant::now();
        loop {
            match commands.recv_timeout(Duration::from_millis(20)) {
                Ok(Command::Start(path)) if current.is_none() => match self.create(&path) {
                    Ok(wav) => {
                        while self.ring.pop().is_ok() {} // sobras da gravação anterior
                        self.state.written.store(0, SeqCst);
                        self.state.lost.store(0, SeqCst);
                        self.state.active.store(true, SeqCst);
                        current = Some((wav, path));
                    }
                    Err(e) => self.fail(&path, e),
                },
                Ok(Command::Start(_)) => {}
                Ok(Command::Stop) => self.close(&mut current),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.close(&mut current);
                    return;
                }
            }
            if let Some((wav, path)) = &mut current {
                let mut result = self.drain(wav);
                // Atualiza o cabeçalho a cada segundo: se o programa ou o
                // computador cair, o que já foi gravado continua abrindo.
                if result.is_ok() && last_flush.elapsed() > Duration::from_secs(1) {
                    result = wav.flush();
                    last_flush = Instant::now();
                }
                if let Err(e) = result {
                    self.state.active.store(false, SeqCst);
                    self.fail(path, e);
                    current = None;
                }
            }
        }
    }

    fn create(&self, path: &Path) -> hound::Result<Wav> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // `create_new` nunca sobrescreve uma gravação existente.
        let file = File::create_new(path)?;
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: self.sample_rate,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        };
        hound::WavWriter::new(BufWriter::new(file), spec)
    }

    fn drain(&mut self, wav: &mut Wav) -> hound::Result<()> {
        while let Ok(v) = self.ring.pop() {
            wav.write_sample((v * 8_388_607.0).round() as i32)?;
            self.state.written.fetch_add(1, SeqCst);
        }
        Ok(())
    }

    fn close(&mut self, current: &mut Option<(Wav, PathBuf)>) {
        let Some((mut wav, path)) = current.take() else { return };
        self.state.active.store(false, SeqCst);
        let result = self.drain(&mut wav).and_then(|_| wav.finalize());
        match result {
            Ok(()) => {
                let lost = self.state.lost.load(SeqCst);
                let _ = self.events.send(Event::Saved { path, lost });
            }
            Err(e) => self.fail(&path, e),
        }
    }

    fn fail(&self, path: &Path, e: hound::Error) {
        let msg = format!("Não foi possível gravar em {}: {e}", path.display());
        let _ = self.events.send(Event::Failed(msg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("microfone-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("a.wav")
    }

    fn wait_active(feed: &Feed) {
        while !feed.state.active.load(SeqCst) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn writes_every_sample() {
        let path = temp("ok");
        let (rec, mut feed) = Recorder::new(8000);
        feed.push(0.9); // antes de gravar: ignorada
        rec.start(path.clone());
        wait_active(&feed);
        for i in 0..8000 {
            feed.push(i as f32 / 8000.0);
        }
        let events = rec.finish();
        assert!(matches!(&events[..], [Event::Saved { lost: 0, .. }]));
        let samples: Vec<i32> =
            hound::WavReader::open(&path).unwrap().samples().map(Result::unwrap).collect();
        assert_eq!(samples.len(), 8000);
        assert_eq!(samples[0], 0);
        assert_eq!(samples[4000], 4_194_304);
    }

    #[test]
    fn never_overwrites() {
        let path = temp("existe");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "importante").unwrap();
        let (rec, _feed) = Recorder::new(8000);
        rec.start(path.clone());
        std::thread::sleep(Duration::from_millis(60));
        assert!(matches!(&rec.finish()[..], [Event::Failed(_)]));
        assert_eq!(std::fs::read(&path).unwrap(), b"importante");
    }
}
