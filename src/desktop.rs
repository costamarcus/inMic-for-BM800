//! Linux: põe o inMic no menu de aplicativos. É também daí que a barra e o dock
//! tiram o nome e o ícone da janela. Também tira da barra a janela minimizada.

use std::path::Path;

const ICON: &[u8] = include_bytes!("../assets/inmic.png");

pub fn register() {
    let (Some(dirs), Ok(program)) = (directories::BaseDirs::new(), std::env::current_exe()) else {
        return;
    };
    if let Err(e) = write(dirs.data_dir(), &program) {
        eprintln!("Não consegui criar o atalho no menu: {e}");
    }
}

fn write(data: &Path, program: &Path) -> std::io::Result<()> {
    let icon = data.join("icons/hicolor/256x256/apps/inmic.png");
    let entry = data.join("applications/inmic.desktop");
    let text = entry_text(&program.display().to_string(), &icon.display().to_string());
    for (file, content) in [(&icon, ICON), (&entry, text.as_bytes())] {
        // Só grava quando muda: o programa pode ter ido para outra pasta.
        if std::fs::read(file).is_ok_and(|now| now == content) {
            continue;
        }
        std::fs::create_dir_all(file.parent().unwrap_or(data))?;
        std::fs::write(file, content)?;
    }
    Ok(())
}

/// Pede ao gerenciador que esqueça uma janela já minimizada. Esconder não basta:
/// ela já está fora da tela, e o X11 não avisaria ninguém (ICCCM, 4.1.4).
pub fn withdraw(frame: &eframe::Frame) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let window = match frame.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Xlib(h)) => h.window as u32,
        Ok(RawWindowHandle::Xcb(h)) => h.window.get(),
        _ => return,
    };
    if let Err(e) = send_unmap(window) {
        eprintln!("Não consegui tirar a janela da barra: {e}");
    }
}

fn send_unmap(window: u32) -> Result<(), Box<dyn std::error::Error>> {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ConnectionExt, EventMask, UNMAP_NOTIFY_EVENT, UnmapNotifyEvent},
    };
    let (x, screen) = x11rb::connect(None)?;
    let root = x.setup().roots[screen].root;
    let event = UnmapNotifyEvent {
        response_type: UNMAP_NOTIFY_EVENT,
        sequence: 0,
        event: root,
        window,
        from_configure: false,
    };
    let to = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
    x.send_event(false, root, to, event)?.check()?;
    Ok(())
}

/// Sem o programa no lugar, `TryExec` faz o atalho sumir do menu.
fn entry_text(program: &str, icon: &str) -> String {
    let plain = |s: &str| s.replace('\\', "\\\\");
    let mut quoted = String::new();
    for c in program.chars() {
        match c {
            '\\' => quoted += "\\\\\\\\",
            '"' | '`' | '$' => quoted.extend(["\\\\", c.encode_utf8(&mut [0; 4])]),
            '%' => quoted += "%%",
            c => quoted.push(c),
        }
    }
    format!(
        "[Desktop Entry]\nType=Application\nName={}\nComment=Grave, melhore e troque a voz do microfone\n\
         Exec=\"{quoted}\"\nTryExec={}\nIcon={}\nTerminal=false\n\
         Categories=AudioVideo;Audio;Recorder;\nKeywords=microfone;voz;gravar;efeitos;\n\
         StartupWMClass={}\n",
        crate::brand::APP,
        plain(program),
        plain(icon),
        crate::brand::ID,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_once_and_follows_the_program() {
        let data = std::env::temp_dir().join(format!("inmic-menu-{}", std::process::id()));
        write(&data, Path::new("/a b/inmic")).unwrap();
        let entry = data.join("applications/inmic.desktop");
        let text = std::fs::read_to_string(&entry).unwrap();
        assert!(text.contains("Exec=\"/a b/inmic\"\nTryExec=/a b/inmic\n"));
        assert!(data.join("icons/hicolor/256x256/apps/inmic.png").exists());
        write(&data, Path::new("/novo/inmic")).unwrap();
        assert!(std::fs::read_to_string(&entry).unwrap().contains("Exec=\"/novo/inmic\""));
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn escapes_special_characters() {
        assert!(entry_text("/a$b/100%", "").contains("Exec=\"/a\\\\$b/100%%\""));
    }
}
