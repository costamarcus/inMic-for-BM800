//! Um inMic aberto por vez. Abrir de novo mostra a janela que já existe, mesmo
//! escondida na bandeja.

pub use system::Instance;

#[cfg(not(windows))]
mod system {
    use std::{
        os::unix::net::{UnixListener, UnixStream},
        path::{Path, PathBuf},
    };

    pub struct Instance {
        path: PathBuf,
        listener: Option<UnixListener>,
    }

    impl Instance {
        /// `None` quando já havia um aberto, que foi avisado.
        pub fn claim() -> Option<Self> {
            let folder = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
            let folder = folder.or_else(crate::brand::config_folder).unwrap_or_else(std::env::temp_dir);
            Self::claim_at(&folder.join("inmic.sock"))
        }

        pub(super) fn claim_at(path: &Path) -> Option<Self> {
            if UnixStream::connect(path).is_ok() {
                return None;
            }
            // Ninguém respondeu: se o arquivo existe, sobrou de um fim forçado.
            let _ = std::fs::remove_file(path);
            let _ = path.parent().map(std::fs::create_dir_all);
            let listener = UnixListener::bind(path)
                .inspect_err(|e| eprintln!("Não consegui avisar outras aberturas: {e}"))
                .ok();
            Some(Self { path: path.to_owned(), listener })
        }

        /// Chama `show` cada vez que alguém tenta abrir outro.
        pub fn listen(&self, show: impl Fn() + Send + 'static) {
            let Some(Ok(listener)) = self.listener.as_ref().map(UnixListener::try_clone) else {
                return;
            };
            std::thread::spawn(move || listener.incoming().flatten().for_each(|_| show()));
        }
    }

    impl Drop for Instance {
        fn drop(&mut self) {
            if self.listener.is_some() {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }

    #[cfg(test)]
    #[test]
    fn second_opening_wakes_the_first() {
        let path = std::env::temp_dir().join(format!("inmic-{}.sock", std::process::id()));
        std::fs::write(&path, "resto").unwrap();
        let first = Instance::claim_at(&path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        first.listen(move || tx.send(()).unwrap());
        assert!(Instance::claim_at(&path).is_none());
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        drop(first);
        assert!(!path.exists());
    }
}

#[cfg(windows)]
mod system {
    use std::{ffi::c_void, ptr::null};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(security: *const c_void, manual: i32, state: i32, name: *const u16) -> isize;
        fn GetLastError() -> u32;
        fn SetEvent(event: isize) -> i32;
        fn WaitForSingleObject(object: isize, ms: u32) -> u32;
        fn CloseHandle(object: isize) -> i32;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn AllowSetForegroundWindow(process: u32) -> i32;
    }
    const ALREADY_EXISTS: u32 = 183;

    /// Um evento com nome, que some sozinho quando o programa termina.
    pub struct Instance(isize);

    impl Instance {
        /// `None` quando já havia um aberto, que foi avisado.
        pub fn claim() -> Option<Self> {
            let name: Vec<u16> = "Local\\InCube-inMic-mostrar\0".encode_utf16().collect();
            // SAFETY: o nome termina em zero e vive durante a chamada; o evento
            // só é usado enquanto está aberto.
            unsafe {
                let event = CreateEventW(null(), 0, 0, name.as_ptr());
                if event != 0 && GetLastError() == ALREADY_EXISTS {
                    AllowSetForegroundWindow(u32::MAX); // deixa a outra janela vir à frente
                    SetEvent(event);
                    CloseHandle(event);
                    return None;
                }
                Some(Self(event))
            }
        }

        /// Chama `show` cada vez que alguém tenta abrir outro.
        pub fn listen(&self, show: impl Fn() + Send + 'static) {
            let event = self.0;
            if event == 0 {
                return;
            }
            // SAFETY: o evento fica aberto até o fim do processo.
            std::thread::spawn(move || {
                while unsafe { WaitForSingleObject(event, u32::MAX) } == 0 {
                    show();
                }
            });
        }
    }
}
