// Interface do Horus-control (Dioxus desktop). Ela nao mexe em mouse nem teclado:
// abre este mesmo executavel como motor (engine.rs), escondido, e mostra o que ele diz.

use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use dioxus::desktop::trayicon::{init_tray_icon, menu::{Menu, MenuItem}, Icon, TrayIconEvent, MouseButton, MouseButtonState};
use dioxus::desktop::{use_tray_icon_event_handler, use_tray_menu_event_handler, use_window};
use dioxus::desktop::{Config, LogicalSize, WindowBuilder, WindowCloseBehaviour};
use dioxus::prelude::*;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use windows::Win32::System::Registry::*;
use windows::core::w;

use crate::engine::{hk_name, Hk, DEFAULT_HK};

const CSS: &str = include_str!("ui.css");

const MODES: [(&str, &str); 5] = [
    ("Vai e volta", "Um mouse e um teclado controlam os dois PCs, passando pela borda da tela."),
    ("Receber mouse 2", "Este PC tem o monitor; o mouse de outro PC aparece aqui como segundo cursor."),
    ("Enviar mouse 2", "Este PC tem o mouse; ele controla o segundo cursor do PC que recebe."),
    ("2 mouses neste PC", "Dois mouses ligados a este PC, cada um com seu cursor. Nao usa rede."),
    ("2 cursores nos 2 PCs", "Cada PC mostra o cursor do outro. Segure uma tecla para o seu mouse mexer o cursor do outro."),
];

const HK_ROWS: [(&str, &str); 5] = [
    ("Voltar ao PC de origem", "Leva o cursor ao meio do monitor de origem."),
    ("Alternar entre os PCs", "Passa o controle sem usar a borda."),
    ("Sair do programa", ""),
    ("Ligar/desligar envio", "So no modo Enviar mouse 2."),
    ("Segurar: mexer o cursor do outro", "So no modo 2 cursores. Aceita Ctrl, Alt ou Shift direitos."),
];

// ---------------------------------------------------------------- motor (processo filho)

enum Ev {
    Line(String),
    Died,
}

static CHILD: Mutex<Option<Child>> = Mutex::new(None);
static TX: OnceLock<UnboundedSender<Ev>> = OnceLock::new();
static RX: Mutex<Option<UnboundedReceiver<Ev>>> = Mutex::new(None);

/// Poe o motor num Job Object do Windows: se a interface fechar de qualquer jeito (botao X,
/// Gerenciador de Tarefas, queda), o Windows encerra o motor junto e nada fica em segundo plano.
fn kill_with_us(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::JobObjects::*;
    static JOB: OnceLock<isize> = OnceLock::new();
    let job = *JOB.get_or_init(|| unsafe {
        let Ok(j) = CreateJobObjectW(None, None) else { return 0 };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(
            j,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        j.0 as isize
    });
    if job != 0 {
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(job as *mut _), HANDLE(child.as_raw_handle()));
        }
    }
}

#[derive(Clone, PartialEq)]
enum Upd {
    Idle,
    Busy(&'static str),
    Latest,
    Available(crate::updater::Release),
    Error(String),
}

/// Encerra de vez: motor e interface.
fn quit_app() {
    stop_engine();
    std::process::exit(0);
}

fn stop_engine() {
    if let Some(mut c) = CHILD.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    crate::engine::show_cursor();
}

fn start_engine(mode: usize, ip: &str, port: &str, pass: &str, side: u8) -> Result<(), String> {
    let port = if port.trim().is_empty() { "7777" } else { port.trim() }.to_string();
    let ip = ip.trim().to_string();
    let side = ["left", "right", "top", "bottom"][side as usize % 4];
    let mut args: Vec<String> = match mode {
        0 => vec!["link".into(), port, "-".into(), side.into()],
        1 => vec!["receive".into(), port, "-".into()],
        2 => vec!["send".into(), ip.clone(), port, "-".into()],
        4 => vec!["dual".into(), port, "-".into()],
        _ => vec!["local".into()],
    };
    if (mode == 0 || mode == 4) && !ip.is_empty() {
        args.push(ip);
    }
    let exe = std::env::current_exe().map_err(|e| format!("Nao achei o proprio executavel: {e}"))?;
    let mut child = Command::new(exe)
        .args(&args)
        .env("HORUS_PASSWORD", pass)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|e| format!("Falha ao iniciar o motor: {e}"))?;
    let readers = [
        child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|e| Box::new(e) as Box<dyn std::io::Read + Send>),
    ];
    kill_with_us(&child);
    *CHILD.lock().unwrap() = Some(child);
    let tx = TX.get().unwrap().clone();
    for (i, r) in readers.into_iter().flatten().enumerate() {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(r).lines().map_while(|l| l.ok()) {
                let _ = tx.send(Ev::Line(line));
            }
            // fim da saida sem ninguem ter chamado stop_engine: o motor caiu
            if i == 0 && CHILD.lock().unwrap().is_some() {
                let _ = tx.send(Ev::Died);
            }
        });
    }
    Ok(())
}

