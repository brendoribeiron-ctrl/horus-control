// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Interface do Horus-control (Tauri: a tela fica em ui/, em HTML/CSS/JS). Ela nao mexe em
// mouse nem teclado: abre este mesmo executavel como motor (engine.rs), escondido, e mostra o que ele diz.

use std::io::{BufRead, BufReader};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
#[cfg(windows)]
use windows::Win32::System::Registry::*;
#[cfg(windows)]
use windows::core::w;

use crate::engine::{hk_name, Hk, DEFAULT_HK};

// ---------------------------------------------------------------- motor (processo filho)

static CHILD: Mutex<Option<Child>> = Mutex::new(None);
static APP: OnceLock<AppHandle> = OnceLock::new();
static RELEASE: Mutex<Option<crate::updater::Release>> = Mutex::new(None);
/// Linux sem a biblioteca da bandeja: o X da janela fecha o programa.
static TRAYLESS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Poe o motor num Job Object do Windows: se a interface fechar de qualquer jeito (botao X,
/// Gerenciador de Tarefas, queda), o Windows encerra o motor junto e nada fica em segundo plano.
#[cfg(windows)]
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

/// Encerra de vez: motor e interface.
fn quit_app() {
    stop_engine();
    #[cfg(windows)]
    crate::cursor::reset(); // o cursor daqui volta a ser o do Windows
    std::process::exit(0);
}

fn stop_engine() {
    if let Some(mut c) = CHILD.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
    crate::engine::show_cursor();
}

fn start_engine(mode: usize, ip: &str, port: &str, pass: &str, side: u8, net: &str) -> Result<(), String> {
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
    let mut cmd = Command::new(exe);
    cmd.args(&args).env("HORUS_PASSWORD", pass).env("HORUS_NET", net).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000).env("HORUS_UI", "1"); // CREATE_NO_WINDOW
    #[cfg(target_os = "linux")]
    {
        if mode != 0 {
            return Err("No Linux so o modo Vai e volta funciona por enquanto (este PC recebe o mouse e o teclado do Windows).".into());
        }
        // o motor precisa dos monitores daqui (no Wayland so a interface consegue ve-los)
        cmd.env("HORUS_MONITORS", monitors().iter().map(|m| format!("{},{},{},{}", m[0], m[1], m[2], m[3])).collect::<Vec<_>>().join(";"));
        // se a interface fechar de qualquer jeito, o motor fecha junto
        use std::os::unix::process::CommandExt as _;
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("Falha ao iniciar o motor: {e}"))?;
    let readers = [
        child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
        child.stderr.take().map(|e| Box::new(e) as Box<dyn std::io::Read + Send>),
    ];
    #[cfg(windows)]
    kill_with_us(&child);
    *CHILD.lock().unwrap() = Some(child);
    for (i, r) in readers.into_iter().flatten().enumerate() {
        std::thread::spawn(move || {
            for line in BufReader::new(r).lines().map_while(|l| l.ok()) {
                if let Some(app) = APP.get() {
                    let _ = app.emit("engine-line", line);
                }
            }
            // fim da saida sem ninguem ter chamado stop_engine: o motor caiu
            if i == 0 && CHILD.lock().unwrap().is_some() {
                CHILD.lock().unwrap().take();
                crate::engine::show_cursor();
                if let Some(app) = APP.get() {
                    let _ = app.emit("engine-died", ());
                }
            }
        });
    }
    Ok(())
}

// ---------------------------------------------------------------- configuracao

pub fn config_path() -> std::path::PathBuf {
    #[cfg(windows)]
    let base = std::path::PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into()));
    #[cfg(not(windows))]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(&std::env::var_os("HOME").unwrap_or_else(|| ".".into())).join(".config"));
    base.join("horus-control").join("config.ini")
}

const HK_KEYS: [&str; 6] = ["hk_ret", "hk_switch", "hk_quit", "hk_send", "hk_hold", "hk_lock"];

