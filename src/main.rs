// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Horus-control: um unico executavel.
//   sem argumentos  -> abre a interface (Tauri + bandeja; janela nativa se faltar o WebView2)
//   com argumentos  -> roda como motor (linha de comando); a interface tambem
//                      chama o proprio executavel assim, escondido.
#![windows_subsystem = "windows"]

#[cfg(windows)]
mod cursor;
mod dib;
mod discovery;
#[cfg(windows)]
mod engine;
#[cfg(target_os = "linux")]
#[path = "engine_linux.rs"]
mod engine;
mod geom;
#[cfg(windows)]
mod gui;
mod keys;
mod net;
#[cfg(windows)]
mod pack;
mod range;
mod secret;
mod ui;
mod updater;
mod wake;

#[cfg(windows)]
use windows::Win32::Foundation::*;
#[cfg(windows)]
use windows::Win32::Storage::FileSystem::*;
#[cfg(windows)]
use windows::Win32::System::Console::*;
#[cfg(windows)]
use windows::core::*;

/// Linux: interface, atualizacao ou motor (o mesmo arquivo, como no Windows).
#[cfg(target_os = "linux")]
fn main() {
    match std::env::args().nth(1).as_deref() {
        None | Some("--autostart") | Some("--no-elevate") => {
            // WebKitGTK com placa de video da NVIDIA no Wayland as vezes abre a janela em branco
            if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
                unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
            }
            ui::run();
        }
        Some("update") => match updater::check() {
            Ok(None) => println!("Ja esta na versao mais recente ({}).", updater::VERSION),
            Ok(Some(r)) => match updater::install(&r) {
                Ok(p) => println!("Atualizado para {}: {}", r.tag, p.display()),
                Err(e) => println!("[erro] {e}"),
            },
            Err(e) => println!("[erro] {e}"),
        },
        Some(_) => {
            if let Err(e) = engine::engine_main() {
                println!("[erro] {e}");
            }
        }
    }
}

#[cfg(windows)]
fn main() -> Result<()> {
    let first = std::env::args().nth(1);
    match first.as_deref() {
        // sem argumentos (ou iniciado com o Windows): interface
        None | Some("--autostart") | Some("--no-elevate") => {
            // administrador: sem isso o Windows barra o controle de janelas elevadas
            // iniciado com o Windows nao pede administrador (nada de aviso do UAC a cada logon)
            let no_elevate = std::env::args().any(|a| a == "--no-elevate" || a == "--autostart");
            if !ui::is_elevated() && !no_elevate && ui::relaunch_elevated() {
                return Ok(());
            }
            if ui::webview2_ok() {
                ui::run();
                Ok(())
            } else {
                // sem WebView2 (Windows enxuto): janela nativa simples
                gui::gui_main()
            }
        }
        // atualizacao pela linha de comando: horus-control update
        Some("update") => {
            attach_console();
            match updater::check() {
                Ok(None) => println!("Ja esta na versao mais recente ({}).", updater::VERSION),
                Ok(Some(r)) => match updater::install(&r) {
                    Ok(p) => println!("Atualizado para {}: {}", r.tag, p.display()),
                    Err(e) => println!("[erro] {e}"),
                },
                Err(e) => println!("[erro] {e}"),
            }
            Ok(())
        }
        Some(_) => {
            attach_console();
            engine::engine_main()
        }
    }
}

#[cfg(windows)]
/// Como o executavel e "windows", ele nao tem console. Se foi aberto de um
/// terminal (sem saida redirecionada), ligamos a saida ao console do terminal.
fn attach_console() {
    unsafe {
        let ok = matches!(GetStdHandle(STD_OUTPUT_HANDLE), Ok(h) if !h.is_invalid() && !h.0.is_null());
        if ok {
            return; // ja tem saida (por exemplo, a interface leu por um pipe)
        }
        if AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
            if let Ok(out) = CreateFileW(
                w!("CONOUT$"),
                GENERIC_WRITE.0,
                FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            ) {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, out);
                let _ = SetStdHandle(STD_ERROR_HANDLE, out);
            }
        }
    }
}
