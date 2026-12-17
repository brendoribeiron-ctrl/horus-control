// Horus-control: um unico executavel.
//   sem argumentos  -> abre a interface (janela + bandeja)
//   com argumentos  -> roda como motor (linha de comando); a interface tambem
//                      chama o proprio executavel assim, escondido.
#![windows_subsystem = "windows"]

mod engine;
mod gui;
mod net;

use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Console::*;
use windows::core::*;

fn main() -> Result<()> {
    if std::env::args().len() > 1 {
        attach_console();
        engine::engine_main()
    } else {
        gui::gui_main()
    }
}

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