#[derive(Clone, PartialEq)]
struct Cfg {
    mode: usize,
    ip: String,
    port: String,
    pass: String,
    side: u8,
    auto: bool,
    two: bool, // vai e volta: o mouse que chega do outro PC vira um 2o cursor
    direct: bool, // clique simultaneo do 2o cursor nas janelas em que funciona
    remote: String,              // monitores do outro PC: x,y,w,h;...
    layout: Option<(i32, i32)>,  // origem da tela do outro PC nas coordenadas daqui
    net: String,                 // faixa de rede (vazio = todas)
    rev: u32,                    // sobe a cada arrumacao feita pelo usuario
    hk: [Hk; 6],
    pass_lost: bool,  // havia senha gravada, mas ela nao abre nesta conta do Windows
    reconnect: bool,  // ao abrir, volta sozinho ao ultimo PC
    last: String,     // nome do ultimo PC pareado ("?" = versao antiga, que nao diz o nome)
    macs: String,     // placas de rede do ultimo PC (para liga-lo pela rede)
    lock_full: bool,  // trava a borda com algo em tela cheia
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg {
            mode: 0, ip: String::new(), port: "7777".into(), pass: String::new(), side: 1, auto: false, two: true, direct: true,
            remote: String::new(), layout: None, rev: 0, net: String::new(), hk: DEFAULT_HK,
            pass_lost: false, reconnect: true, last: String::new(), macs: String::new(), lock_full: false,
        }
    }
}

impl Cfg {
    fn load() -> Option<Cfg> {
        Cfg::read(true)
    }

    /// `pass` = false: sem abrir a senha (para quem le o arquivo a toda hora).
    fn read(pass: bool) -> Option<Cfg> {
        let txt = std::fs::read_to_string(config_path()).ok()?;
        let mut c = Cfg::default();
        let mut has_lock = false;
        for line in txt.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k {
                "mode" => c.mode = v.parse::<usize>().unwrap_or(0).min(4),
                "ip" => c.ip = v.into(),
                "port" => c.port = v.into(),
                "pass" | "pass_enc" => {
                    if pass {
                        match crate::secret::read(k, v) {
                            Some(Ok(p)) => c.pass = p,
                            _ => c.pass_lost = true,
                        }
                    }
                }
                "reconnect" => c.reconnect = v != "0",
                "last_peer" => c.last = v.into(),
                "last_macs" => c.macs = crate::wake::clean(v),
                "lock_full" => c.lock_full = v == "1",
                "side" => c.side = v.parse::<u8>().unwrap_or(1).min(3),
                "auto" => c.auto = v == "1",
                "two_cursors" => c.two = v != "0",
                "direct_click" => c.direct = v != "0",
                "net" => c.net = v.into(),
                "remote_mons" => c.remote = v.into(),
                "layout_rev" => c.rev = v.parse().unwrap_or(0),
                "layout" => {
                    let n: Vec<i32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    if n.len() == 2 {
                        c.layout = Some((n[0], n[1]));
                    }
                }
                other => {
                    if let (Some(i), Some((m, vk))) = (HK_KEYS.iter().position(|x| *x == other), v.split_once(':')) {
                        if let (Ok(m), Ok(vk)) = (m.parse::<u32>(), vk.parse::<u32>()) {
                            if vk != 0 {
                                c.hk[i] = Hk { mods: m & 7, vk };
                                has_lock |= i == 5;
                            }
                        }
                    }
                }
            }
        }
        // configuracao de antes deste atalho: o padrao dele pode ja estar em uso em outra acao
        if !has_lock {
            if let Some(h) = [0x24, 0x21, 0x22, 0x58, 0x4C, 0x4B].map(|vk| Hk { mods: 6, vk }).into_iter().find(|h| !c.hk[..5].contains(h)) {
                c.hk[5] = h;
            }
        }
        Some(c)
    }

    /// Ate a 0.9.1 a senha ficava em texto no arquivo: grava de novo, protegida.
    #[cfg(windows)]
    fn migrate_pass(&self) {
        let plain = std::fs::read_to_string(config_path()).is_ok_and(|t| t.lines().any(|l| l.strip_prefix("pass=").is_some_and(|v| !v.is_empty())));
        if plain && crate::secret::protect(&self.pass).is_some() {
            self.save();
        }
    }

    fn save(&self) {
        let p = config_path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let mut t = format!(
            "mode={}\nip={}\nport={}\n{}\nside={}\nauto={}\ntwo_cursors={}\ndirect_click={}\n",
            self.mode, self.ip, self.port, crate::secret::line(&self.pass, self.pass_lost), self.side, self.auto as u8, self.two as u8, self.direct as u8
        );
        t += &format!("net={}\n", self.net);
        t += &format!("reconnect={}\nlast_peer={}\nlast_macs={}\nlock_full={}\n", self.reconnect as u8, self.last, self.macs, self.lock_full as u8);
        t += &format!("remote_mons={}\n", self.remote);
        if let Some((x, y)) = self.layout {
            t += &format!("layout={x},{y}\n");
        }
        t += &format!("layout_rev={}\n", self.rev);
        // hk_hold e a ultima linha: o motor so le o arquivo quando ela ja esta la
        for i in [0, 1, 2, 3, 5, 4] {
            t += &format!("{}={}:{}\n", HK_KEYS[i], self.hk[i].mods, self.hk[i].vk);
        }
        #[cfg(unix)]
        {
            // a senha esta no arquivo: so o dono pode ler
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let _ = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&p);
            let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        }
        let _ = std::fs::write(p, t);
        crate::range::set(&self.net);
    }
}