// ---------------------------------------------------------------- configuracao

fn config_path() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    std::path::Path::new(&base).join("horus-control").join("config.ini")
}

const HK_KEYS: [&str; 5] = ["hk_ret", "hk_switch", "hk_quit", "hk_send", "hk_hold"];

#[derive(Clone, PartialEq)]
struct Cfg {
    mode: usize,
    ip: String,
    port: String,
    pass: String,
    side: u8,
    auto: bool,
    two: bool, // vai e volta: o mouse que chega do outro PC vira um 2o cursor
    hk: [Hk; 5],
}

impl Cfg {
    fn load() -> Option<Cfg> {
        let txt = std::fs::read_to_string(config_path()).ok()?;
        let mut c = Cfg { mode: 0, ip: String::new(), port: "7777".into(), pass: String::new(), side: 1, auto: false, two: true, hk: DEFAULT_HK };
        for line in txt.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k {
                "mode" => c.mode = v.parse::<usize>().unwrap_or(0).min(4),
                "ip" => c.ip = v.into(),
                "port" => c.port = v.into(),
                "pass" => c.pass = v.into(),
                "side" => c.side = v.parse::<u8>().unwrap_or(1).min(3),
                "auto" => c.auto = v == "1",
                "two_cursors" => c.two = v != "0",
                other => {
                    if let (Some(i), Some((m, vk))) = (HK_KEYS.iter().position(|x| *x == other), v.split_once(':')) {
                        if let (Ok(m), Ok(vk)) = (m.parse::<u32>(), vk.parse::<u32>()) {
                            if vk != 0 {
                                c.hk[i] = Hk { mods: m & 7, vk };
                            }
                        }
                    }
                }
            }
        }
        Some(c)
    }

    fn save(&self) {
        let p = config_path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let mut t = format!(
            "mode={}\nip={}\nport={}\npass={}\nside={}\nauto={}\ntwo_cursors={}\n",
            self.mode, self.ip, self.port, self.pass, self.side, self.auto as u8, self.two as u8
        );
        for (k, h) in HK_KEYS.iter().zip(self.hk.iter()) {
            t += &format!("{k}={}:{}\n", h.mods, h.vk);
        }
        let _ = std::fs::write(p, t);
    }
}

/// Onde o programa fica instalado para iniciar com o Windows (pasta do usuario, como os apps comuns).
pub fn installed_exe() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::Path::new(&base).join("Programs").join("Horus-control").join("horus-control.exe"))
}