#[cfg(windows)]
/// Onde o programa fica instalado para iniciar com o Windows (pasta do usuario, como os apps comuns).
pub fn installed_exe() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::Path::new(&base).join("Programs").join("Horus-control").join("horus-control.exe"))
}

#[cfg(windows)]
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

#[cfg(windows)]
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

#[cfg(windows)]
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

#[cfg(windows)]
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

#[cfg(windows)]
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
#[cfg(target_os = "linux")]
mod lin {
    use std::path::{Path, PathBuf};

    fn home() -> PathBuf {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into()))
    }

    /// Copia instalada para iniciar junto com o Linux (pasta do usuario).
    pub fn installed_exe() -> Option<PathBuf> {
        Some(home().join(".local").join("bin").join("horus-control"))
    }

    fn autostart_file() -> PathBuf {
        let cfg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config"));
        cfg.join("autostart").join("horus-control.desktop")
    }

    /// Iniciar com o Linux: copia o programa para ~/.local/bin e cria o atalho em ~/.config/autostart
    /// (tambem poe o Horus no menu de aplicativos).
    pub fn set_autostart(on: bool) -> Result<(), String> {
        let file = autostart_file();
        if !on {
            let _ = std::fs::remove_file(&file);
            return Ok(());
        }
        let dest = installed_exe().ok_or("pasta do usuario desconhecida")?;
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        if me != dest {
            if let Some(d) = dest.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("nao consegui criar {}: {e}", d.display()))?;
            }
            let tmp = dest.with_extension("new");
            std::fs::copy(&me, &tmp).map_err(|e| format!("nao consegui copiar o programa para {}: {e}", dest.display()))?;
            std::fs::rename(&tmp, &dest).map_err(|e| format!("nao consegui instalar em {}: {e}", dest.display()))?;
        }
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Horus-control\nComment=Teclado, mouse e area de transferencia entre PCs\nExec=\"{}\" --autostart\nIcon=horus-control\nTerminal=false\nCategories=Utility;Network;\nX-GNOME-Autostart-enabled=true\n",
            dest.display()
        );
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&file, &entry).map_err(|e| format!("nao consegui gravar {}: {e}", file.display()))?;
        // atalho no menu de aplicativos, com o icone
        let apps = home().join(".local/share/applications");
        let icons = home().join(".local/share/icons/hicolor/64x64/apps");
        if std::fs::create_dir_all(&apps).is_ok() {
            let _ = std::fs::write(apps.join("horus-control.desktop"), entry.replace(" --autostart", ""));
        }
        if std::fs::create_dir_all(&icons).is_ok() {
            let _ = std::fs::write(icons.join("horus-control.png"), include_bytes!("../ui/horus.png"));
        }
        Ok(())
    }

    /// Regra que libera o /dev/uinput para quem esta usando o PC (igual a da Steam para controles).
    const RULE: &str = "KERNEL==\"uinput\", SUBSYSTEM==\"misc\", TAG+=\"uaccess\", OPTIONS+=\"static_node=uinput\"";

    /// Pede a senha do Linux (janela do sistema) e libera o mouse e o teclado virtuais.
    pub fn grant_input() -> Result<(), String> {
        let script = format!(
            "set -e; printf '%s\\n' '{RULE}' > /etc/udev/rules.d/60-horus-control.rules; echo uinput > /etc/modules-load.d/horus-control.conf; modprobe uinput || true; udevadm control --reload-rules; udevadm trigger --name-match=uinput --action=change || udevadm trigger; sleep 1"
        );
        let st = std::process::Command::new("pkexec")
            .args(["sh", "-c", &script])
            .status()
            .map_err(|e| format!("nao achei o pkexec para pedir a senha ({e}). No terminal: sudo sh -c \"{}\"", script.replace('"', "\\\"")))?;
        if !st.success() {
            return Err("A permissao nao foi dada (senha cancelada ou recusada).".into());
        }
        if crate::engine::input_ok() {
            Ok(())
        } else {
            Err("Regra instalada, mas o Linux so aplica no proximo login: saia da sessao e entre de novo (ou reinicie).".into())
        }
    }

    /// A bandeja do Linux precisa da biblioteca AppIndicator; sem ela a janela fecha de verdade no X.
    pub fn tray_ok() -> bool {
        ["libayatana-appindicator3.so.1", "libappindicator3.so.1"].iter().any(|f| {
            ["/usr/lib/x86_64-linux-gnu", "/usr/lib64", "/usr/lib", "/lib/x86_64-linux-gnu"].iter().any(|d| Path::new(d).join(f).exists())
        })
    }
}
#[cfg(target_os = "linux")]
pub use lin::*;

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


// ---------------------------------------------------------------- ponte com a tela (ui/app.js)

#[derive(Serialize, Deserialize, Clone, Copy)]
struct HkDto {
    mods: u32,
    vk: u32,
}

#[derive(Serialize, Deserialize, Clone)]
struct CfgDto {
    mode: usize,
    ip: String,
    port: String,
    pass: String,
    side: u8,
    auto: bool,
    two: bool,
    #[serde(default = "yes")]
    direct: bool,
    remote: Vec<[i32; 4]>,
    layout: Option<[i32; 2]>,
    #[serde(default)]
    net: String,
    #[serde(default)]
    rev: u32,
    hk: Vec<HkDto>,
    #[serde(default)]
    pass_lost: bool,
    #[serde(default = "yes")]
    reconnect: bool,
    #[serde(default)]
    last: String,
    #[serde(default)]
    macs: String,
    #[serde(default)]
    lock_full: bool,
}

fn yes() -> bool {
    true
}

impl CfgDto {
    fn from_cfg(c: &Cfg) -> Self {
        CfgDto {
            mode: c.mode, ip: c.ip.clone(), port: c.port.clone(), pass: c.pass.clone(), side: c.side,
            auto: c.auto, two: c.two, direct: c.direct,
            remote: c.remote.split(';').filter_map(|m| { let n: Vec<i32> = m.split(',').filter_map(|x| x.trim().parse().ok()).collect(); (n.len() == 4).then(|| [n[0], n[1], n[2], n[3]]) }).collect(),
            layout: c.layout.map(|(x, y)| [x, y]),
            net: c.net.clone(),
            rev: c.rev,
            hk: c.hk.iter().map(|h| HkDto { mods: h.mods, vk: h.vk }).collect(),
            pass_lost: c.pass_lost, reconnect: c.reconnect, last: c.last.clone(), macs: c.macs.clone(), lock_full: c.lock_full,
        }
    }
    fn to_cfg(&self) -> Cfg {
        let mut hk = DEFAULT_HK;
        for (i, h) in self.hk.iter().take(6).enumerate() {
            if h.vk != 0 {
                hk[i] = Hk { mods: h.mods & 7, vk: h.vk };
            }
        }
        Cfg {
            mode: self.mode.min(4), ip: self.ip.clone(), port: self.port.clone(), pass: self.pass.clone(),
            side: self.side.min(3), auto: self.auto, two: self.two, direct: self.direct,
            remote: self.remote.iter().take(16).filter(|m| m[2] > 0 && m[3] > 0).map(|m| format!("{},{},{},{}", m[0], m[1], m[2], m[3])).collect::<Vec<_>>().join(";"),
            layout: self.layout.map(|l| (l[0], l[1])),
            net: crate::range::Range::parse(&self.net).ok().flatten().map(|r| r.to_string()).unwrap_or_default(),
            rev: self.rev,
            hk,
            pass_lost: self.pass_lost, reconnect: self.reconnect, last: crate::discovery::clean(&self.last, 40), macs: crate::wake::clean(&self.macs), lock_full: self.lock_full,
        }
    }
}