/// Iniciar com o Windows do jeito padrao: copia o exe para %LOCALAPPDATA%\Programs\Horus-control
/// e grava a chave Run do usuario. Abre sem pedir administrador (o atalho normal continua pedindo).
pub fn set_autostart(on: bool) -> Result<(), String> {
    remove_old_task();
    let mut key = HKEY::default();
    unsafe {
        RegOpenKeyExW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"), Some(0), KEY_SET_VALUE, &mut key)
            .ok()
            .map_err(|e| format!("nao consegui abrir a lista de programas de inicializacao: {e}"))?;
    }
    let result = (|| {
        if !on {
            unsafe { let _ = RegDeleteValueW(key, w!("HorusControl")); }
            // tira a copia instalada (se nao for ela que esta aberta agora)
            if let (Some(dest), Ok(me)) = (installed_exe(), std::env::current_exe()) {
                if me != dest && std::fs::remove_file(&dest).is_ok() {
                    if let Some(d) = dest.parent() {
                        let _ = std::fs::remove_dir(d);
                    }
                }
            }
            return Ok(());
        }
        let dest = installed_exe().ok_or("pasta do usuario desconhecida")?;
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        if me != dest {
            if let Some(d) = dest.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("nao consegui criar {}: {e}", d.display()))?;
            }
            if let Err(e) = std::fs::copy(&me, &dest) {
                // a copia instalada pode estar aberta; se ja existe, serve
                if !dest.exists() {
                    return Err(format!("nao consegui copiar o programa para {}: {e}", dest.display()));
                }
            }
        }
        let cmd = format!("\"{}\" --autostart", dest.display());
        let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
        unsafe { RegSetValueExW(key, w!("HorusControl"), None, REG_SZ, Some(bytes)) }
            .ok()
            .map_err(|e| format!("nao consegui gravar a inicializacao: {e}"))
    })();
    unsafe { let _ = RegCloseKey(key); }
    result
}

/// As versoes ate a 0.5.4 usavam uma tarefa agendada de administrador; se ela existir, sai.
fn remove_old_task() {
    let mut k = HKEY::default();
    let exists = unsafe {
        RegOpenKeyExW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Schedule\\TaskCache\\Tree\\HorusControl"), Some(0), KEY_READ, &mut k).is_ok()
    };
    if exists {
        unsafe { let _ = RegCloseKey(k); }
        let _ = Command::new("schtasks")
            .args(["/Delete", "/TN", "HorusControl", "/F"])
            .creation_flags(0x0800_0000)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// O processo esta rodando como administrador? Sem isso o Windows barra o envio de mouse e
/// teclado para janelas de administrador (Gerenciador de Tarefas, UAC...).
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut el = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(tok, TokenElevation, Some(&mut el as *mut _ as *mut _), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len).is_ok();
        let _ = CloseHandle(tok);
        ok && el.TokenIsElevated != 0
    }
}

/// Reabre este executavel pedindo administrador (aviso do UAC). true = o pedido foi aceito
/// e este processo deve fechar; false = o usuario recusou.
pub fn relaunch_elevated() -> bool {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let Ok(exe) = std::env::current_exe() else { return false };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = windows::core::HSTRING::from(exe.as_os_str());
    let args = windows::core::HSTRING::from(args.join(" "));
    unsafe {
        let r = ShellExecuteW(None, w!("runas"), &exe, &args, None, SW_SHOWNORMAL);
        r.0 as isize > 32
    }
}

/// A interface precisa do runtime WebView2. Sem ele (comum em Windows enxuto), main.rs
/// abre a janela nativa antiga em vez de falhar.
pub fn webview2_ok() -> bool {
    unsafe {
        let places = [
            (HKEY_LOCAL_MACHINE, w!("SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}")),
            (HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}")),
            (HKEY_CURRENT_USER, w!("Software\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}")),
        ];
        for (root, path) in places {
            let mut key = HKEY::default();
            if RegOpenKeyExW(root, path, Some(0), KEY_READ, &mut key).is_err() {
                continue;
            }
            let mut buf = [0u16; 64];
            let mut len = (buf.len() * 2) as u32;
            let ok = RegQueryValueExW(key, w!("pv"), None, None, Some(buf.as_mut_ptr() as *mut u8), Some(&mut len)).is_ok();
            let _ = RegCloseKey(key);
            if ok {
                let s = String::from_utf16_lossy(&buf[..(len as usize / 2).min(64)]);
                let s = s.trim_end_matches('\0');
                if !s.is_empty() && s != "0.0.0.0" {
                    return true;
                }
            }
        }
        false
    }
}

// ---------------------------------------------------------------- teclas