#[derive(Serialize)]
struct Init {
    cfg: CfgDto,
    defaults: Vec<HkDto>,
    version: &'static str,
    os: &'static str,
    name: String,
    elevated: bool,
    autostarted: bool,
    running: bool,
}

#[tauri::command]
fn init() -> Init {
    let defaults = Cfg::default();
    let saved = Cfg::load();
    Init {
        cfg: CfgDto::from_cfg(saved.as_ref().unwrap_or(&defaults)),
        defaults: DEFAULT_HK.iter().map(|h| HkDto { mods: h.mods, vk: h.vk }).collect(),
        version: crate::updater::VERSION,
        name: crate::discovery::computer_name(),
        os: if cfg!(windows) { "windows" } else { "linux" },
        #[cfg(windows)]
        elevated: is_elevated(),
        #[cfg(target_os = "linux")]
        elevated: crate::engine::input_ok(),
        autostarted: saved.is_some() && std::env::args().any(|a| a == "--autostart"),
        running: CHILD.lock().unwrap().is_some(),
    }
}

/// Monitores deste PC (x, y, largura, altura), como o Windows os arruma.
/// IP deste PC na rede local (o que o outro PC usa para conectar). Abrir um socket UDP para um
/// endereco de teste so consulta a tabela de rotas do Windows: nenhum pacote sai do PC.
#[derive(Serialize)]
struct LocalIp {
    main: Option<String>,
    all: Vec<String>,
}

/// Confere a faixa digitada e devolve no formato padrao (192.168.80.x).
#[tauri::command]
fn net_range(text: String) -> Result<String, String> {
    Ok(crate::range::Range::parse(&text)?.map(|r| r.to_string()).unwrap_or_default())
}

#[tauri::command]
fn local_ip() -> LocalIp {
    let main = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| { s.connect("192.0.2.1:9")?; s.local_addr() })
        .ok()
        .map(|a| a.ip())
        .filter(|ip| ip.is_ipv4() && !ip.is_loopback() && !ip.is_unspecified())
        .map(|ip| ip.to_string());
    let mut all: Vec<String> = crate::discovery::local_ipv4s().iter().map(|ip| ip.to_string()).collect();
    all.sort();
    all.dedup();
    let ok = |ip: &String| ip.parse().is_ok_and(crate::range::allows);
    LocalIp { main: main.filter(ok).or_else(|| all.iter().find(|ip| ok(ip)).cloned()), all }
}

/// Um IP deste PC na janela "Selecionar IP".
#[derive(Serialize)]
struct IfaceDto {
    ip: String,
    name: String,
    range: String,
    private: bool, // false = sem senha o outro PC e recusado (VPN)
}

#[tauri::command]
fn interfaces() -> Vec<IfaceDto> {
    let mut v: Vec<IfaceDto> = crate::discovery::interfaces()
        .into_iter()
        .map(|i| IfaceDto { ip: i.ip.to_string(), range: crate::range::of(i.ip, i.prefix), private: i.ip.is_private(), name: i.name })
        .collect();
    v.sort_by_key(|i| !i.private); // rede local primeiro, VPN depois
    v
}

/// O IP do outro PC esta dentro da faixa? (nome de PC ou texto incompleto contam como dentro)
#[tauri::command]
fn ip_in_range(ip: String, range: String) -> bool {
    match (ip.trim().parse::<std::net::Ipv4Addr>(), crate::range::Range::parse(&range)) {
        (Ok(ip), Ok(Some(r))) => r.contains(ip),
        _ => true,
    }
}

/// O que este PC anuncia na rede: a porta e se esta esperando conexao.
fn beacon_info() -> (String, &'static str) {
    let c = Cfg::read(false).unwrap_or_default();
    let port = if c.port.trim().is_empty() { "7777".to_string() } else { c.port.trim().to_string() };
    let running = CHILD.lock().unwrap().is_some();
    let waiting = c.mode == 1 || ((c.mode == 0 || c.mode == 4) && c.ip.trim().is_empty());
    let state = if !running || c.mode == 3 { "parado" } else if waiting { "esperando" } else { "ativo" };
    (port, state)
}

#[derive(Serialize)]
struct PeersDto {
    list: Vec<crate::discovery::Peer>,
    listening: bool,
    outside: usize, // PCs escondidos por estarem fora da faixa escolhida
}

#[tauri::command]
fn peers() -> PeersDto {
    PeersDto { list: crate::discovery::peers(), listening: crate::discovery::listening(), outside: crate::discovery::outside() }
}

/// Liga o outro PC pela rede (Wake-on-LAN).
#[tauri::command]
async fn wake(macs: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || crate::wake::send(&macs)).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn monitors() -> Vec<[i32; 4]> {
    #[cfg(windows)]
    return crate::engine::own_monitors();
    // Linux: pelo GTK, em pixels logicos (os mesmos do cursor; no Wayland com escala 125%,
    // 200%... os pixels fisicos seriam outros)
    #[cfg(not(windows))]
    {
        let list: Vec<[i32; 4]> = APP
            .get()
            .and_then(|a| a.available_monitors().ok())
            .unwrap_or_default()
            .iter()
            .map(|m| {
                let s = m.scale_factor().max(0.5);
                let (p, z) = (m.position(), m.size());
                [(p.x as f64 / s).round() as i32, (p.y as f64 / s).round() as i32, (z.width as f64 / s).round() as i32, (z.height as f64 / s).round() as i32]
            })
            .filter(|m| m[2] > 0 && m[3] > 0)
            .collect();
        if list.is_empty() { vec![[0, 0, 1920, 1080]] } else { list }
    }
}

/// Linux: libera o mouse e o teclado virtuais (pede a senha uma vez).
#[tauri::command]
async fn grant_input() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    return tauri::async_runtime::spawn_blocking(lin::grant_input).await.map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "linux"))]
    Err("so no Linux".into())
}

// ---------- aba Mouse (so no Windows)

#[cfg(windows)]
#[derive(Serialize)]
struct PicDto {
    w: i32,
    h: i32,
    hot: [i32; 2],
    ms: Vec<u32>,        // tempo de cada quadro
    frames: Vec<String>, // RGBA em base64
}