/// Nome de tecla do navegador (KeyboardEvent.code) para codigo virtual do Windows.
/// `solo` aceita Ctrl/Alt/Shift da direita sozinhos (so para a tecla de segurar).
fn code_to_vk(code: &str, solo: bool) -> Option<u32> {
    if let Some(l) = code.strip_prefix("Key") {
        return l.bytes().next().filter(|b| b.is_ascii_uppercase()).map(|b| b as u32);
    }
    if let Some(d) = code.strip_prefix("Digit") {
        return d.bytes().next().filter(|b| b.is_ascii_digit()).map(|b| b as u32);
    }
    if let Some(n) = code.strip_prefix("Numpad") {
        if let Some(d) = n.bytes().next().filter(|b| b.is_ascii_digit() && n.len() == 1) {
            return Some(0x60 + (d - b'0') as u32);
        }
    }
    if let Some(n) = code.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x6F + n);
        }
    }
    Some(match code {
        "Pause" => 0x13,
        "ScrollLock" => 0x91,
        "PrintScreen" => 0x2C,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "Space" => 0x20,
        "Backquote" => 0xC0,
        "ControlRight" if solo => 0xA3,
        "ShiftRight" if solo => 0xA1,
        "AltRight" if solo => 0xA5,
        _ => return None,
    })
}

// ---------------------------------------------------------------- estado visual

#[derive(Clone, PartialEq)]
struct Status {
    kind: &'static str, // idle | wait | ok | err | ctl
    title: String,
    detail: String,
}

fn status(kind: &'static str, title: &str, detail: &str) -> Status {
    Status { kind, title: title.into(), detail: detail.into() }
}

fn tray_icon_image() -> (Vec<u8>, u32, u32) {
    // anel com um ponto no centro, na cor de destaque
    let n = 32u32;
    let mut px = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 + 0.5 - 16.0, y as f32 + 0.5 - 16.0);
            let d = (dx * dx + dy * dy).sqrt();
            if (11.0..=15.0).contains(&d) || d <= 4.5 {
                let i = ((y * n + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[0x5b, 0x9c, 0xf5, 0xff]);
            }
        }
    }
    (px, n, n)
}

pub fn run() {
    crate::updater::cleanup();
    crate::engine::show_cursor();
    let (tx, rx) = unbounded_channel();
    let _ = TX.set(tx);
    *RX.lock().unwrap() = Some(rx);

    let hidden = std::env::args().any(|a| a == "--autostart") && config_path().exists();
    let (rgba, w, h) = tray_icon_image();
    let win = WindowBuilder::new()
        .with_title("Horus-control")
        .with_inner_size(LogicalSize::new(540.0, 780.0))
        .with_resizable(false)
        .with_visible(!hidden)
        .with_window_icon(dioxus::desktop::tao::window::Icon::from_rgba(rgba, w, h).ok());
    dioxus::LaunchBuilder::desktop()
        .with_cfg(
            Config::new()
                .with_window(win)
                .with_menu(None)
                .with_disable_context_menu(true)
                .with_close_behaviour(WindowCloseBehaviour::WindowHides), // X = continua na bandeja
        )
        .launch(app);
}

// ---------------------------------------------------------------- componentes