/// Base64: bem mais leve que uma lista de numeros para passar imagens entre a tela e o Rust.
#[cfg(windows)]
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
#[cfg(windows)]
fn to_b64(d: &[u8]) -> String {
    let mut o = String::with_capacity(d.len().div_ceil(3) * 4);
    for c in d.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            o.push(if i <= c.len() { B64[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    o
}
#[cfg(windows)]
fn from_b64(s: &str) -> Option<Vec<u8>> {
    let mut o = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for b in s.bytes().filter(|b| *b != b'=') {
        let v = match b { b'A'..=b'Z' => b - b'A', b'a'..=b'z' => b - b'a' + 26, b'0'..=b'9' => b - b'0' + 52, b'+' => 62, b'/' => 63, _ => return None };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            o.push((acc >> bits) as u8);
        }
    }
    Some(o)
}

#[cfg(all(test, windows))]
#[test]
fn base64_ida_e_volta() {
    assert_eq!(to_b64(b"Horus"), "SG9ydXM=");
    for n in 0..20u8 {
        let d: Vec<u8> = (0..n).map(|i| i.wrapping_mul(37).wrapping_add(200)).collect();
        assert_eq!(from_b64(&to_b64(&d)).unwrap(), d);
    }
    assert!(from_b64("a*b").is_none());
}

#[cfg(windows)]
#[derive(Serialize)]
struct CursorDto {
    looks: crate::cursor::Looks,
    defaults: crate::cursor::Looks,
    images: [bool; 2],            // ha imagem guardada: outro PC, este PC
    pics: [Option<PicDto>; 2],    // como cada cursor fica
    sheets: [Vec<(&'static str, PicDto)>; 2], // todas as formas do pacote
    schemes: Vec<crate::pack::Item>,
}

#[cfg(windows)]
fn cursor_dto() -> CursorDto {
    use crate::cursor::*;
    let dto = |a: Anim| PicDto {
        w: a[0].0.w,
        h: a[0].0.h,
        hot: [a[0].0.hot.0, a[0].0.hot.1],
        ms: a.iter().map(|f| f.1).collect(),
        frames: a.iter().map(|(p, _)| {
            let rgba: Vec<u8> = p.px.chunks(4).flat_map(|c| {
                let a = c[3] as u32;
                let f = |v: u8| if a == 0 { 0 } else { (v as u32 * 255 / a).min(255) as u8 };
                [f(c[2]), f(c[1]), f(c[0]), c[3]]
            }).collect();
            to_b64(&rgba)
        }).collect(),
    };
    let pic = |own| picture(own).map(dto);
    let sheet = |own| sheet(own).into_iter().map(|(n, p)| (n, dto(p))).collect();
    CursorDto { looks: load(), defaults: Looks::default(), images: [has_image(false), has_image(true)], pics: [pic(false), pic(true)], sheets: [sheet(false), sheet(true)], schemes: crate::pack::list() }
}

#[cfg(windows)]
#[tauri::command]
fn cursor_get() -> CursorDto {
    cursor_dto()
}

#[cfg(windows)]
#[tauri::command]
fn cursor_set(looks: crate::cursor::Looks) -> Result<CursorDto, String> {
    crate::cursor::save(&looks)?;
    crate::cursor::apply();
    Ok(cursor_dto())
}

/// Guarda a imagem ja decodificada pela tela e passa a usa-la.
#[cfg(windows)]
#[tauri::command]
fn cursor_image(own: bool, w: u32, h: u32, ms: Vec<u32>, rgba: String, hot: [u8; 2]) -> Result<CursorDto, String> {
    crate::cursor::save_image(own, w, h, &ms, &from_b64(&rgba).ok_or("imagem invalida")?)?;
    let mut l = crate::cursor::load();
    let k = if own { &mut l.own } else { &mut l.red };
    k.kind = "image".into();
    k.hot = hot;
    cursor_set(l)
}

/// Abre a janela para escolher um pacote de cursores, adiciona e passa a usar. None = cancelou.
#[cfg(windows)]
#[tauri::command]
async fn cursor_pack_add(own: bool) -> Result<Option<CursorDto>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(p) = crate::pack::pick() else { return Ok(None) };
        let id = crate::pack::import(&p)?;
        let mut l = crate::cursor::load();
        let k = if own { &mut l.own } else { &mut l.red };
        k.kind = "scheme".into();
        k.scheme = id;
        cursor_set(l).map(Some)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Remove um pacote adicionado; quem o usava volta ao padrao.
#[cfg(windows)]
#[tauri::command]
fn cursor_pack_remove(id: String) -> Result<CursorDto, String> {
    crate::pack::remove(&id)?;
    let mut l = crate::cursor::load();
    let d = crate::cursor::Looks::default();
    if l.red.scheme == id { l.red = d.red; }
    if l.own.scheme == id { l.own = d.own; }
    cursor_set(l)
}

#[cfg(not(windows))]
#[tauri::command]
fn cursor_pack_add() -> Result<(), String> {
    Err("so no Windows".into())
}
#[cfg(not(windows))]
#[tauri::command]
fn cursor_pack_remove() -> Result<(), String> {
    Err("so no Windows".into())
}
#[cfg(not(windows))]
#[tauri::command]
fn cursor_get() -> Result<(), String> {
    Err("so no Windows".into())
}
#[cfg(not(windows))]
#[tauri::command]
fn cursor_set() -> Result<(), String> {
    Err("so no Windows".into())
}
#[cfg(not(windows))]
#[tauri::command]
fn cursor_image() -> Result<(), String> {
    Err("so no Windows".into())
}

#[tauri::command]
fn save_cfg(cfg: CfgDto) {
    cfg.to_cfg().save();
}

#[tauri::command]
fn key_name(mods: u32, vk: u32) -> String {
    hk_name(Hk { mods, vk })
}

#[tauri::command]
fn key_code(code: String, solo: bool) -> Option<u32> {
    code_to_vk(&code, solo)
}

#[tauri::command]
fn start(cfg: CfgDto) -> Result<(), String> {
    let c = cfg.to_cfg();
    if c.mode == 2 && c.ip.trim().is_empty() {
        return Err("Neste modo e preciso o IP do outro PC (rode ipconfig nele e use o IPv4).".into());
    }
    for i in 0..6 {
        for j in (i + 1)..6 {
            if c.hk[i] == c.hk[j] {
                return Err(format!("{} esta em duas acoes. Mude um deles em Atalhos.", hk_name(c.hk[i])));
            }
        }
    }
    c.save();
    stop_engine();
    start_engine(c.mode, &c.ip, &c.port, &c.pass, c.side, &c.net)
}

#[tauri::command]
fn stop() {
    stop_engine();
}

#[tauri::command]
fn autostart(on: bool) -> Result<String, String> {
    set_autostart(on)?;
    Ok(if on { installed_exe().map(|p| p.display().to_string()).unwrap_or_default() } else { String::new() })
}

#[tauri::command]
async fn check_update() -> Result<Option<String>, String> {
    let r = tauri::async_runtime::spawn_blocking(crate::updater::check).await.map_err(|e| e.to_string())??;
    let tag = r.as_ref().map(|r| r.tag.clone());
    *RELEASE.lock().unwrap() = r;
    Ok(tag)
}

#[tauri::command]
async fn install_update() -> Result<(), String> {
    let rel = RELEASE.lock().unwrap().clone().ok_or("procure a atualizacao primeiro")?;
    let exe = tauri::async_runtime::spawn_blocking(move || crate::updater::install(&rel)).await.map_err(|e| e.to_string())??;
    // a versao nova abre ja como administrador (herda deste processo)
    stop_engine();
    let _ = Command::new(exe).spawn();
    std::process::exit(0);
}

#[tauri::command]
fn quit() {
    quit_app();
}

fn tray_icon_image() -> (Vec<u8>, u32, u32) {
    // anel com um ponto no centro, no azul da interface
    let n = 32u32;
    let mut px = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 + 0.5 - 16.0, y as f32 + 0.5 - 16.0);
            let d = (dx * dx + dy * dy).sqrt();
            if (11.0..=15.0).contains(&d) || d <= 4.5 {
                let i = ((y * n + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[0x8c, 0xa3, 0xcc, 0xff]);
            }
        }
    }
    (px, n, n)
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

pub fn run() {
    crate::updater::cleanup();
    #[cfg(windows)]
    crate::cursor::enable_own();
    crate::engine::show_cursor();
    let hidden = std::env::args().any(|a| a == "--autostart") && config_path().exists();
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![init, local_ip, interfaces, ip_in_range, net_range, peers, wake, monitors, grant_input, cursor_get, cursor_set, cursor_image, cursor_pack_add, cursor_pack_remove, save_cfg, key_name, key_code, start, stop, autostart, check_update, install_update, quit])
        .setup(move |app| {
            let _ = APP.set(app.handle().clone());
            if let Some(c) = Cfg::load() {
                crate::range::set(&c.net);
                #[cfg(windows)]
                c.migrate_pass();
            }
            crate::discovery::start(beacon_info);
            let win = tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()));
            // so na compilacao de testes: deixa um script controlar a tela (nunca vai na release)
            #[cfg(all(windows, debug_assertions))]
            let win = match std::env::var("HORUS_TEST_ARGS") {
                Ok(a) => win.additional_browser_args(&a),
                Err(_) => win,
            };
            win
                .title("Horus-control")
                .inner_size(1120.0, 760.0)
                .min_inner_size(1000.0, 700.0)
                .center()
                .visible(!hidden)
                .build()?;

            // bandeja: clique abre; menu com abrir e sair
            use tauri::menu::{Menu, MenuItem};
            use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
            let open = MenuItem::with_id(app, "open", "Abrir", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Sair (encerrar)", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            let (rgba, w, h) = tray_icon_image();
            #[cfg(target_os = "linux")]
            if !lin::tray_ok() {
                TRAYLESS.store(true, std::sync::atomic::Ordering::SeqCst);
                return Ok(());
            }
            TrayIconBuilder::with_id("main")
                .icon(tauri::image::Image::new_owned(rgba, w, h))
                .tooltip("Horus-control")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, e| match e.id().as_ref() {
                    "open" => show_main(app),
                    _ => quit_app(),
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;
            Ok(())
        })
        // X = continua na bandeja; o botao Sair encerra de vez
        .on_window_event(|w, e| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                if TRAYLESS.load(std::sync::atomic::Ordering::SeqCst) {
                    quit_app(); // sem bandeja nao ha como reabrir: fecha de verdade
                }
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("falha ao abrir a interface");
}