fn app() -> Element {
    let saved = use_hook(Cfg::load);
    let start_cfg = saved.clone().unwrap_or(Cfg { mode: 0, ip: String::new(), port: "7777".into(), pass: String::new(), side: 1, auto: false, two: true, hk: DEFAULT_HK });

    let mut mode = use_signal(|| start_cfg.mode);
    let mut ip = use_signal(|| start_cfg.ip.clone());
    let mut port = use_signal(|| start_cfg.port.clone());
    let mut pass = use_signal(|| start_cfg.pass.clone());
    let mut side = use_signal(|| start_cfg.side);
    let mut auto = use_signal(|| start_cfg.auto);
    let mut two = use_signal(|| start_cfg.two);
    let mut hk = use_signal(|| start_cfg.hk);

    let mut tab = use_signal(|| 0usize);
    let mut running = use_signal(|| false);
    let mut st = use_signal(|| status("idle", "Parado", "Escolha o modo e clique em Iniciar."));
    let mut log = use_signal(Vec::<String>::new);
    let mut capture = use_signal(|| None::<usize>);
    let mut hint = use_signal(String::new);
    let mut show_pass = use_signal(|| false);
    let elevated = use_hook(is_elevated);
    let mut upd = use_signal(|| Upd::Idle);

    let window = use_window();

    // grava a configuracao sempre que algo muda
    use_effect(move || {
        Cfg { mode: mode(), ip: ip(), port: port(), pass: pass(), side: side(), auto: auto(), two: two(), hk: hk() }.save();
    });

    // bandeja: abrir, iniciar/parar, sair
    let tray_menu = use_hook(|| {
        let menu = Menu::new();
        let open = MenuItem::with_id("open", "Abrir", true, None);
        let quit = MenuItem::with_id("quit", "Sair (encerrar)", true, None);
        let _ = menu.append_items(&[&open, &quit]);
        let (rgba, w, h) = tray_icon_image();
        init_tray_icon(menu, Icon::from_rgba(rgba, w, h).ok())
    });
    let _ = &tray_menu;
    {
        let window = window.clone();
        use_tray_icon_event_handler(move |e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                window.set_visible(true);
                window.set_focus();
            }
        });
    }
    {
        let window = window.clone();
        use_tray_menu_event_handler(move |e| match e.id.0.as_str() {
            "open" => {
                window.set_visible(true);
                window.set_focus();
            }
            _ => quit_app(),
        });
    }

    let mut begin = move || {
        if mode() == 2 && ip().trim().is_empty() {
            st.set(status("err", "Falta o IP", "Neste modo e preciso o IP do outro PC (rode ipconfig nele e use o IPv4)."));
            return;
        }
        let h = hk();
        for i in 0..5 {
            for j in (i + 1)..5 {
                if h[i] == h[j] {
                    st.set(status("err", "Atalhos repetidos", &format!("{} esta em duas acoes. Mude um deles na aba Atalhos.", hk_name(h[i]))));
                    return;
                }
            }
        }
        Cfg { mode: mode(), ip: ip(), port: port(), pass: pass(), side: side(), auto: auto(), two: two(), hk: h }.save();
        match start_engine(mode(), &ip(), &port(), &pass(), side()) {
            Ok(()) => {
                running.set(true);
                let (t, d) = match mode() {
                    3 => ("Escolha o mouse 2", "Aperte o botao do meio no mouse que sera o mouse 2."),
                    1 => ("Aguardando", "O outro PC ainda nao conectou."),
                    0 | 4 if ip().trim().is_empty() => ("Aguardando", "O outro PC ainda nao conectou."),
                    _ => ("Conectando", "Procurando o outro PC..."),
                };
                st.set(status("wait", t, d));
                log.write().push("[ui] iniciado".into());
                if pass().is_empty() && mode() != 3 {
                    log.write().push("[ui] sem senha: so PCs da rede local conseguem conectar.".into());
                }
            }
            Err(e) => st.set(status("err", "Nao iniciou", &e)),
        }
    };

    // tudo o que o motor imprime chega aqui
    use_hook(|| {
        if saved.is_some() && std::env::args().any(|a| a == "--autostart") {
            begin();
        }
    });
    use_future(move || async move {
        let Some(mut rx) = RX.lock().unwrap().take() else { return };
        while let Some(ev) = rx.recv().await {
            match ev {
                Ev::Died => {
                    crate::engine::show_cursor(); // se o motor caiu com o cursor escondido
                    stop_engine();
                    running.set(false);
                    st.set(status("err", "O motor parou", "O programa de fundo fechou sozinho. Veja o registro abaixo."));
                }
                Ev::Line(line) => {
                    {
                        let mut l = log.write();
                        l.push(line.clone());
                        let n = l.len();
                        if n > 300 {
                            l.drain(0..n - 300);
                        }
                    }
                    let cur = st.peek().kind;
                    if let Some(motivo) = line.strip_prefix("[erro] ") {
                        st.set(status("err", "Falha", motivo));
                    } else if line.contains("pareado") {
                        st.set(status("ok", "Conectado", "Pareado com o outro PC."));
                    } else if let Some(r) = line.strip_prefix("[aviso] Conectado, mas") {
                        st.set(status("wait", "Conectado com ressalva", &format!("Conectado, mas{r}")));
                    } else if line.contains("controlando o OUTRO PC") {
                        let volta = line.split("Volte com: ").nth(1).unwrap_or("Ctrl+Alt+End");
                        st.set(status("ctl", "Controlando o outro PC", &format!("Para voltar: {volta}")));
                    } else if line.contains("controle de volta") || line.contains("controle devolvido") {
                        st.set(status("ok", "Conectado", "O controle esta neste PC."));
                    } else if line.contains("desconectado") {
                        if cur != "err" {
                            st.set(status("wait", "Conexao perdida", "Tentando de novo..."));
                        }
                    } else if line.contains("aguardando conexao") {
                        st.set(status("wait", "Aguardando", "O outro PC ainda nao conectou."));
                    } else if line.contains("Mouse 2 definido") {
                        st.set(status("ok", "Mouse 2 ativo", "O cursor vermelho na tela e o segundo mouse."));
                    }
                }
            }
        }
    });

    // rola o registro para o fim
    use_effect(move || {
        let _ = log.read().len();
        dioxus::document::eval("var e=document.getElementById('log'); if(e){e.scrollTop=e.scrollHeight}");
    });

    let kind = st().kind;
    let mode_i = mode();
    let net = mode_i != 3;
    let ip_needed = mode_i == 2;

    rsx! {
        style { "{CSS}" }
        main {
            header {
                h1 { "Horus-control" }
                nav {
                    button { class: "tab quit", title: "Encerra o programa e o motor", onclick: move |_| quit_app(), "Sair" }
                    button { class: if tab() == 0 { "tab on" } else { "tab" }, onclick: move |_| tab.set(0), "Conexao" }
                    button { class: if tab() == 1 { "tab on" } else { "tab" }, onclick: move |_| tab.set(1), "Atalhos" }
                }
            }

            section { class: "status {kind}",
                div { class: "icon", {status_icon(kind)} }
                div { class: "text",
                    strong { "{st().title}" }
                    span { "{st().detail}" }
                }
                button {
                    class: if running() { "go stop" } else { "go" },
                    onclick: move |_| {
                        if running() {
                            stop_engine();
                            running.set(false);
                            st.set(status("idle", "Parado", "Escolha o modo e clique em Iniciar."));
                            log.write().push("[ui] parado".into());
                        } else {
                            begin();
                        }
                    },
                    if running() { "Parar" } else { "Iniciar" }
                }
            }

            if tab() == 0 {
                section { class: "panel",
                    label { class: "field",
                        span { "Modo" }
                        select {
                            disabled: running(),
                            onchange: move |e| mode.set(e.value().parse().unwrap_or(0)),
                            for (i, (name, _)) in MODES.iter().enumerate() {
                                option { value: "{i}", selected: mode_i == i, "{name}" }
                            }
                        }
                    }
                    p { class: "help", "{MODES[mode_i].1}" }

                    if net {
                        div { class: "row",
                            label { class: "field grow",
                                span { if ip_needed { "IP do outro PC" } else { "IP do outro PC (opcional)" } }
                                input {
                                    disabled: running() || mode_i == 1,
                                    placeholder: if mode_i == 1 { "nao usado neste modo" } else { "ex.: 192.168.0.12" },
                                    value: "{ip}",
                                    oninput: move |e| ip.set(e.value()),
                                }
                            }
                            label { class: "field narrow",
                                span { "Porta" }
                                input { disabled: running(), value: "{port}", inputmode: "numeric", oninput: move |e| port.set(e.value().chars().filter(|c| c.is_ascii_digit()).take(5).collect()) }
                            }
                        }
                        label { class: "field",
                            span { "Senha (opcional, igual nos dois PCs)" }
                            div { class: "pw",
                                input {
                                    disabled: running(),
                                    r#type: if show_pass() { "text" } else { "password" },
                                    value: "{pass}",
                                    oninput: move |e| pass.set(e.value()),
                                }
                                button { class: "ghost", onclick: move |_| show_pass.set(!show_pass()), if show_pass() { "Ocultar" } else { "Mostrar" } }
                            }
                        }
                    }

                    if mode_i == 0 {
                        div { class: "field",
                            span { "Onde fica o outro PC" }
                            div { class: "layout",
                                for (s, name, area) in [(2u8, "Em cima", "t"), (0, "Esquerda", "l"), (1, "Direita", "r"), (3, "Embaixo", "b")] {
                                    button {
                                        key: "{s}",
                                        class: if side() == s { "cell on" } else { "cell" },
                                        style: "grid-area: {area}",
                                        disabled: running(),
                                        onclick: move |_| side.set(s),
                                        "{name}"
                                    }
                                }
                                div { class: "me", style: "grid-area: c", "Este PC" }
                            }
                        }
                        label { class: "check",
                            input {
                                r#type: "checkbox",
                                disabled: running(),
                                checked: two(),
                                onchange: move |e| two.set(e.checked()),
                            }
                            span { "Dois cursores: o mouse que vem do outro PC aparece aqui como um cursor vermelho, e o mouse deste PC continua livre" }
                        }
                    }

                    label { class: "check",
                        input {
                            r#type: "checkbox",
                            checked: auto(),
                            onchange: move |e| {
                                let on = e.checked();
                                match set_autostart(on) {
                                    Ok(()) => {
                                        auto.set(on);
                                        if on {
                                            if let Some(p) = installed_exe() {
                                                log.write().push(format!("[ui] inicia com o Windows a partir de {}", p.display()));
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        auto.set(!on);
                                        st.set(status("err", "Iniciar com o Windows falhou", &e));
                                    }
                                }
                            },
                        }
                        span { "Iniciar junto com o Windows" }
                    }
                }
            } else {
                section { class: "panel",
                    p { class: "help top", "Clique no botao da acao e aperte a tecla. Esc cancela. Vale ao Parar e Iniciar de novo." }
                    for (i, (name, note)) in HK_ROWS.iter().enumerate() {
                        div { class: "hk", key: "{i}",
                            div { class: "hkname",
                                strong { "{name}" }
                                if !note.is_empty() { span { "{note}" } }
                            }
                            button {
                                class: if capture() == Some(i) { "keybtn listening" } else { "keybtn" },
                                onclick: move |_| {
                                    hint.set(String::new());
                                    capture.set(Some(i));
                                },
                                onblur: move |_| if capture() == Some(i) { capture.set(None) },
                                onkeydown: move |e| {
                                    if capture() != Some(i) {
                                        return;
                                    }
                                    e.prevent_default();
                                    let code = e.code().to_string();
                                    if code == "Escape" {
                                        capture.set(None);
                                        return;
                                    }
                                    let m = e.modifiers();
                                    let mods = (m.shift() as u32) | ((m.ctrl() as u32) << 1) | ((m.alt() as u32) << 2);
                                    let Some(vk) = code_to_vk(&code, i == 4) else { return };
                                    let solo = vk >= 0xA0 && vk <= 0xA5;
                                    if i != 4 && mods == 0 {
                                        hint.set("Use Ctrl ou Alt junto, senao a tecla deixa de funcionar na digitacao.".into());
                                        return;
                                    }
                                    let mods = if i == 4 || solo { 0 } else { mods };
                                    hk.write()[i] = Hk { mods, vk };
                                    hint.set(String::new());
                                    capture.set(None);
                                },
                                if capture() == Some(i) { "Aperte a tecla..." } else { "{hk_name(hk()[i])}" }
                            }
                        }
                    }
                    if !hint().is_empty() { p { class: "warn", "{hint}" } }
                    div { class: "actions",
                        button { class: "ghost", onclick: move |_| { hk.set(DEFAULT_HK); hint.set(String::new()); }, "Restaurar padrao" }
                    }
                    p { class: "help", "Ctrl+Alt+End sempre devolve o controle ao PC de origem, mesmo com outro atalho configurado." }
                }
            }

            if !elevated {
                p { class: "warn", "Sem administrador: janelas de administrador (como o Gerenciador de Tarefas) nao serao controladas. Feche e abra de novo aceitando o aviso do Windows." }
            }

            section { class: "update",
                span { class: "ver", "Versao {crate::updater::VERSION}" }
                span { class: "updmsg",
                    match upd() {
                        Upd::Idle => String::new(),
                        Upd::Busy(t) => t.to_string(),
                        Upd::Latest => "Esta e a versao mais recente.".to_string(),
                        Upd::Available(r) => format!("Nova versao {} disponivel.", r.tag),
                        Upd::Error(e) => format!("Falhou: {e}"),
                    }
                }
                button {
                    class: if matches!(upd(), Upd::Available(_)) { "go small" } else { "ghost small" },
                    disabled: matches!(upd(), Upd::Busy(_)),
                    onclick: move |_| {
                        let cur = upd();
                        spawn(async move {
                            if let Upd::Available(rel) = cur {
                                upd.set(Upd::Busy("Baixando e conferindo o arquivo..."));
                                let (tx, rx) = tokio::sync::oneshot::channel();
                                std::thread::spawn(move || { let _ = tx.send(crate::updater::install(&rel)); });
                                match rx.await {
                                    Ok(Ok(exe)) => {
                                        // a versao nova abre ja como administrador (herda deste processo)
                                        stop_engine();
                                        let _ = Command::new(exe).spawn();
                                        std::process::exit(0);
                                    }
                                    Ok(Err(e)) => upd.set(Upd::Error(e)),
                                    Err(_) => upd.set(Upd::Error("interrompido".into())),
                                }
                            } else {
                                upd.set(Upd::Busy("Procurando..."));
                                let (tx, rx) = tokio::sync::oneshot::channel();
                                std::thread::spawn(move || { let _ = tx.send(crate::updater::check()); });
                                match rx.await {
                                    Ok(Ok(Some(r))) => upd.set(Upd::Available(r)),
                                    Ok(Ok(None)) => upd.set(Upd::Latest),
                                    Ok(Err(e)) => upd.set(Upd::Error(e)),
                                    Err(_) => upd.set(Upd::Error("interrompido".into())),
                                }
                            }
                        });
                    },
                    if matches!(upd(), Upd::Available(_)) { "Atualizar agora" } else { "Procurar atualizacao" }
                }
            }

            section { class: "logbox",
                div { class: "loghead",
                    span { "Registro" }
                    button { class: "ghost small", onclick: move |_| log.write().clear(), "Limpar" }
                }
                pre { id: "log",
                    for (i, l) in log().iter().enumerate() {
                        div { key: "{i}", class: if l.starts_with("[erro]") { "l err" } else if l.starts_with("[aviso]") { "l warn" } else { "l" }, "{l}" }
                    }
                }
            }
        }
    }
}

fn status_icon(kind: &str) -> Element {
    match kind {
        "ok" => rsx! { svg { view_box: "0 0 24 24", path { d: "M5 12.5l4.5 4.5L19 7.5", fill: "none", stroke: "currentColor", stroke_width: "2.4", stroke_linecap: "round", stroke_linejoin: "round" } } },
        "err" => rsx! { svg { view_box: "0 0 24 24", path { d: "M6 6l12 12M18 6L6 18", fill: "none", stroke: "currentColor", stroke_width: "2.4", stroke_linecap: "round" } } },
        "ctl" => rsx! { svg { view_box: "0 0 24 24", path { d: "M5 12h13M13 6l6 6-6 6", fill: "none", stroke: "currentColor", stroke_width: "2.2", stroke_linecap: "round", stroke_linejoin: "round" } } },
        "wait" => rsx! { svg { view_box: "0 0 24 24", circle { cx: "6", cy: "12", r: "2", fill: "currentColor" } circle { cx: "12", cy: "12", r: "2", fill: "currentColor" } circle { cx: "18", cy: "12", r: "2", fill: "currentColor" } } },
        _ => rsx! { svg { view_box: "0 0 24 24", path { d: "M8 6v12M16 6v12", fill: "none", stroke: "currentColor", stroke_width: "2.6", stroke_linecap: "round" } } },
    }
}
