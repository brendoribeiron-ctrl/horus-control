// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Horus-control: KVM por software para Windows.
//
// Modos:
//   horus-control                                   2 mouses neste PC (teste)
//   horus-control receive <porta> <senha>           PC do monitor: mouse 2 vem da rede
//   horus-control send <ip> <porta> <senha>         PC do mouse: envia o mouse (Ctrl+Alt+M liga/desliga)
//   horus-control link <porta> <senha> <lado> [ip]  teclado+mouse com vai e volta entre 2 PCs
//        <lado> = onde o OUTRO PC fica em relacao a este: left | right | top | bottom
//        Um PC roda sem [ip] (escuta) e o outro com o ip do primeiro (conecta).
//
// Atalhos: Ctrl+Alt+Q sai. Ctrl+Alt+Pause/Break (ou Ctrl+Alt+End) devolve o cursor ao PC de origem.

use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicIsize, Ordering};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::Pointer::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;


use crate::net;
use crate::net::Msg;

const CURSOR_SIZE: i32 = 20;
const WM_NET: u32 = WM_APP;
const WM_FORCE_LOCAL: u32 = WM_APP + 1;
const BUTTON_MASK: u32 = 0x0FFF; // botoes + roda no formato Raw Input
/// Marca nos eventos de mouse que o Horus injeta (o Raw Input devolve esse valor).
const HORUS_INJECTED: usize = 0x484F_5255;
/// Eventos de teste (mouse_event com esta marca) contam como mouse fisico nos ganchos.
const TEST_PHYSICAL: usize = 0x5445_5354;
/// Eventos de teste com esta marca contam como o mouse fisico do PC que recebe o vermelho
/// (no teste os dois motores rodam no mesmo PC).
const TEST_LOCAL: usize = 0x5445_5355;

#[derive(Clone, Copy, PartialEq)]
enum Mode { Local, Send, Recv, Link, Dual }

#[derive(Clone, Copy, PartialEq)]
enum Ctl { Local, Remote, Controlled }

#[derive(Clone, Copy, PartialEq)]
enum Side { Left, Right, Top, Bottom }

impl Side {
    fn id(self) -> u8 { match self { Side::Left => 0, Side::Right => 1, Side::Top => 2, Side::Bottom => 3 } }
    fn flip(self) -> Side { match self { Side::Left => Side::Right, Side::Right => Side::Left, Side::Top => Side::Bottom, Side::Bottom => Side::Top } }
    fn opposite_id(self) -> u8 { match self { Side::Left => 1, Side::Right => 0, Side::Top => 3, Side::Bottom => 2 } }
}

struct State {
    mode: Mode,
    hwnd: HWND,
    overlay: HWND,
    // modo local / segundo mouse
    mouse2: Option<isize>,
    pos2: (i32, i32),
    touch_ok: bool,
    touching: bool,
    screen: (i32, i32),
    sending: bool,
    // modo link
    ctl: Ctl,
    side: Side,
    connected: bool,
    mods: (bool, bool, bool), // ctrl, alt, shift (segurados agora, so para o hook)
    pressed: Vec<(u16, u16, u8)>,
    mouse_hook: Option<HHOOK>,
    kb_hook: Option<HHOOK>,
    last_seq: u32,
    // a troca pela borda so vale depois de o cursor se afastar da borda
    // (evita trocar sozinho assim que conecta, com o cursor encostado)
    armed: bool,
    arm_from: Option<(i32, i32)>, // onde o cursor estava quando a troca foi desarmada
    remote_mons: Vec<[i32; 4]>,   // monitores do outro PC (coordenadas dele): x, y, largura, altura
    layout: Option<(i32, i32)>,   // onde fica a origem da tela do outro PC, nas coordenadas daqui
    cfg_stamp: Option<std::time::SystemTime>,
    layout_rev: u32, // muda so quando o usuario arruma os monitores na janela
    origin: (i32, i32), // centro do monitor de onde o cursor saiu (destino do atalho de voltar)
    // movimento do mouse acumulado para mandar em lotes (menos pacotes)
    pend: (i32, i32),
    last_flush: std::time::Instant,
    hk: [Hk; 5], // atalhos: voltar, alternar, sair, enviar-mouse, segurar-para-mexer-o-outro
    last_remote: std::time::Instant, // ultimo movimento recebido do PC que controla
    local_acc: (i32, std::time::Instant), // movimento fisico local acumulado (retomar controle)
    incoming: Option<Incoming>, // arquivos chegando do outro PC
    steering: bool, // modo 2 cursores: tecla segurada = o mouse daqui mexe so o cursor do outro PC
    direct_click: bool,             // clique do vermelho direto na janela (sem usar o cursor) onde se sabe que funciona
    direct_down: Option<HWND>,      // janela que recebeu o botao esquerdo direto e ainda nao o soltou
    direct_seen: Vec<String>,       // classes de janela ja anotadas no registro
    two_cursors: bool, // vai e volta: o mouse que chega do outro PC vira um 2o cursor (o daqui continua livre)
    ghost_on: bool,    // o 2o cursor do outro PC esta na tela agora
    ghost_drag: Option<(i32, i32)>, // 2o cursor com botao apertado: onde o cursor daqui esta (ele continua andando)
    ghost_btns: u32,                // botoes do 2o cursor apertados agora (1 esq, 2 dir, 4 meio)
    main_ov: HWND,                  // desenho do cursor daqui enquanto o real esta emprestado ao vermelho
    hold_hook: Option<HHOOK>,
    cur_hot: (i32, i32), // ponta da seta dentro do desenho (copiada do cursor do Windows)
    main_queue: Vec<(u32, (i32, i32), u32)>, // cliques do seu mouse enquanto o vermelho segura: (mensagem, onde, dado)
    red_queue: Vec<(u32, u16, (i32, i32))>,  // cliques do vermelho enquanto o seu mouse segura: (botoes, dado, onde)
}

/// Atalho: mods = 1 shift, 2 ctrl, 4 alt (mesmo formato do controle de atalho do Windows).
#[derive(Clone, Copy, PartialEq)]
pub struct Hk {
    pub mods: u32,
    pub vk: u32,
}

/// Padroes: voltar = Ctrl+Alt+Pause, alternar = Ctrl+Alt+Insert, sair = Ctrl+Alt+Q, enviar = Ctrl+Alt+M.
pub const DEFAULT_HK: [Hk; 5] = [
    Hk { mods: 6, vk: 0x13 },
    Hk { mods: 6, vk: 0x2D },
    Hk { mods: 6, vk: 0x51 },
    Hk { mods: 6, vk: 0x4D },
    Hk { mods: 0, vk: 0x91 }, // segurar: Scroll Lock
];
const HK_KEYS: [&str; 5] = ["hk_ret", "hk_switch", "hk_quit", "hk_send", "hk_hold"];

fn config_file() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    std::path::Path::new(&base).join("horus-control").join("config.ini")
}

/// Arrumacao dos monitores gravada pela janela: monitores do outro PC e onde ele fica.
fn load_layout() -> Option<(Vec<[i32; 4]>, Option<(i32, i32)>, u32)> {
    let txt = std::fs::read_to_string(config_file()).ok()?;
    if !txt.contains("hk_hold=") {
        return None; // arquivo sendo gravado agora: tenta de novo depois
    }
    let mut mons = Vec::new();
    let mut layout = None;
    let mut rev = 0;
    for line in txt.lines() {
        if let Some(v) = line.strip_prefix("layout_rev=") {
            rev = v.trim().parse().unwrap_or(0);
        }
        if let Some(v) = line.strip_prefix("remote_mons=") {
            mons = parse_mons(v);
        } else if let Some(v) = line.strip_prefix("layout=") {
            let n: Vec<i32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if n.len() == 2 {
                layout = Some((n[0], n[1]));
            }
        }
    }
    Some((mons, layout, rev))
}

fn parse_mons(v: &str) -> Vec<[i32; 4]> {
    v.split(';')
        .filter_map(|m| {
            let n: Vec<i32> = m.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (n.len() == 4 && n[2] > 0 && n[3] > 0).then(|| [n[0], n[1], n[2], n[3]])
        })
        .take(16)
        .collect()
}

fn mons_text(list: &[[i32; 4]]) -> String {
    list.iter().map(|m| format!("{},{},{},{}", m[0], m[1], m[2], m[3])).collect::<Vec<_>>().join(";")
}

/// Opcao "dois cursores" do vai e volta (ligada se nao estiver escrita no config.ini).
/// Opcao "clique simultaneo" (ligada se nao estiver escrita no config.ini).
fn load_direct_click() -> bool {
    std::fs::read_to_string(config_file())
        .map(|t| !t.lines().any(|l| l.trim() == "direct_click=0"))
        .unwrap_or(true)
}

fn load_two_cursors() -> bool {
    std::fs::read_to_string(config_file())
        .map(|t| !t.lines().any(|l| l.trim() == "two_cursors=0"))
        .unwrap_or(true)
}

/// Le os atalhos do config.ini (a mesma configuracao da janela); o que faltar usa o padrao.
fn load_hotkeys() -> [Hk; 5] {
    let mut hk = DEFAULT_HK;
    if let Ok(txt) = std::fs::read_to_string(config_file()) {
        for line in txt.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let Some(i) = HK_KEYS.iter().position(|x| *x == k) else { continue };
            let Some((m, vk)) = v.trim().split_once(':') else { continue };
            if let (Ok(m), Ok(vk)) = (m.parse::<u32>(), vk.parse::<u32>()) {
                if vk != 0 {
                    hk[i] = Hk { mods: m & 7, vk };
                }
            }
        }
    }
    hk
}

pub fn hk_name(h: Hk) -> String {
    let mut s = String::new();
    if h.mods & 2 != 0 { s += "Ctrl+"; }
    if h.mods & 4 != 0 { s += "Alt+"; }
    if h.mods & 1 != 0 { s += "Shift+"; }
    let key = match h.vk {
        0x13 => "Pause".to_string(),
        0x03 => "Break".to_string(),
        0x23 => "End".to_string(),
        0x24 => "Home".to_string(),
        0x2D => "Insert".to_string(),
        0x2E => "Delete".to_string(),
        0x21 => "PageUp".to_string(),
        0x22 => "PageDown".to_string(),
        0x25 => "Esquerda".to_string(),
        0x26 => "Cima".to_string(),
        0x27 => "Direita".to_string(),
        0x28 => "Baixo".to_string(),
        0x20 => "Espaco".to_string(),
        0x91 => "ScrollLock".to_string(),
        0xA0 | 0xA1 => "Shift direito".to_string(),
        0xA2 | 0xA3 => "Ctrl direito".to_string(),
        0xA4 | 0xA5 => "Alt direito".to_string(),
        0x70..=0x87 => format!("F{}", h.vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => (h.vk as u8 as char).to_string(),
        v => format!("tecla {v:#x}"),
    };
    s + &key
}

fn to_mod(m: u32) -> HOT_KEY_MODIFIERS {
    let mut r = HOT_KEY_MODIFIERS(0);
    if m & 1 != 0 { r |= MOD_SHIFT; }
    if m & 2 != 0 { r |= MOD_CONTROL; }
    if m & 4 != 0 { r |= MOD_ALT; }
    r
}

/// Pause e Ctrl+Break sao a mesma tecla fisica; o Windows as entrega com codigos diferentes.
fn same_key(a: u32, b: u32) -> bool {
    a == b || (matches!(a, 0x13 | 0x03) && matches!(b, 0x13 | 0x03))
}

thread_local! {
    static ST: RefCell<State> = RefCell::new(State {
        mode: Mode::Local, hwnd: HWND::default(), overlay: HWND::default(),
        mouse2: None, pos2: (400, 400), touch_ok: false, touching: false, screen: (1920, 1080),
        sending: false,
        ctl: Ctl::Local, side: Side::Right, connected: false, mods: (false, false, false),
        pressed: Vec::new(), mouse_hook: None, kb_hook: None, last_seq: 0,
        armed: false, arm_from: None, remote_mons: Vec::new(), layout: None, cfg_stamp: None, layout_rev: 0, incoming: None, last_remote: std::time::Instant::now(), local_acc: (0, std::time::Instant::now()), steering: false, direct_click: true, direct_down: None, direct_seen: Vec::new(), two_cursors: true, ghost_on: false, ghost_drag: None, ghost_btns: 0, main_ov: HWND::default(), hold_hook: None, cur_hot: (0, 0), main_queue: Vec::new(), red_queue: Vec::new(), origin: (960, 540), pend: (0, 0), last_flush: std::time::Instant::now(), hk: DEFAULT_HK,
    });
}

fn st<R>(f: impl FnOnce(&mut State) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

static MSG_HWND: AtomicIsize = AtomicIsize::new(0);
static HINST: AtomicIsize = AtomicIsize::new(0);

fn wake() {
    unsafe {
        let h = MSG_HWND.load(Ordering::SeqCst);
        let _ = PostMessageW(Some(HWND(h as *mut _)), WM_NET, WPARAM(0), LPARAM(0));
    }
}

pub fn engine_main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let usage = || println!(
        "Uso:\n  horus-control\n  horus-control receive <porta> <senha>\n  horus-control send <ip> <porta> <senha>\n  horus-control dual <porta> <senha> [ip-do-outro-pc]\n  horus-control link <porta> <senha> <left|right|top|bottom> [ip-do-outro-pc]"
    );
    let mut mode = Mode::Local;
    let mut conn: Option<(String, u16)> = None;
    let (mut port, mut pass, mut side) = (7777u16, String::new(), Side::Right);
    match args.get(1).map(|s| s.as_str()) {
        None | Some("local") => {}
        Some("receive") if args.len() >= 4 => {
            mode = Mode::Recv;
            port = args[2].parse().unwrap_or(7777);
            pass = args[3].clone();
        }
        Some("send") if args.len() >= 5 => {
            mode = Mode::Send;
            conn = Some((args[2].clone(), args[3].parse().unwrap_or(7777)));
            pass = args[4].clone();
        }
        Some("dual") if args.len() >= 4 => {
            mode = Mode::Dual;
            port = args[2].parse().unwrap_or(7777);
            pass = args[3].clone();
            if let Some(ip) = args.get(4) {
                conn = Some((ip.clone(), port));
            }
        }
        Some("link") if args.len() >= 5 => {
            mode = Mode::Link;
            port = args[2].parse().unwrap_or(7777);
            pass = args[3].clone();
            side = match args[4].as_str() {
                "left" => Side::Left,
                "right" => Side::Right,
                "top" => Side::Top,
                "bottom" => Side::Bottom,
                _ => { usage(); return Ok(()); }
            };
            if let Some(ip) = args.get(5) {
                conn = Some((ip.clone(), port));
            }
        }
        _ => { usage(); return Ok(()); }
    }
    // senha "-" = ler da variavel HORUS_PASSWORD (a interface usa isso para
    // a senha nao aparecer na lista de processos)
    if pass == "-" {
        pass = std::env::var("HORUS_PASSWORD").unwrap_or_default();
    }
    if pass.is_empty() && mode != Mode::Local {
        println!("[aviso] SEM SENHA: a conexao nao e protegida. Por seguranca, so aceito PCs da rede local.");
    }

    unsafe {
        show_cursor();
        let hinst = GetModuleHandleW(None)?;
        HINST.store(hinst.0 as isize, Ordering::SeqCst);

        let cls = w!("HorusControlMsg");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(msg_proc), hInstance: hinst.into(), lpszClassName: cls, ..Default::default()
        });
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0), cls, w!("horus"), WINDOW_STYLE(0),
            0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(hinst.into()), None,
        )?;
        MSG_HWND.store(hwnd.0 as isize, Ordering::SeqCst);

        let ocls = w!("HorusControlOverlay");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(overlay_proc), hInstance: hinst.into(), lpszClassName: ocls,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), ..Default::default()
        });
        let overlay = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            ocls, w!(""), WS_POPUP, 400, 400, CURSOR_SIZE, CURSOR_SIZE, None, None, Some(hinst.into()), None,
        )?;
        let _ = ShowWindow(overlay, SW_HIDE);
        let main_ov = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            ocls, w!(""), WS_POPUP, 400, 400, CURSOR_SIZE, CURSOR_SIZE, None, None, Some(hinst.into()), None,
        )?;
        let _ = ShowWindow(main_ov, SW_HIDE);
        if !paint_cursors(overlay, main_ov) {
            // nao deu para copiar a seta do Windows: usa o triangulo desenhado a mao
            SetLayeredWindowAttributes(overlay, COLORREF(0), 0, LWA_COLORKEY)?;
            SetLayeredWindowAttributes(main_ov, COLORREF(0), 0, LWA_COLORKEY)?;
        }

        let touch_ok = InitializeTouchInjection(1, TOUCH_FEEDBACK_NONE).is_ok();
        let sw = GetSystemMetrics(SM_CXSCREEN);
        let sh = GetSystemMetrics(SM_CYSCREEN);
        st(|s| {
            s.mode = mode; s.hwnd = hwnd; s.overlay = overlay; s.main_ov = main_ov; s.touch_ok = touch_ok;
            s.screen = (sw, sh); s.pos2 = (sw / 2, sh / 2); s.side = side;
        });
        // atalhos (configuraveis pela aba "Atalhos" da janela; lidos do config.ini)
        let hk = load_hotkeys();
        st(|s| { s.hk = hk; s.two_cursors = load_two_cursors(); s.direct_click = load_direct_click(); });
        reload_layout(true);
        let (k_ret, k_switch, k_quit, k_send) = (hk[0], hk[1], hk[2], hk[3]);
        if RegisterHotKey(Some(hwnd), 1, to_mod(k_quit.mods), k_quit.vk).is_err() {
            println!("[aviso] {} (sair) ja esta em uso por outro programa", hk_name(k_quit));
        }

        match mode {
            Mode::Local => {
                reg_mouse(hwnd, 2)?;
                println!("Horus-control (local). Toque simulado: {}", if touch_ok { "OK" } else { "indisponivel" });
                println!("Aperte o BOTAO DO MEIO no mouse que sera o MOUSE 2. Sair: {}", hk_name(k_quit));
            }
            Mode::Dual => {
                // sem a tecla: seu mouse mexe so neste PC. SEGURANDO a tecla: o mouse daqui
                // mexe so o 2o cursor no outro PC (e este PC fica parado). Solta e volta ao normal.
                reg_mouse(hwnd, 1)?;
                let _ = ShowWindow(overlay, SW_SHOWNOACTIVATE);
                move_overlay();
                let hi = HINSTANCE(HINST.load(Ordering::SeqCst) as *mut _);
                let mh = SetWindowsHookExW(WH_MOUSE_LL, Some(dual_ms_proc), Some(hi), 0).ok();
                let kh = SetWindowsHookExW(WH_KEYBOARD_LL, Some(dual_kb_proc), Some(hi), 0).ok();
                st(|s| { s.mouse_hook = mh; s.kb_hook = kh; });
                net::start(conn.clone(), port, &pass, 254, wake);
                println!("Dois cursores: o mouse do outro PC aparece aqui como 2o cursor. Segure {} para o SEU mouse mexer o cursor do outro PC; solte para voltar a mexer este PC. Sair: {}", hk_name(hk[4]), hk_name(k_quit));
            }
            Mode::Recv => {
                let _ = ShowWindow(overlay, SW_SHOWNOACTIVATE);
                move_overlay();
                net::start(None, port, &pass, 255, wake);
                println!("Receptor (mouse 2 pela rede). Toque simulado: {}", if touch_ok { "OK" } else { "indisponivel" });
                println!("Seu mouse normal continua funcionando. Sair: {}", hk_name(k_quit));
            }
            Mode::Send => {
                if RegisterHotKey(Some(hwnd), 2, to_mod(k_send.mods), k_send.vk).is_err() {
                    println!("[aviso] {} (ligar/desligar envio) ja esta em uso por outro programa", hk_name(k_send));
                }
                net::start(conn.clone(), port, &pass, 255, wake);
                println!("Emissor. {} liga/desliga o envio do mouse. Sair: {}", hk_name(k_send), hk_name(k_quit));
            }
            Mode::Link => {
                reg_mouse(hwnd, 1)?; // so observa; nao mexe no mouse local
                SetTimer(Some(hwnd), 1, 1000, None); // reserva: o aviso do Windows ja acorda na hora
                let _ = AddClipboardFormatListener(hwnd);
                st(|s| s.last_seq = GetClipboardSequenceNumber());
                net::start(conn.clone(), port, &pass, side.id(), wake);
                // voltar ao PC de origem (vale nos dois PCs). Pause e Ctrl+Break chegam com codigos diferentes.
                let _ = RegisterHotKey(Some(hwnd), 3, to_mod(k_ret.mods), k_ret.vk);
                if matches!(k_ret.vk, 0x13 | 0x03) {
                    let other = if k_ret.vk == 0x13 { 0x03 } else { 0x13 };
                    let _ = RegisterHotKey(Some(hwnd), 4, to_mod(k_ret.mods), other);
                }
                let _ = RegisterHotKey(Some(hwnd), 5, to_mod(k_switch.mods), k_switch.vk);
                if st(|s| s.two_cursors) {
                    println!("Dois cursores: o mouse do outro PC aparece aqui como um cursor vermelho, e o mouse daqui continua livre.");
                }
                println!(
                    "Link: o outro PC fica no lado {}. Voltar ao PC de origem: {} (ou Ctrl+Alt+End). Alternar de PC: {}. Sair: {}.",
                    args[4], hk_name(k_ret), hk_name(k_switch), hk_name(k_quit)
                );
            }
        }
        // vigia: se a thread principal travar (e deixar o mouse/teclado presos nos hooks),
        // encerra o processo, e o Windows solta tudo.
        tick();
        SetTimer(Some(hwnd), 3, 250, None);
        std::thread::spawn(watchdog);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // limpeza: soltar teclas, tirar hooks
        release_all_keys();
        remove_hooks();
        show_cursor();
    }
    Ok(())
}

// ---------------------------------------------------------------- janelas

// ---------------------------------------------------------------- vigia (anti-travamento)

static LAST_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn tick() {
    LAST_TICK.store(now_ms(), Ordering::Relaxed);
}

fn watchdog() {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let last = LAST_TICK.load(Ordering::Relaxed);
        if last != 0 && now_ms().saturating_sub(last) > 5000 {
            println!("[erro] O programa travou por mais de 5s. Encerrando para liberar o mouse e o teclado.");
            show_cursor();
            std::process::exit(3);
        }
    }
}

unsafe extern "system" fn overlay_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if m == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let main = h == st(|s| s.main_ov);
            let brush = CreateSolidBrush(COLORREF(if main { 0x00FF_FFFF } else { 0x0000_00FF }));
            let pen = CreatePen(PS_SOLID, 1, COLORREF(if main { 0x0020_2020 } else { 0x0000_00FF }));
            let old = SelectObject(dc, brush.into());
            let oldp = SelectObject(dc, pen.into());
            let pts = [
                POINT { x: 0, y: 0 },
                POINT { x: 0, y: CURSOR_SIZE - 2 },
                POINT { x: (CURSOR_SIZE as f32 * 0.7) as i32, y: (CURSOR_SIZE as f32 * 0.7) as i32 },
            ];
            let _ = Polygon(dc, &pts);
            SelectObject(dc, oldp);
            SelectObject(dc, old);
            let _ = DeleteObject(pen.into());
            let _ = DeleteObject(brush.into());
            let _ = EndPaint(h, &ps);
            return LRESULT(0);
        }
        DefWindowProcW(h, m, w, l)
    }
}

unsafe extern "system" fn msg_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            0x031D => {
                // WM_CLIPBOARDUPDATE: algo foi copiado
                clipboard_tick(h);
                LRESULT(0)
            }
            WM_INPUT => {
                tick();
                on_raw_input(HRAWINPUT(l.0 as _));
                DefWindowProcW(h, m, w, l)
            }
            WM_HOTKEY => {
                match w.0 {
                    2 => toggle_sending(h),
                    3 | 4 => return_to_origin(),
                    5 => switch_pc(),
                    _ => PostQuitMessage(0),
                }
                LRESULT(0)
            }
            WM_NET => {
                tick();
                for m in net::drain() {
                    handle_msg(m);
                }
                LRESULT(0)
            }
            WM_FORCE_LOCAL => {
                force_local();
                LRESULT(0)
            }
            WM_TIMER => {
                match w.0 {
                    1 => clipboard_tick(h),
                    2 => flush_move(),
                    4 => red_queue_tick(h),
                    _ => {
                        tick();
                        if st(|s| s.mode == Mode::Link) {
                            reload_layout(false);
                        }
                        if st(|s| s.ghost_on && s.ctl != Ctl::Controlled) {
                            end_ghost("estado de controle mudou");
                        }
                        if st(|s| s.ghost_on) {
                            move_overlay(); // mantem o cursor vermelho por cima de janelas que viraram "sempre visivel"
                        }
                        if CURSOR_HIDDEN.load(Ordering::SeqCst) && st(|s| s.ctl != Ctl::Remote && s.ghost_drag.is_none()) {
                            show_cursor();
                        }
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, w, l),
        }
    }
}

// ---------------------------------------------------------------- geometria

fn vscreen() -> (i32, i32, i32, i32) {
    unsafe {
        let l = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let t = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        (l, t, l + w - 1, t + h - 1)
    }
}

fn ratio_of(side: Side, p: POINT) -> u16 {
    let (l, t, r, b) = vscreen();
    let f = match side {
        Side::Left | Side::Right => (p.y - t) as f32 / ((b - t).max(1)) as f32,
        Side::Top | Side::Bottom => (p.x - l) as f32 / ((r - l).max(1)) as f32,
    };
    (f.clamp(0.0, 1.0) * 65535.0) as u16
}

fn entry_point(side: Side, ratio: u16) -> (i32, i32) {
    let (l, t, r, b) = vscreen();
    let f = ratio as f32 / 65535.0;
    let inset = 6;
    match side {
        Side::Left => (l + inset, t + (f * (b - t) as f32) as i32),
        Side::Right => (r - inset, t + (f * (b - t) as f32) as i32),
        Side::Top => (l + (f * (r - l) as f32) as i32, t + inset),
        Side::Bottom => (l + (f * (r - l) as f32) as i32, b - inset),
    }
}

// ---------------------------------------------------------------- esconder o cursor

const CURSOR_IDS: [u32; 14] = [32512, 32513, 32514, 32515, 32516, 32640, 32641, 32642, 32643, 32644, 32645, 32646, 32648, 32649];
static CURSOR_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Enquanto o mouse esta no outro PC, o cursor daqui some (troca as setas do sistema por uma
/// transparente), como se ele tivesse mesmo ido para la.
unsafe fn hide_cursor() {
    unsafe {
        if CURSOR_HIDDEN.swap(true, Ordering::SeqCst) {
            return;
        }
        let hinst = HINSTANCE(HINST.load(Ordering::SeqCst) as *mut _);
        let and = [0xFFu8; 128];
        let xor = [0u8; 128];
        for id in CURSOR_IDS {
            // o Windows fica com o cursor passado, entao cada seta ganha uma copia propria
            if let Ok(c) = CreateCursor(Some(hinst), 0, 0, 32, 32, and.as_ptr() as _, xor.as_ptr() as _) {
                let _ = SetSystemCursor(c, SYSTEM_CURSOR_ID(id));
            }
        }
    }
}

/// Devolve as setas normais do sistema. Pode ser chamada sempre (tambem ao abrir e ao sair).
pub fn show_cursor() {
    CURSOR_HIDDEN.store(false, Ordering::SeqCst);
    unsafe {
        let _ = SystemParametersInfoW(SPI_SETCURSORS, 0, None, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
}

// ---------------------------------------------------------------- monitores dos dois PCs

/// Retangulo [esq, topo, dir, baixo) (direita e baixo exclusivos).
#[derive(Clone, Copy)]
struct Rc { l: i32, t: i32, r: i32, b: i32 }

impl Rc {
    fn has(&self, x: i32, y: i32) -> bool { x >= self.l && x < self.r && y >= self.t && y < self.b }
    fn clamp(&self, x: i32, y: i32) -> (i32, i32) { (x.clamp(self.l, self.r - 1), y.clamp(self.t, self.b - 1)) }
    fn of(m: [i32; 4]) -> Rc { Rc { l: m[0], t: m[1], r: m[0] + m[2], b: m[1] + m[3] } }
}

/// Monitores deste PC, como o Windows os arruma.
pub fn own_monitors() -> Vec<[i32; 4]> {
    unsafe extern "system" fn cb(_m: HMONITOR, _dc: HDC, r: *mut RECT, data: LPARAM) -> BOOL {
        unsafe {
            let v = &mut *(data.0 as *mut Vec<[i32; 4]>);
            let r = &*r;
            v.push([r.left, r.top, r.right - r.left, r.bottom - r.top]);
        }
        TRUE
    }
    let mut v: Vec<[i32; 4]> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    if v.is_empty() {
        let (l, t, r, b) = vscreen();
        v.push([l, t, r - l + 1, b - t + 1]);
    }
    v
}

fn own_rects() -> Vec<Rc> {
    own_monitors().into_iter().map(Rc::of).collect()
}

/// Monitores do outro PC nas coordenadas daqui. Sem arrumacao gravada, ficam encostados
/// no lado escolhido (como era antes).
fn remote_rects() -> Vec<Rc> {
    let (mons, layout, side) = st(|s| (s.remote_mons.clone(), s.layout, s.side));
    let mons = if mons.is_empty() {
        // ainda nao chegou a lista do outro PC: supoe um monitor do tamanho do principal daqui
        let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        vec![[0, 0, w, h]]
    } else {
        mons
    };
    let (ox, oy) = layout.unwrap_or_else(|| auto_layout(&own_monitors(), &mons, side));
    mons.iter().map(|m| Rc::of([m[0] + ox, m[1] + oy, m[2], m[3]])).collect()
}

fn bbox(list: &[[i32; 4]]) -> Rc {
    let mut b = Rc { l: i32::MAX, t: i32::MAX, r: i32::MIN, b: i32::MIN };
    for m in list {
        let r = Rc::of(*m);
        b = Rc { l: b.l.min(r.l), t: b.t.min(r.t), r: b.r.max(r.r), b: b.b.max(r.b) };
    }
    b
}

/// Arrumacao padrao: o bloco do outro PC encostado no lado escolhido, alinhado pelo topo/esquerda.
fn auto_layout(own: &[[i32; 4]], remote: &[[i32; 4]], side: Side) -> (i32, i32) {
    let (o, r) = (bbox(own), bbox(remote));
    match side {
        Side::Right => (o.r - r.l, o.t - r.t),
        Side::Left => (o.l - r.r, o.t - r.t),
        Side::Top => (o.l - r.l, o.t - r.b),
        Side::Bottom => (o.l - r.l, o.b - r.t),
    }
}

enum Route {
    Stay,
    Here(i32, i32),  // continua neste PC, neste ponto
    There(i32, i32), // vai para o outro PC, neste ponto (coordenadas dele)
}

/// O cursor em p empurrou para (p + d) e saiu dos monitores daqui. Para onde ele vai?
/// 1) se cair num monitor do outro PC, vai para la, no ponto exato;
/// 2) se sair pela ponta do conjunto todo (no eixo em que o outro PC esta), da a volta
///    e entra pela outra ponta (o ciclo sem fim);
/// 3) senao, fica.
fn route(p: POINT, dx: i32, dy: i32) -> Route {
    let own = own_rects();
    let remote = remote_rects();
    let off = st(|s| s.layout).unwrap_or_else(|| {
        let (mons, side) = st(|s| (s.remote_mons.clone(), s.side));
        if mons.is_empty() { let r = remote_rects()[0]; (r.l, r.t) } else { auto_layout(&own_monitors(), &mons, side) }
    });
    route_in(&own, &remote, off, (p.x, p.y), dx, dy)
}

/// A conta da passagem, sem tocar no Windows (para dar para testar).
/// own e remote nas coordenadas daqui; off = origem do outro PC nas coordenadas daqui.
fn route_in(own: &[Rc], remote: &[Rc], off: (i32, i32), p: (i32, i32), dx: i32, dy: i32) -> Route {
    let (ox, oy) = off;
    let q = (p.0 + dx, p.1 + dy);
    if own.iter().any(|r| r.has(q.0, q.1)) {
        return Route::Here(q.0, q.1);
    }
    if let Some(r) = remote.iter().find(|r| r.has(q.0, q.1)) {
        let (x, y) = r.clamp(q.0, q.1);
        return Route::There(x - ox, y - oy);
    }
    // Ciclo sem fim: so da a volta saindo pela ponta do conjunto inteiro (os monitores dos
    // dois PCs). Uma borda sem vizinho no meio do conjunto (monitores em alturas diferentes)
    // segura o cursor, como no Windows.
    let all: Vec<(Rc, bool)> = own.iter().map(|r| (*r, false)).chain(remote.iter().map(|r| (*r, true))).collect();
    let ab = Rc {
        l: all.iter().map(|(r, _)| r.l).min().unwrap_or(0),
        t: all.iter().map(|(r, _)| r.t).min().unwrap_or(0),
        r: all.iter().map(|(r, _)| r.r).max().unwrap_or(0),
        b: all.iter().map(|(r, _)| r.b).max().unwrap_or(0),
    };
    let to_box = |v: &[Rc]| bbox(&v.iter().map(|r| [r.l, r.t, r.r - r.l, r.b - r.t]).collect::<Vec<_>>());
    let (a, b) = (to_box(own), to_box(remote));
    let horizontal = ((a.l + a.r) - (b.l + b.r)).abs() >= ((a.t + a.b) - (b.t + b.b)).abs();
    let pick = |hit: Option<&(Rc, bool)>, x: i32, y: i32| -> Route {
        match hit {
            // dar a volta para o mesmo monitor seria so pular de um lado para o outro dele
            Some((r, false)) if r.has(p.0, p.1) => Route::Stay,
            Some((r, far)) => {
                let (x, y) = r.clamp(x, y);
                if *far { Route::There(x - ox, y - oy) } else { Route::Here(x, y) }
            }
            None => Route::Stay,
        }
    };
    if horizontal && dx != 0 && (q.0 < ab.l || q.0 >= ab.r) && (q.1 >= ab.t && q.1 < ab.b) {
        let y = p.1;
        let row = |r: &Rc| y >= r.t && y < r.b;
        let hit = if dx > 0 {
            all.iter().filter(|(r, _)| row(r)).min_by_key(|(r, _)| r.l)
        } else {
            all.iter().filter(|(r, _)| row(r)).max_by_key(|(r, _)| r.r)
        };
        return pick(hit, if dx > 0 { i32::MIN } else { i32::MAX }, y);
    }
    if !horizontal && dy != 0 && (q.1 < ab.t || q.1 >= ab.b) && (q.0 >= ab.l && q.0 < ab.r) {
        let x = p.0;
        let col = |r: &Rc| x >= r.l && x < r.r;
        let hit = if dy > 0 {
            all.iter().filter(|(r, _)| col(r)).min_by_key(|(r, _)| r.t)
        } else {
            all.iter().filter(|(r, _)| col(r)).max_by_key(|(r, _)| r.b)
        };
        return pick(hit, x, if dy > 0 { i32::MIN } else { i32::MAX });
    }
    Route::Stay
}

#[cfg(test)]
mod route_tests {
    use super::*;
    fn rc(l: i32, t: i32, w: i32, h: i32) -> Rc { Rc::of([l, t, w, h]) }
    fn there(r: Route) -> bool { matches!(r, Route::There(..)) }
    fn stay(r: Route) -> bool { matches!(r, Route::Stay) }

    // este PC: um 1920x1080; outro PC a direita, 1920x1080 lado a lado
    #[test]
    fn lado_a_lado() {
        let own = [rc(0, 0, 1920, 1080)];
        let rem = [rc(1920, 0, 1920, 1080)];
        let off = (1920, 0);
        assert!(there(route_in(&own, &rem, off, (1919, 500), 3, 0)));
        assert!(stay(route_in(&own, &rem, off, (500, 0), 2, -4)), "topo nao troca");
        assert!(stay(route_in(&own, &rem, off, (500, 1079), 2, 4)), "base nao troca");
        assert!(stay(route_in(&own, &rem, off, (1919, 0), 3, -3)), "canto de cima nao troca");
        // ciclo: saindo pela esquerda entra pela direita do outro PC
        assert!(matches!(route_in(&own, &rem, off, (0, 500), -3, 0), Route::There(1919, 500)));
    }

    // outro PC mais alto e mais acima (o caso do bug: parte de cima sem vizinho)
    #[test]
    fn alturas_diferentes() {
        let own = [rc(0, 0, 1920, 1080)];
        let rem = [rc(1920, -300, 2560, 1440)];
        let off = (1920, -300);
        // daqui, subir pelo topo nao troca
        assert!(stay(route_in(&own, &rem, off, (1800, 0), 3, -5)));
        // passando pela borda comum vai para o outro PC
        assert!(matches!(route_in(&own, &rem, off, (1919, 100), 3, 0), Route::There(2, 400)));
        // outro PC visto de la: este PC a esquerda, em y 300..1380
        let own2 = [rc(0, 0, 2560, 1440)];
        let rem2 = [rc(-1920, 300, 1920, 1080)];
        let off2 = (-1920, 300);
        assert!(stay(route_in(&own2, &rem2, off2, (0, 100), -3, 0)), "acima da borda comum segura");
        assert!(there(route_in(&own2, &rem2, off2, (0, 500), -3, 0)));
    }

    // dois monitores aqui em alturas diferentes + outro PC a direita
    #[test]
    fn monitores_desalinhados() {
        let own = [rc(0, 0, 1920, 1080), rc(1920, -200, 1920, 1080)];
        let rem = [rc(3840, -200, 1920, 1080)];
        let off = (3840, -200);
        // no 2o monitor, parte de cima (y < 0), indo para a esquerda: nao ha monitor la, segura
        assert!(stay(route_in(&own, &rem, off, (1920, -100), -3, 0)));
        // no 1o monitor, parte de baixo (y > 880), indo para a direita: segura
        assert!(stay(route_in(&own, &rem, off, (1919, 1000), 3, 0)));
        // entre os dois monitores deste PC, onde encostam: passa aqui mesmo
        assert!(matches!(route_in(&own, &rem, off, (1919, 500), 3, 0), Route::Here(1922, 500)));
        // borda direita do 2o monitor: vai para o outro PC
        assert!(there(route_in(&own, &rem, off, (3839, 0), 3, 0)));
        // ciclo pela esquerda, na altura do 1o monitor: so ha o outro PC se a altura bater
        assert!(there(route_in(&own, &rem, off, (0, 500), -3, 0)));
        assert!(stay(route_in(&own, &rem, off, (0, 1000), -3, 0)), "sem monitor do outro PC nessa altura");
    }
}

/// Ponto valido mais perto de q, sem sair do monitor onde p esta (bordas internas sem vizinho).
fn clamp_own(p: (i32, i32), q: (i32, i32)) -> (i32, i32) {
    let own = own_rects();
    if own.iter().any(|r| r.has(q.0, q.1)) {
        return q;
    }
    match own.iter().find(|r| r.has(p.0, p.1)).or(own.first()) {
        Some(r) => r.clamp(q.0, q.1),
        None => q,
    }
}

/// A troca so vale depois de o cursor andar uns 40 px desde que ela foi desarmada
/// (cursor encostado na borda ao conectar, ou logo depois de voltar, nao troca sozinho).
fn check_armed(p: POINT) -> bool {
    st(|s| {
        if s.armed {
            return true;
        }
        match s.arm_from {
            None => s.arm_from = Some((p.x, p.y)),
            Some((x, y)) => {
                if (p.x - x).abs() + (p.y - y).abs() > 40 {
                    s.armed = true;
                    s.arm_from = None;
                }
            }
        }
        s.armed
    })
}

/// Le de novo a arrumacao se a janela gravou o arquivo. So vale se o usuario mexeu nos
/// monitores (o contador layout_rev mudou): a janela tambem grava o arquivo por outros
/// motivos, as vezes com uma arrumacao antiga, e isso nao pode desfazer a combinada.
fn reload_layout(first: bool) {
    let stamp = std::fs::metadata(config_file()).and_then(|m| m.modified()).ok();
    if !first && stamp == st(|s| s.cfg_stamp) {
        return;
    }
    let Some((mons, layout, rev)) = load_layout() else { return };
    let dc = load_direct_click();
    st(|s| s.direct_click = dc);
    let changed = st(|s| {
        s.cfg_stamp = stamp;
        if !mons.is_empty() && s.remote_mons.is_empty() {
            s.remote_mons = mons;
        }
        if !first && rev == s.layout_rev {
            return false;
        }
        s.layout_rev = rev;
        let changed = layout.is_some() && layout != s.layout;
        if layout.is_some() {
            s.layout = layout;
        }
        changed
    });
    if changed {
        describe_layout();
        if !first && st(|s| s.connected && s.mode == Mode::Link) {
            if let Some((x, y)) = st(|s| s.layout) {
                net::send(&Msg::Layout(x, y));
                println!("[monitores] arrumacao enviada ao outro PC");
            }
        }
    }
}

/// Diz no registro onde o outro PC ficou (para conferir se e o que aparece na janela).
fn describe_layout() {
    let own = own_monitors();
    let remote = remote_rects();
    let a = bbox(&own);
    let b = bbox(&remote.iter().map(|r| [r.l, r.t, r.r - r.l, r.b - r.t]).collect::<Vec<_>>());
    let dx = (b.l + b.r) - (a.l + a.r);
    let dy = (b.t + b.b) - (a.t + a.b);
    let lado = if dx.abs() >= dy.abs() { if dx > 0 { "a direita" } else { "a esquerda" } } else if dy > 0 { "embaixo" } else { "em cima" };
    println!("[monitores] o outro PC fica {lado} deste (bloco em {},{} ate {},{})", b.l, b.t, b.r, b.b);
}

// ---------------------------------------------------------------- Raw Input

/// 0 = remove, 1 = observa (nao altera o mouse), 2 = observa + NOLEGACY
unsafe fn reg_mouse(hwnd: HWND, kind: u8) -> Result<()> {
    unsafe {
        let rid = [RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x02,
            dwFlags: match kind {
                0 => RIDEV_REMOVE,
                1 => RIDEV_INPUTSINK,
                _ => RIDEV_INPUTSINK | RIDEV_NOLEGACY,
            },
            hwndTarget: if kind == 0 { HWND::default() } else { hwnd },
        }];
        RegisterRawInputDevices(&rid, size_of::<RAWINPUTDEVICE>() as u32)
    }
}

unsafe fn on_raw_input(hri: HRAWINPUT) {
    unsafe {
        let mut size = 0u32;
        let hdr = size_of::<RAWINPUTHEADER>() as u32;
        GetRawInputData(hri, RID_INPUT, None, &mut size, hdr);
        if size == 0 {
            return;
        }
        let mut buf = vec![0u8; size as usize];
        if GetRawInputData(hri, RID_INPUT, Some(buf.as_mut_ptr() as _), &mut size, hdr) == u32::MAX {
            return;
        }
        let raw = &*(buf.as_ptr() as *const RAWINPUT);
        if raw.header.dwType != RIM_TYPEMOUSE.0 {
            return;
        }
        let dev = raw.header.hDevice.0 as isize;
        let mouse = raw.data.mouse;
        if mouse.ulExtraInformation == HORUS_INJECTED as u32 || mouse.ulExtraInformation == TEST_LOCAL as u32 {
            return; // clique que o proprio Horus injetou: nao reenviar (evita eco)
        }
        let flags = mouse.Anonymous.Anonymous.usButtonFlags as u32;
        let data = mouse.Anonymous.Anonymous.usButtonData;
        let (dx, dy) = (mouse.lLastX, mouse.lLastY);
        let relative = (mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 as u16) == 0;
        let mode = st(|s| s.mode);

        match mode {
            Mode::Link => on_raw_link(relative, dx, dy, flags, data),
            Mode::Send => {
                if st(|s| s.sending) && relative {
                    net::send(&Msg::M2(flags as u16, dx as i16, dy as i16, data));
                }
            }
            Mode::Local => on_raw_local(dev, relative, dx, dy, flags, data),
            Mode::Dual => {
                if st(|s| s.steering) && relative {
                    net::send(&Msg::M2(flags as u16, dx as i16, dy as i16, data));
                }
            }
            Mode::Recv => {}
        }
    }
}

unsafe fn on_raw_local(dev: isize, relative: bool, dx: i32, dy: i32, flags: u32, data: u16) {
    unsafe {
        let chosen = st(|s| s.mouse2);
        match chosen {
            None => {
                if flags & RI_MOUSE_MIDDLE_BUTTON_DOWN != 0 {
                    st(|s| {
                        s.mouse2 = Some(dev);
                        let _ = ShowWindow(s.overlay, SW_SHOWNOACTIVATE);
                    });
                    println!("Mouse 2 definido (dispositivo {dev:#x}).");
                    move_overlay();
                } else if relative {
                    move_main(dx, dy);
                    send_buttons(flags, data);
                }
            }
            Some(c) if c == dev => apply_mouse2(dx, dy, flags, data, relative),
            Some(_) => {
                if relative {
                    move_main(dx, dy);
                }
                send_buttons(flags, data);
            }
        }
    }
}

/// So retoma o controle com movimento FISICO deliberado: o outro PC nao pode estar movendo
/// agora (senao e so tremida/encosto no mouse) e o movimento precisa somar ~80 px em 0,4 s.
fn wants_control_back(dx: i32, dy: i32) -> bool {
    use std::time::{Duration, Instant};
    st(|s| {
        if s.last_remote.elapsed() < Duration::from_millis(1500) {
            s.local_acc = (0, Instant::now());
            return false;
        }
        if s.local_acc.1.elapsed() > Duration::from_millis(400) {
            s.local_acc.0 = 0;
        }
        s.local_acc = (s.local_acc.0 + dx.abs() + dy.abs(), Instant::now());
        s.local_acc.0 >= 80
    })
}

unsafe fn on_raw_link(relative: bool, dx: i32, dy: i32, flags: u32, data: u16) {
    unsafe {
        let (ctl, connected) = st(|s| (s.ctl, s.connected));
        match ctl {
            Ctl::Local => {
                if !connected || !relative || (dx == 0 && dy == 0) {
                    return;
                }
                // nao troca de PC arrastando janela/seleção
                if GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0 {
                    return;
                }
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                if !check_armed(p) {
                    return;
                }
                cross_from_here(p, dx, dy);
            }
            Ctl::Remote => {
                if relative && (dx != 0 || dy != 0) {
                    // acumula e manda em lotes de ~4 ms (um mouse de 1000 Hz nao vira 1000 pacotes/s)
                    let due = st(|s| {
                        s.pend.0 += dx;
                        s.pend.1 += dy;
                        s.last_flush.elapsed() >= std::time::Duration::from_millis(4)
                    });
                    if due {
                        flush_move();
                    }
                }
                if flags & BUTTON_MASK != 0 {
                    flush_move(); // o clique tem que chegar depois do movimento
                    net::send(&Msg::Button((flags & BUTTON_MASK) as u16, data));
                }
            }
            Ctl::Controlled if st(|s| s.ghost_on) => {
                // dois cursores: o mouse daqui segue livre neste PC. So se ele atravessar a borda
                // e que vai para o outro PC (e o cursor de la volta para la).
                if !connected || !relative || (dx == 0 && dy == 0) {
                    return;
                }
                if GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0 {
                    return;
                }
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                if !check_armed(p) {
                    return;
                }
                if let Route::There(x, y) = route_if_outside(p, dx, dy) {
                    release_all_keys();
                    end_ghost("o mouse deste PC atravessou a borda");
                    st(|s| s.ctl = Ctl::Local);
                    net::send(&Msg::Release); // o mouse de la volta para la
                    enter_remote_at(x, y);
                }
            }
            Ctl::Controlled => {
                // o dono deste PC mexeu no mouse FISICO (movimento injetado nao gera Raw Input):
                // retoma o controle e avisa o outro PC. Se o cursor ja esta na borda do outro PC,
                // o mesmo movimento ja passa para la (A -> B enquanto B estava no A).
                if relative && (dx != 0 || dy != 0) && connected && wants_control_back(dx, dy) {
                    release_all_keys();
                    st(|s| { s.ctl = Ctl::Local; s.armed = true; });
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    net::send(&Msg::Release);
                    println!("[controle] mouse deste PC usado: controle de volta aqui");
                    cross_from_here(p, dx, dy);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- troca de controle

fn dir_name(dx: i32, dy: i32) -> &'static str {
    if dx.abs() >= dy.abs() { if dx > 0 { "para a direita" } else { "para a esquerda" } } else if dy > 0 { "para baixo" } else { "para cima" }
}

/// So calcula a rota se o movimento sai dos monitores daqui.
fn route_if_outside(p: POINT, dx: i32, dy: i32) -> Route {
    let q = (p.x + dx, p.y + dy);
    if own_rects().iter().any(|r| r.has(q.0, q.1)) {
        return Route::Stay;
    }
    route(p, dx, dy)
}

/// Cursor deste PC empurrando a borda: vai para o outro PC ou da a volta aqui mesmo.
unsafe fn cross_from_here(p: POINT, dx: i32, dy: i32) {
    unsafe {
        match route_if_outside(p, dx, dy) {
            Route::There(x, y) => {
                println!("[monitores] saiu daqui em {},{} indo {}: entra no outro PC em {x},{y}", p.x, p.y, dir_name(dx, dy));
                enter_remote_at(x, y)
            }
            Route::Here(x, y) => {
                println!("[monitores] deu a volta neste PC: de {},{} para {x},{y}", p.x, p.y);
                let _ = SetCursorPos(x, y);
                st(|s| { s.armed = false; s.arm_from = None; });
            }
            Route::Stay => {}
        }
    }
}

unsafe fn enter_remote_at(x: i32, y: i32) {
    unsafe {
        if begin_remote() {
            net::send(&Msg::EnterAt(x, y));
        }
    }
}


unsafe fn enter_remote(ratio: u16, far: bool) {
    unsafe {
        if begin_remote() {
            net::send(&if far { Msg::EnterFar(ratio) } else { Msg::Enter(ratio) });
        }
    }
}

/// Assume o controle do outro PC (a mensagem de entrada e mandada por quem chama).
unsafe fn begin_remote() -> bool {
    unsafe {
        // so assume o controle com o outro PC conectado: sem isso, os hooks engoliriam
        // o mouse e o teclado daqui sem ninguem receber.
        if !st(|s| s.connected) {
            return false;
        }
        let origin = monitor_center_at_cursor();
        let hwnd = st(|s| {
            s.origin = origin;
            s.ctl = Ctl::Remote;
            s.mods = (false, false, false);
            s.pend = (0, 0);
            s.armed = false;
            s.arm_from = None;
            s.hwnd
        });
        install_hooks();
        hide_cursor();
        SetTimer(Some(hwnd), 2, 8, None); // descarrega movimentos acumulados
        let name = hk_name(st(|s| s.hk[0]));
        println!("[controle] agora controlando o OUTRO PC. Volte com: {name}");
        true
    }
}

/// Tira os hooks e solta qualquer estado de "controlando o outro PC". Pode ser chamada
/// a qualquer momento (e mais de uma vez): e a rede de seguranca para nunca deixar
/// o mouse e o teclado deste PC presos.
unsafe fn release_local_input() {
    unsafe {
        if st(|s| s.mode) == Mode::Dual {
            st(|s| s.steering = false); // os ganchos do modo 2 cursores ficam; so solta a direcao
            return;
        }
        remove_hooks();
        show_cursor();
        let hwnd = st(|s| {
            s.pend = (0, 0);
            s.mods = (false, false, false);
            s.hwnd
        });
        let _ = KillTimer(Some(hwnd), 2);
    }
}

unsafe fn leave_remote(ret: Option<u16>) {
    unsafe { leave_remote_at(ret, false) }
}

/// far = volta pela borda oposta (fechando o ciclo)
unsafe fn leave_remote_at(ret: Option<u16>, far: bool) {
    unsafe {
        release_local_input();
        let side = st(|s| { s.ctl = Ctl::Local; s.armed = false; s.side });
        let side = if far { side.flip() } else { side };
        if let Some(r) = ret {
            let (x, y) = entry_point(side, r);
            let _ = SetCursorPos(x, y);
        }
        println!("[controle] controle de volta neste PC");
    }
}

/// Manda o movimento acumulado do mouse (varios eventos viram um pacote so).
unsafe fn flush_move() {
    unsafe {
        let (dx, dy) = st(|s| {
            let p = s.pend;
            s.pend = (0, 0);
            s.last_flush = std::time::Instant::now();
            p
        });
        if dx != 0 || dy != 0 {
            let cx = dx.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            let cy = dy.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            net::send(&Msg::Move(cx, cy));
        }
    }
}

/// Atalho "alternar": passa o controle para o outro PC ou traz de volta, sem precisar da borda.
unsafe fn switch_pc() {
    unsafe {
        let (ctl, side, connected) = st(|s| (s.ctl, s.side, s.connected));
        match ctl {
            Ctl::Local if connected => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                enter_remote(ratio_of(side, p), false);
            }
            Ctl::Remote => force_local(),
            Ctl::Controlled => return_to_origin(),
            _ => {}
        }
    }
}

unsafe fn force_local() {
    unsafe {
        if st(|s| s.ctl) == Ctl::Remote {
            net::send(&Msg::Release);
            leave_remote(None);
            go_home();
        }
    }
}

/// Leva o cursor ao MEIO do monitor de origem e mostra um anel que fecha sobre ele.
unsafe fn go_home() {
    unsafe {
        let (x, y) = st(|s| s.origin);
        let _ = SetCursorPos(x, y);
        show_pulse(x, y);
    }
}

fn monitor_center_at_cursor() -> (i32, i32) {
    unsafe {
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(mon, &mut mi).as_bool() {
            ((mi.rcMonitor.left + mi.rcMonitor.right) / 2, (mi.rcMonitor.top + mi.rcMonitor.bottom) / 2)
        } else {
            (p.x, p.y)
        }
    }
}

// ---- anel animado (feedback visual do retorno)
const PULSE: i32 = 240;

unsafe fn show_pulse(x: i32, y: i32) {
    unsafe {
        let hinst = HINSTANCE(HINST.load(Ordering::SeqCst) as *mut _);
        let cls = w!("HorusControlPulse");
        let _ = RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(pulse_proc), hInstance: hinst, lpszClassName: cls,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), ..Default::default()
        });
        if let Ok(w) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            cls, w!(""), WS_POPUP, x - PULSE / 2, y - PULSE / 2, PULSE, PULSE, None, None, Some(hinst), None,
        ) {
            let _ = SetLayeredWindowAttributes(w, COLORREF(0), 0, LWA_COLORKEY);
            let _ = ShowWindow(w, SW_SHOWNOACTIVATE);
            SetTimer(Some(w), 1, 25, None);
        }
    }
}

unsafe extern "system" fn pulse_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_TIMER => {
                let f = GetWindowLongPtrW(h, GWLP_USERDATA) + 1;
                SetWindowLongPtrW(h, GWLP_USERDATA, f);
                if f > 26 {
                    let _ = KillTimer(Some(h), 1);
                    let _ = DestroyWindow(h);
                } else {
                    let _ = InvalidateRect(Some(h), None, true);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let f = GetWindowLongPtrW(h, GWLP_USERDATA) as i32;
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let c = PULSE / 2;
                // dois aneis fecham em direcao ao cursor; o ultimo quadro deixa so um ponto
                for k in 0..2 {
                    let r = (c - 6) - (f + k * 8) * (c - 24) / 26;
                    if r > 8 {
                        let pen = CreatePen(PS_SOLID, 6 - k * 2, COLORREF(0x00D2_C800)); // ciano vivo (BGR)
                        let old = SelectObject(dc, pen.into());
                        let nb = SelectObject(dc, GetStockObject(NULL_BRUSH));
                        let _ = Ellipse(dc, c - r, c - r, c + r, c + r);
                        SelectObject(dc, nb);
                        SelectObject(dc, old);
                        let _ = DeleteObject(pen.into());
                    }
                }
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, w, l),
        }
    }
}

/// Ctrl+Alt+Pause/Break: devolve o controle ao PC de origem, de qualquer um dos dois lados.
unsafe fn return_to_origin() {
    unsafe {
        let ctl = st(|s| s.ctl);
        match ctl {
            // este PC esta mandando teclas/mouse para o outro: volta para ca
            Ctl::Remote => force_local(),
            // este PC esta sendo controlado: avisa o outro para pegar o cursor de volta
            Ctl::Controlled => {
                release_all_keys();
                end_ghost("atalho de voltar apertado neste PC");
                st(|s| s.ctl = Ctl::Local);
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                net::send(&Msg::LeaveHome);
                println!("[controle] controle devolvido ao PC de origem");
            }
            Ctl::Local => {}
        }
    }
}

fn side_name(id: u8) -> &'static str {
    match id { 0 => "a esquerda", 1 => "a direita", 2 => "em cima", _ => "embaixo" }
}

unsafe fn handle_msg(m: Msg) {
    unsafe {
        let (mode, side) = st(|s| (s.mode, s.side));
        match m {
            Msg::Connected(peer) => {
                st(|s| { s.connected = true; s.armed = false; s.arm_from = None; });
                println!("[rede] pareado com o outro PC");
                if mode == Mode::Link {
                    net::send(&Msg::Monitors(own_monitors()));
                }
                if mode == Mode::Link && peer != side.opposite_id() {
                    println!(
                        "[aviso] Conectado, mas os lados nao combinam: aqui o outro PC fica {} e la este PC fica {} (deveriam ser opostos).",
                        side_name(side.id()), side_name(peer)
                    );
                }
            }
            Msg::Disconnected => {
                end_ghost("conexao perdida");
                st(|s| { s.connected = false; s.armed = false; s.incoming = None; });
                println!("[rede] desconectado");
                // SEMPRE solta o mouse e o teclado locais, em qualquer estado
                // (antes so soltava no estado "controlando", e o outro estado deixava os hooks presos)
                release_local_input();
                release_all_keys();
                st(|s| s.ctl = Ctl::Local);
                if matches!(mode, Mode::Recv | Mode::Dual) && st(|s| s.touching) {
                    st(|s| s.touching = false);
                    inject_touch(POINTER_FLAG_UP);
                }
            }
            Msg::Enter(r) | Msg::EnterFar(r) if mode == Mode::Link => {
                let far = matches!(m, Msg::EnterFar(_));
                if st(|s| s.ctl) == Ctl::Remote {
                    // os dois PCs tentaram assumir ao mesmo tempo: desempata.
                    // Quem abriu a conexao cede; o outro continua no controle.
                    if net::IS_CONNECTOR.load(Ordering::SeqCst) {
                        println!("[controle] os dois PCs tentaram assumir juntos; este cedeu.");
                        leave_remote(None);
                    } else {
                        println!("[controle] os dois PCs tentaram assumir juntos; este continua no controle.");
                        net::send(&Msg::Release); // pede ao outro que solte
                        return;
                    }
                }
                st(|s| { s.ctl = Ctl::Controlled; s.armed = false; });
                let (x, y) = entry_point(if far { side.flip() } else { side }, r);
                if st(|s| s.two_cursors) {
                    // o mouse do outro PC vira um 2o cursor; o cursor daqui fica onde esta
                    ghost_release_all();
                    refresh_cursors();
                    st(|s| { s.pos2 = (x, y); s.ghost_on = true; });
                    println!("[2o cursor] o mouse do outro PC chegou aqui (cursor vermelho)");
                    move_overlay();
                } else {
                    let _ = SetCursorPos(x, y);
                }
            }
            Msg::Monitors(list) if mode == Mode::Link => {
                let n = list.len();
                st(|s| s.remote_mons = list.clone());
                println!("[monitores] o outro PC tem {n} monitor{}", if n == 1 { "" } else { "es" });
                println!("@remote_mons {}", mons_text(&list));
                // quem esperou a conexao decide a arrumacao inicial; quem conectou segue
                if !net::IS_CONNECTOR.load(Ordering::SeqCst) {
                    let (ox, oy) = st(|s| s.layout).unwrap_or_else(|| auto_layout(&own_monitors(), &list, side));
                    st(|s| s.layout = Some((ox, oy)));
                    net::send(&Msg::Layout(ox, oy));
                    println!("@layout {ox},{oy}");
                    describe_layout();
                }
            }
            Msg::Layout(x, y) if mode == Mode::Link => {
                // o outro PC diz onde ESTE PC fica nas coordenadas dele; aqui e o inverso
                st(|s| s.layout = Some((-x, -y)));
                println!("@layout {},{}", -x, -y);
                describe_layout();
            }
            Msg::EnterAt(x, y) if mode == Mode::Link => {
                if st(|s| s.ctl) == Ctl::Remote {
                    if net::IS_CONNECTOR.load(Ordering::SeqCst) {
                        println!("[controle] os dois PCs tentaram assumir juntos; este cedeu.");
                        leave_remote(None);
                    } else {
                        println!("[controle] os dois PCs tentaram assumir juntos; este continua no controle.");
                        net::send(&Msg::Release);
                        return;
                    }
                }
                st(|s| { s.ctl = Ctl::Controlled; s.armed = false; s.arm_from = None; });
                let (x, y) = clamp_own((x, y), (x, y));
                if st(|s| s.two_cursors) {
                    ghost_release_all();
                    refresh_cursors();
                    st(|s| { s.pos2 = (x, y); s.ghost_on = true; });
                    println!("[2o cursor] o mouse do outro PC chegou aqui (cursor vermelho)");
                    move_overlay();
                } else {
                    let _ = SetCursorPos(x, y);
                }
            }
            Msg::LeaveAt(x, y) if mode == Mode::Link => {
                if st(|s| s.ctl) == Ctl::Remote {
                    leave_remote(None);
                    let (x, y) = clamp_own((x, y), (x, y));
                    let _ = SetCursorPos(x, y);
                }
            }
            Msg::LeaveHome if mode == Mode::Link => {
                if st(|s| s.ctl) == Ctl::Remote {
                    leave_remote(None);
                    go_home();
                }
            }
            Msg::Leave(r) | Msg::LeaveFar(r) if mode == Mode::Link => {
                if st(|s| s.ctl) == Ctl::Remote {
                    leave_remote_at(Some(r), matches!(m, Msg::LeaveFar(_)));
                }
            }
            Msg::Release if mode == Mode::Link => {
                release_all_keys();
                end_ghost("o outro PC pegou o mouse de volta");
                // o outro PC mandou soltar: se este estava controlando, para; se estava
                // sendo controlado, volta ao normal
                if st(|s| s.ctl) == Ctl::Remote {
                    leave_remote(None);
                } else {
                    st(|s| if s.ctl == Ctl::Controlled { s.ctl = Ctl::Local });
                }
            }
            Msg::Move(dx, dy) if mode == Mode::Link && st(|s| s.ctl) == Ctl::Controlled => {
                st(|s| s.last_remote = std::time::Instant::now());
                let (dx, dy) = (dx as i32, dy as i32);
                let ghost = st(|s| s.ghost_on);
                let mut p = POINT::default();
                if ghost {
                    let g = st(|s| s.pos2);
                    p = POINT { x: g.0, y: g.1 };
                } else {
                    let _ = GetCursorPos(&mut p);
                }
                // fora dos monitores daqui: volta para o PC de origem, da a volta ou para na borda
                let target = match route_if_outside(p, dx, dy) {
                    Route::There(x, y) => {
                        println!("[monitores] o mouse do outro PC saiu daqui em {},{} indo {}: volta para la em {x},{y}", p.x, p.y, dir_name(dx, dy));
                        end_ghost("voltou para o outro PC");
                        release_all_keys();
                        st(|s| { s.ctl = Ctl::Local; s.armed = false; s.arm_from = None; });
                        net::send(&Msg::LeaveAt(x, y));
                        return;
                    }
                    Route::Here(x, y) => (x, y),
                    Route::Stay => clamp_own((p.x, p.y), (p.x + dx, p.y + dy)),
                };
                if ghost {
                    st(|s| s.pos2 = target);
                    move_overlay();
                    if st(|s| s.ghost_drag.is_some()) {
                        let g = st(|s| s.pos2);
                        let _ = SetCursorPos(g.0, g.1); // arrastando: o cursor real segue o vermelho
                    } else if let Some(h) = st(|s| s.direct_down) {
                        let g = st(|s| s.pos2);
                        post_mouse(h, WM_MOUSEMOVE, 1usize /* MK_LBUTTON */, g);
                    }
                } else {
                    let _ = SetCursorPos(target.0, target.1);
                }
            }
            Msg::Button(f, d) if mode == Mode::Link && st(|s| s.ctl) == Ctl::Controlled => {
                if st(|s| s.ghost_on) {
                    ghost_click(f as u32, d); // clique no ponto do 2o cursor
                } else {
                    send_buttons(f as u32, d);
                }
            }
            Msg::Key(vk, sc, fl) if mode == Mode::Link && st(|s| s.ctl) == Ctl::Controlled => {
                inject_key(vk, sc, fl);
            }
            Msg::FileBegin(id, files) if mode == Mode::Link => file_begin(id, files),
            Msg::FileData(id, idx, data) if mode == Mode::Link => file_data(id, idx, &data),
            Msg::FileEnd(id) if mode == Mode::Link => file_end(id),
            Msg::ClipImg(b) if mode == Mode::Link => {
                clipboard_set_image(&b);
            }
            Msg::Clip(t) if mode == Mode::Link => {
                clipboard_set(&t);
            }
            Msg::M2(f, dx, dy, d) if matches!(mode, Mode::Recv | Mode::Dual) => {
                apply_mouse2(dx as i32, dy as i32, f as u32, d, true);
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- hooks (so enquanto controla o outro PC)

unsafe fn install_hooks() {
    unsafe {
        let hi = HINSTANCE(HINST.load(Ordering::SeqCst) as *mut _);
        let mh = SetWindowsHookExW(WH_MOUSE_LL, Some(ms_proc), Some(hi), 0).ok();
        let kh = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_proc), Some(hi), 0).ok();
        st(|s| { s.mouse_hook = mh; s.kb_hook = kh; });
    }
}

unsafe fn remove_hooks() {
    unsafe {
        let (mh, kh) = st(|s| (s.mouse_hook.take(), s.kb_hook.take()));
        if let Some(h) = mh { let _ = UnhookWindowsHookEx(h); }
        if let Some(h) = kh { let _ = UnhookWindowsHookEx(h); }
    }
}

unsafe extern "system" fn dual_ms_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 && st(|s| s.steering) {
            let info = &*(l.0 as *const MSLLHOOKSTRUCT);
            if info.flags & 1 == 0 {
                return LRESULT(1); // mouse parado aqui enquanto a tecla esta segurada
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

unsafe extern "system" fn dual_kb_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
            if k.flags.0 & 0x10 == 0 {
                let (hold, connected, was) = st(|s| (s.hk[4].vk, s.connected, s.steering));
                if k.vkCode == hold {
                    let up = k.flags.0 & 0x80 != 0;
                    let now = !up && connected;
                    if now != was {
                        st(|s| s.steering = now);
                        if !now {
                            // solta o botao do cursor fantasma, senao ele fica preso apertado
                            net::send(&Msg::M2(RI_MOUSE_LEFT_BUTTON_UP as u16, 0, 0, 0));
                        }
                    }
                    return LRESULT(1); // a tecla de segurar nao chega nos programas
                }
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

unsafe extern "system" fn ms_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let info = &*(l.0 as *const MSLLHOOKSTRUCT);
            if info.flags & 1 == 0 || info.dwExtraInfo == TEST_PHYSICAL {
                return LRESULT(1); // engole mouse fisico enquanto controla o outro PC
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

unsafe extern "system" fn kb_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
            let fl = k.flags.0;
            if fl & 0x10 == 0 {
                let up = fl & 0x80 != 0;
                let ext = fl & 0x01 != 0;
                let vk = k.vkCode;
                // modificadores segurados agora (1 shift, 2 ctrl, 4 alt) e atalhos configurados
                let (mods_now, hk) = st(|s| {
                    match vk {
                        0x11 | 0xA2 | 0xA3 => s.mods.0 = !up,
                        0x12 | 0xA4 | 0xA5 => s.mods.1 = !up,
                        0x10 | 0xA0 | 0xA1 => s.mods.2 = !up,
                        _ => {}
                    }
                    ((s.mods.2 as u32) | ((s.mods.0 as u32) << 1) | ((s.mods.1 as u32) << 2), s.hk)
                });
                if !up {
                    let h = MSG_HWND.load(Ordering::SeqCst);
                    // voltar para este PC: o atalho configurado, o de alternar, ou o de emergencia
                    // fixo Ctrl+Alt+End (funciona mesmo que a configuracao esteja errada)
                    let back = (mods_now == 6 && vk == 0x23)
                        || (mods_now == hk[0].mods && same_key(vk, hk[0].vk))
                        || (mods_now == hk[1].mods && vk == hk[1].vk);
                    if back {
                        let _ = PostMessageW(Some(HWND(h as *mut _)), WM_FORCE_LOCAL, WPARAM(0), LPARAM(0));
                        return LRESULT(1);
                    }
                    if mods_now == hk[2].mods && vk == hk[2].vk {
                        let _ = PostMessageW(Some(HWND(h as *mut _)), WM_QUIT, WPARAM(0), LPARAM(0));
                        return LRESULT(1);
                    }
                }
                net::send(&Msg::Key(vk as u16, k.scanCode as u16, (ext as u8) | ((up as u8) << 1)));
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

// ---------------------------------------------------------------- injecao de entrada

unsafe fn inject_key(vk: u16, sc: u16, fl: u8) {
    unsafe {
        let ext = fl & 1 != 0;
        let up = fl & 2 != 0;
        st(|s| {
            let key = (vk, sc, ext as u8);
            if up {
                s.pressed.retain(|k| *k != key);
            } else if !s.pressed.contains(&key) {
                s.pressed.push(key);
            }
        });
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if ext { flags |= KEYEVENTF_EXTENDEDKEY; }
        if up { flags |= KEYEVENTF_KEYUP; }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: sc, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        };
        SendInput(&[input], size_of::<INPUT>() as i32);
    }
}

unsafe fn release_all_keys() {
    unsafe {
        let keys: Vec<_> = st(|s| std::mem::take(&mut s.pressed));
        for (vk, sc, ext) in keys {
            let mut flags = KEYEVENTF_KEYUP;
            if ext != 0 { flags |= KEYEVENTF_EXTENDEDKEY; }
            let input = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: sc, dwFlags: flags, time: 0, dwExtraInfo: 0 },
                },
            };
            SendInput(&[input], size_of::<INPUT>() as i32);
        }
    }
}

unsafe fn move_main(dx: i32, dy: i32) {
    unsafe {
        if dx == 0 && dy == 0 {
            return;
        }
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetCursorPos(p.x + dx, p.y + dy);
    }
}

unsafe fn send_buttons(flags: u32, data: u16) {
    unsafe {
        let mut evs: Vec<(MOUSE_EVENT_FLAGS, u32)> = Vec::new();
        if flags & RI_MOUSE_LEFT_BUTTON_DOWN != 0 { evs.push((MOUSEEVENTF_LEFTDOWN, 0)); }
        if flags & RI_MOUSE_LEFT_BUTTON_UP != 0 { evs.push((MOUSEEVENTF_LEFTUP, 0)); }
        if flags & RI_MOUSE_RIGHT_BUTTON_DOWN != 0 { evs.push((MOUSEEVENTF_RIGHTDOWN, 0)); }
        if flags & RI_MOUSE_RIGHT_BUTTON_UP != 0 { evs.push((MOUSEEVENTF_RIGHTUP, 0)); }
        if flags & RI_MOUSE_MIDDLE_BUTTON_DOWN != 0 { evs.push((MOUSEEVENTF_MIDDLEDOWN, 0)); }
        if flags & RI_MOUSE_MIDDLE_BUTTON_UP != 0 { evs.push((MOUSEEVENTF_MIDDLEUP, 0)); }
        if flags & RI_MOUSE_WHEEL != 0 { evs.push((MOUSEEVENTF_WHEEL, data as i16 as i32 as u32)); }
        if flags & RI_MOUSE_HWHEEL != 0 { evs.push((MOUSEEVENTF_HWHEEL, data as i16 as i32 as u32)); }
        for (f, d) in evs {
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: d, dwFlags: f, time: 0, dwExtraInfo: HORUS_INJECTED },
                },
            };
            SendInput(&[input], size_of::<INPUT>() as i32);
        }
    }
}

// ---------------------------------------------------------------- segundo mouse (toque sintetico)

/// Clique direito, botao do meio e rolagem do mouse 2: o toque sintetico so faz o
/// clique esquerdo, entao aqui o cursor real "visita" a posicao do mouse 2,
/// faz o evento e volta (tudo dentro da mesma mensagem, sem a mao do usuario).
unsafe fn teleport_event(pos: (i32, i32), flags: u32, data: u16) {
    unsafe {
        let mut old = POINT::default();
        let _ = GetCursorPos(&mut old);
        let _ = SetCursorPos(pos.0, pos.1);
        send_buttons(flags, data);
        let _ = SetCursorPos(old.x, old.y);
    }
}

unsafe fn apply_mouse2(dx: i32, dy: i32, flags: u32, data: u16, relative: bool) {
    unsafe {
        let other = flags
            & (RI_MOUSE_RIGHT_BUTTON_DOWN | RI_MOUSE_RIGHT_BUTTON_UP | RI_MOUSE_MIDDLE_BUTTON_DOWN
                | RI_MOUSE_MIDDLE_BUTTON_UP | RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL);
        if other != 0 {
            let pos = st(|s| s.pos2);
            teleport_event(pos, other, data);
        }
        if relative && (dx != 0 || dy != 0) {
            st(|s| {
                let (sw, sh) = s.screen;
                s.pos2.0 = (s.pos2.0 + dx).clamp(0, sw - 1);
                s.pos2.1 = (s.pos2.1 + dy).clamp(0, sh - 1);
            });
            move_overlay();
            if st(|s| s.touching) {
                inject_touch(POINTER_FLAG_UPDATE);
            }
        }
        if flags & RI_MOUSE_LEFT_BUTTON_DOWN != 0 {
            st(|s| s.touching = true);
            inject_touch(POINTER_FLAG_DOWN);
        }
        if flags & RI_MOUSE_LEFT_BUTTON_UP != 0 && st(|s| s.touching) {
            st(|s| s.touching = false);
            inject_touch(POINTER_FLAG_UP);
        }
    }
}

unsafe fn toggle_sending(hwnd: HWND) {
    unsafe {
        if st(|s| s.mode) == Mode::Dual {
            let on = st(|s| { s.sending = !s.sending; s.sending });
            if !on {
                net::send(&Msg::M2(RI_MOUSE_LEFT_BUTTON_UP as u16, 0, 0, 0));
            }
            println!("{}", if on { "Envio LIGADO: seu mouse aparece no outro PC." } else { "Envio DESLIGADO: seu mouse nao aparece mais no outro PC." });
            return;
        }
        if !st(|s| s.sending) {
            if reg_mouse(hwnd, 2).is_ok() {
                st(|s| s.sending = true);
                println!("Envio LIGADO: este mouse controla o outro PC (Ctrl+Alt+M desliga).");
            }
        } else {
            net::send(&Msg::M2(RI_MOUSE_LEFT_BUTTON_UP as u16, 0, 0, 0));
            let _ = reg_mouse(hwnd, 0);
            st(|s| s.sending = false);
            println!("Envio DESLIGADO: o mouse voltou a controlar este PC.");
        }
    }
}

/// Botoes do 2o cursor. O Windows so tem um cursor de verdade, entao enquanto algum botao do
/// vermelho estiver apertado o cursor real fica emprestado a ele (no ponto do vermelho, ate
/// soltar: assim segurar, arrastar e o menu do botao direito funcionam). O cursor daqui some e
/// no lugar dele aparece um desenho que continua andando com o seu mouse; ao soltar, o cursor
/// real volta para onde o desenho esta. So os cliques do seu mouse esperam o vermelho soltar.
unsafe fn ghost_buttons(flags: u32, data: u16) {
    unsafe {
        let downs = [(RI_MOUSE_LEFT_BUTTON_DOWN, 1u32), (RI_MOUSE_RIGHT_BUTTON_DOWN, 2), (RI_MOUSE_MIDDLE_BUTTON_DOWN, 4)];
        let ups = [(RI_MOUSE_LEFT_BUTTON_UP, 1u32), (RI_MOUSE_RIGHT_BUTTON_UP, 2), (RI_MOUSE_MIDDLE_BUTTON_UP, 4)];
        for (f, bit) in downs {
            if flags & f != 0 && st(|s| s.ghost_btns & bit == 0) {
                begin_hold();
                let pos = st(|s| { s.ghost_btns |= bit; s.pos2 });
                let _ = SetCursorPos(pos.0, pos.1);
                send_buttons(f, 0);
            }
        }
        let wheel = flags & (RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL);
        if wheel != 0 {
            if st(|s| s.ghost_drag.is_some()) {
                send_buttons(wheel, data);
            } else {
                teleport_event(st(|s| s.pos2), wheel, data);
            }
        }
        for (f, bit) in ups {
            if flags & f != 0 && st(|s| s.ghost_btns & bit != 0) {
                let pos = st(|s| { s.ghost_btns &= !bit; s.pos2 });
                let _ = SetCursorPos(pos.0, pos.1);
                send_buttons(f, 0);
            }
        }
        if st(|s| s.ghost_btns == 0) {
            end_hold();
        }
    }
}

/// Clique do vermelho. Se o seu mouse estiver com um botao apertado (arrastando, por exemplo),
/// o clique do vermelho fica guardado e acontece assim que voce soltar, no ponto onde ele foi feito.
unsafe fn ghost_click(flags: u32, data: u16) {
    unsafe {
        let mut flags = flags;
        // botao esquerdo direto na janela: os dois clicam ao mesmo tempo e o cursor daqui nem se mexe
        if let Some(h) = st(|s| s.direct_down) {
            if flags & RI_MOUSE_LEFT_BUTTON_UP != 0 {
                let g = st(|s| { s.direct_down = None; s.pos2 });
                post_mouse(h, WM_LBUTTONUP, 0, g);
                flags &= !RI_MOUSE_LEFT_BUTTON_UP;
            }
            flags &= !RI_MOUSE_LEFT_BUTTON_DOWN;
        } else if flags & RI_MOUSE_LEFT_BUTTON_DOWN != 0
            && st(|s| s.direct_click && s.ghost_drag.is_none() && s.red_queue.is_empty())
        {
            let g = st(|s| s.pos2);
            if let Some(h) = direct_target(g) {
                post_mouse(h, WM_MOUSEMOVE, 0, g);
                if post_mouse(h, WM_LBUTTONDOWN, 1usize /* MK_LBUTTON */, g) {
                    st(|s| s.direct_down = Some(h));
                    flags &= !RI_MOUSE_LEFT_BUTTON_DOWN;
                    if flags & RI_MOUSE_LEFT_BUTTON_UP != 0 {
                        st(|s| s.direct_down = None);
                        post_mouse(h, WM_LBUTTONUP, 0, g);
                        flags &= !RI_MOUSE_LEFT_BUTTON_UP;
                    }
                }
            }
        }
        if flags & BUTTON_MASK == 0 {
            return;
        }
        let busy = st(|s| !s.red_queue.is_empty())
            || (st(|s| s.ghost_drag.is_none()) && main_button_down() && flags & (RI_MOUSE_LEFT_BUTTON_DOWN | RI_MOUSE_RIGHT_BUTTON_DOWN | RI_MOUSE_MIDDLE_BUTTON_DOWN) != 0);
        if busy {
            let h = st(|s| { s.red_queue.push((flags, data, s.pos2)); s.hwnd });
            SetTimer(Some(h), 4, 10, None);
            return;
        }
        ghost_buttons(flags, data);
    }
}

/// Janela embaixo do ponto, se ela for de um tipo em que o clique direto funciona com certeza.
/// O Windows nao avisa se um clique mandado assim funcionou, entao so vai direto o que ja se sabe
/// que funciona; o resto (navegador, jogos, apps modernos) usa o clique normal.
unsafe fn direct_target(p: (i32, i32)) -> Option<HWND> {
    unsafe {
        let h = WindowFromPoint(POINT { x: p.0, y: p.1 });
        if h.is_invalid() || !IsWindowEnabled(h).as_bool() {
            return None;
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(h, &mut buf);
        let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        const SAFE: [&str; 12] = [
            "Button", "Edit", "ListBox", "ComboBox", "ComboLBox", "SysListView32", "SysTreeView32",
            "SysTabControl32", "msctls_trackbar32", "msctls_updown32", "SysLink", "ToolbarWindow32",
        ];
        let low = class.to_ascii_lowercase();
        let ok = SAFE.iter().any(|c| c.eq_ignore_ascii_case(&class))
            || low.starts_with("richedit")
            || ["windowsforms10.button.", "windowsforms10.edit.", "windowsforms10.listbox.", "windowsforms10.combobox."]
                .iter()
                .any(|c| low.starts_with(c));
        let first = st(|s| {
            if s.direct_seen.contains(&class) {
                false
            } else {
                s.direct_seen.push(class.clone());
                true
            }
        });
        if first {
            if ok {
                println!("[2o cursor] clique simultaneo em janelas do tipo {class}");
            } else {
                println!("[2o cursor] janelas do tipo {class} usam o clique normal (um espera o outro)");
            }
        }
        if !ok {
            return None;
        }
        // se o programa ja esta com um botao apertado (o seu mouse segurando nele), dois botoes ao
        // mesmo tempo no mesmo programa se atrapalham: ai o vermelho espera, como no clique normal
        let tid = GetWindowThreadProcessId(h, None);
        let mut gi = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        if GetGUIThreadInfo(tid, &mut gi).is_ok() && !gi.hwndCapture.is_invalid() {
            return None;
        }
        Some(h)
    }
}

/// Manda um evento de mouse para a janela, com o ponto em coordenadas dela.
unsafe fn post_mouse(h: HWND, msg: u32, wp: usize, p: (i32, i32)) -> bool {
    unsafe {
        let mut pt = POINT { x: p.0, y: p.1 };
        let _ = ScreenToClient(h, &mut pt);
        let lp = ((pt.y as u16 as u32) << 16 | pt.x as u16 as u32) as isize;
        PostMessageW(Some(h), msg, WPARAM(wp), LPARAM(lp)).is_ok()
    }
}

fn main_button_down() -> bool {
    unsafe { [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON].iter().any(|v| GetAsyncKeyState(v.0 as i32) as u16 & 0x8000 != 0) }
}

unsafe fn red_queue_tick(h: HWND) {
    unsafe {
        if main_button_down() && st(|s| s.ghost_on) {
            return; // o seu mouse ainda esta segurando
        }
        let _ = KillTimer(Some(h), 4);
        let queue = st(|s| std::mem::take(&mut s.red_queue));
        if !st(|s| s.ghost_on) {
            return;
        }
        let now = st(|s| s.pos2);
        for (f, d, pos) in queue {
            st(|s| s.pos2 = pos);
            ghost_buttons(f, d);
        }
        st(|s| s.pos2 = now);
        if st(|s| s.ghost_drag.is_some()) {
            let _ = SetCursorPos(now.0, now.1);
        }
    }
}

/// Empresta o cursor real ao vermelho (se ainda nao emprestado).
unsafe fn begin_hold() {
    unsafe {
        if st(|s| s.ghost_drag.is_some()) {
            return;
        }
        let mut old = POINT::default();
        let _ = GetCursorPos(&mut old);
        st(|s| s.ghost_drag = Some((old.x, old.y)));
        move_main_overlay();
        hide_cursor();
        let hi = HINSTANCE(HINST.load(Ordering::SeqCst) as *mut _);
        let h = SetWindowsHookExW(WH_MOUSE_LL, Some(hold_proc), Some(hi), 0).ok();
        st(|s| s.hold_hook = h);
    }
}

/// Devolve o cursor real para onde o seu mouse esta.
unsafe fn end_hold() {
    unsafe {
        let (home, hook, mo) = st(|s| (s.ghost_drag.take(), s.hold_hook.take(), s.main_ov));
        if let Some(h) = hook {
            let _ = UnhookWindowsHookEx(h);
        }
        if let Some((x, y)) = home {
            for (m, (qx, qy), d) in st(|s| std::mem::take(&mut s.main_queue)) {
                let f = match m {
                    0x201 => MOUSEEVENTF_LEFTDOWN, 0x202 => MOUSEEVENTF_LEFTUP,
                    0x204 => MOUSEEVENTF_RIGHTDOWN, 0x205 => MOUSEEVENTF_RIGHTUP,
                    0x207 => MOUSEEVENTF_MIDDLEDOWN, 0x208 => MOUSEEVENTF_MIDDLEUP,
                    0x20A => MOUSEEVENTF_WHEEL, 0x20E => MOUSEEVENTF_HWHEEL,
                    0x20B => MOUSEEVENTF_XDOWN, 0x20C => MOUSEEVENTF_XUP,
                    _ => continue,
                };
                let data = if matches!(m, 0x20A | 0x20E) { d as u16 as i16 as i32 as u32 } else { d };
                let _ = SetCursorPos(qx, qy);
                let input = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: data, dwFlags: f, time: 0, dwExtraInfo: HORUS_INJECTED } },
                };
                SendInput(&[input], size_of::<INPUT>() as i32);
            }
            let _ = SetCursorPos(x, y);
            let _ = ShowWindow(mo, SW_HIDE);
            if st(|s| s.ctl) != Ctl::Remote {
                show_cursor();
            }
        }
    }
}

/// Solta todos os botoes do vermelho (ele saiu da tela, ou entrou de novo).
unsafe fn ghost_release_all() {
    unsafe {
        let btns = st(|s| s.ghost_btns);
        if btns != 0 {
            let mut f = 0;
            if btns & 1 != 0 { f |= RI_MOUSE_LEFT_BUTTON_UP; }
            if btns & 2 != 0 { f |= RI_MOUSE_RIGHT_BUTTON_UP; }
            if btns & 4 != 0 { f |= RI_MOUSE_MIDDLE_BUTTON_UP; }
            ghost_buttons(f, 0);
        }
        end_hold();
    }
}

unsafe fn move_main_overlay() {
    unsafe {
        let (mo, home) = st(|s| (s.main_ov, s.ghost_drag));
        if let Some((x, y)) = home {
            let hot = st(|s| s.cur_hot);
            let _ = SetWindowPos(mo, Some(HWND_TOPMOST), x - hot.0, y - hot.1, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

/// Enquanto o cursor real esta com o vermelho: o seu mouse move o desenho do seu cursor
/// (nao o real), e os cliques dele esperam o vermelho soltar.
unsafe extern "system" fn hold_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if code >= 0 {
            let info = &*(l.0 as *const MSLLHOOKSTRUCT);
            if info.flags & 1 == 0 || info.dwExtraInfo == TEST_LOCAL {
                if w.0 as u32 == WM_MOUSEMOVE {
                    let mut cur = POINT::default();
                    let _ = GetCursorPos(&mut cur);
                    let (dx, dy) = (info.pt.x - cur.x, info.pt.y - cur.y);
                    if let Some(h) = st(|s| s.ghost_drag) {
                        let c = clamp_own(h, (h.0 + dx, h.1 + dy));
                        st(|s| s.ghost_drag = Some(c));
                        move_main_overlay();
                    }
                } else if let Some(h) = st(|s| s.ghost_drag) {
                    // clique do seu mouse: fica guardado e acontece quando o vermelho soltar
                    let m = w.0 as u32;
                    if matches!(m, 0x201..=0x20E) {
                        st(|s| s.main_queue.push((m, h, info.mouseData >> 16)));
                    }
                }
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, w, l)
    }
}

/// Tira o 2o cursor do outro PC da tela (solta o botao se estava apertado) e diz o motivo no registro.
unsafe fn end_ghost(why: &str) {
    unsafe {
        let (on, ov) = st(|s| (s.ghost_on, s.overlay));
        if !on {
            return;
        }
        st(|s| s.red_queue.clear());
        if let Some(h) = st(|s| s.direct_down.take()) {
            let g = st(|s| s.pos2);
            post_mouse(h, WM_LBUTTONUP, 0, g);
        }
        ghost_release_all();
        st(|s| s.ghost_on = false);
        let _ = ShowWindow(ov, SW_HIDE);
        println!("[2o cursor] saiu da tela: {why}");
    }
}

/// Copia a seta do Windows (o esquema e o tamanho escolhidos pelo usuario) para os dois desenhos:
/// o do cursor daqui fica igual a ela, e o do 2o cursor fica com o mesmo formato, so que vermelho.
unsafe fn paint_cursors(red: HWND, main: HWND) -> bool {
    unsafe {
        let Some((w, h, hot, px)) = capture_arrow() else { return false };
        // o vermelho tem o mesmo formato; a cor vai no miolo da seta: num esquema claro (seta
        // branca) o claro vira vermelho, num escuro (seta preta, como o Modest Dark) o escuro vira
        let opaque: Vec<&[u8]> = px.chunks(4).filter(|p| p[3] > 200).collect();
        let avg = opaque.iter().map(|p| (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3).sum::<u32>() / opaque.len().max(1) as u32;
        let dark = avg < 110;
        let tint = [60.0f32, 50.0, 235.0]; // BGR
        let tinted: Vec<u8> = px
            .chunks(4)
            .flat_map(|p| {
                let a = p[3] as f32;
                if a == 0.0 {
                    return [0, 0, 0, 0];
                }
                let c = [p[0] as f32 * 255.0 / a, p[1] as f32 * 255.0 / a, p[2] as f32 * 255.0 / a];
                let t = (c[0] + c[1] + c[2]) / (3.0 * 255.0);
                let k = if dark { 1.0 - t } else { t }; // quanto deste pixel e miolo
                let mix = |i: usize| ((tint[i] * (if dark { 1.0 } else { t }) * k + c[i] * (1.0 - k)) * a / 255.0).min(255.0) as u8;
                [mix(0), mix(1), mix(2), p[3]]
            })
            .collect();
        let ok = put_layered(red, w, h, &tinted) && put_layered(main, w, h, &px);
        if ok {
            st(|s| s.cur_hot = hot);
        }
        ok
    }
}

unsafe fn refresh_cursors() {
    unsafe {
        if CURSOR_HIDDEN.load(Ordering::SeqCst) {
            return; // as setas do sistema estao trocadas pela transparente agora
        }
        let (red, main) = st(|s| (s.overlay, s.main_ov));
        let _ = paint_cursors(red, main);
    }
}

/// Seta normal do Windows como pixels BGRA pre-multiplicados: desenha em fundo preto e em
/// fundo branco e tira a transparencia da diferenca (funciona com qualquer tipo de cursor).
unsafe fn capture_arrow() -> Option<(i32, i32, (i32, i32), Vec<u8>)> {
    unsafe {
        let cur = LoadCursorW(None, IDC_ARROW).ok()?;
        let icon = HICON(cur.0);
        let mut ii = ICONINFO::default();
        GetIconInfo(icon, &mut ii).ok()?;
        let color = !ii.hbmColor.is_invalid();
        let mut bm = BITMAP::default();
        let src = if color { ii.hbmColor } else { ii.hbmMask };
        GetObjectW(src.into(), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as _));
        if !ii.hbmColor.is_invalid() { let _ = DeleteObject(ii.hbmColor.into()); }
        if !ii.hbmMask.is_invalid() { let _ = DeleteObject(ii.hbmMask.into()); }
        let (w, h) = (bm.bmWidth, if color { bm.bmHeight } else { bm.bmHeight / 2 });
        if w <= 0 || h <= 0 || w > 256 || h > 256 {
            return None;
        }
        let render = |bg: u8| -> Option<Vec<u8>> {
            let (dc, bmp, bits) = new_dib(w, h)?;
            std::ptr::write_bytes(bits, bg, (w * h * 4) as usize);
            let ok = DrawIconEx(dc, 0, 0, icon, w, h, 0, None, DI_NORMAL).is_ok();
            let _ = GdiFlush();
            let out = std::slice::from_raw_parts(bits, (w * h * 4) as usize).to_vec();
            let _ = DeleteDC(dc);
            let _ = DeleteObject(bmp.into());
            ok.then_some(out)
        };
        let black = render(0)?;
        let white = render(255)?;
        let mut px = vec![0u8; black.len()];
        for i in (0..px.len()).step_by(4) {
            let diff = (0..3).map(|c| white[i + c] as i32 - black[i + c] as i32).sum::<i32>() / 3;
            let a = (255 - diff).clamp(0, 255) as u8;
            px[i] = black[i].min(a);
            px[i + 1] = black[i + 1].min(a);
            px[i + 2] = black[i + 2].min(a);
            px[i + 3] = a;
        }
        if px.chunks(4).all(|p| p[3] == 0) {
            return None; // seta vazia (por exemplo, trocada pela transparente)
        }
        Some((w, h, (ii.xHotspot as i32, ii.yHotspot as i32), px))
    }
}

/// DIB de 32 bits de cima para baixo, ja selecionado num DC proprio.
unsafe fn new_dib(w: i32, h: i32) -> Option<(HDC, HBITMAP, *mut u8)> {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        SelectObject(dc, bmp.into());
        Some((dc, bmp, bits as *mut u8))
    }
}

/// Poe os pixels (BGRA pre-multiplicados) na janela transparente, com transparencia suave.
unsafe fn put_layered(hwnd: HWND, w: i32, h: i32, px: &[u8]) -> bool {
    unsafe {
        let Some((dc, bmp, bits)) = new_dib(w, h) else { return false };
        std::ptr::copy_nonoverlapping(px.as_ptr(), bits, px.len());
        let size = SIZE { cx: w, cy: h };
        let zero = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        let ok = UpdateLayeredWindow(hwnd, None, None, Some(&size), Some(dc), Some(&zero), COLORREF(0), Some(&blend), ULW_ALPHA).is_ok();
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bmp.into());
        ok
    }
}

unsafe fn move_overlay() {
    unsafe {
        let (ov, p) = st(|s| (s.overlay, s.pos2));
        let hot = st(|s| s.cur_hot);
        let _ = SetWindowPos(ov, Some(HWND_TOPMOST), p.0 - hot.0, p.1 - hot.1, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
    }
}

unsafe fn inject_touch(phase: POINTER_FLAGS) {
    unsafe {
        let (ok, pos) = st(|s| (s.touch_ok, s.pos2));
        if !ok {
            return;
        }
        let mut c = POINTER_TOUCH_INFO::default();
        c.pointerInfo.pointerType = PT_TOUCH;
        c.pointerInfo.pointerId = 1;
        c.pointerInfo.ptPixelLocation = POINT { x: pos.0, y: pos.1 };
        c.pointerInfo.pointerFlags = if phase == POINTER_FLAG_UP {
            POINTER_FLAG_UP
        } else {
            phase | POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT
        };
        c.touchFlags = TOUCH_FLAG_NONE;
        c.touchMask = TOUCH_MASK_CONTACTAREA | TOUCH_MASK_ORIENTATION | TOUCH_MASK_PRESSURE;
        c.rcContact = RECT { left: pos.0 - 2, top: pos.1 - 2, right: pos.0 + 2, bottom: pos.1 + 2 };
        c.orientation = 90;
        c.pressure = 32000;
        let _ = InjectTouchInput(&[c]);
    }
}

// ---------------------------------------------------------------- area de transferencia

unsafe fn clipboard_tick(hwnd: HWND) {
    unsafe {
        if st(|s| s.mode) != Mode::Link || !st(|s| s.connected) {
            return;
        }
        let seq = GetClipboardSequenceNumber();
        if seq == st(|s| s.last_seq) {
            return;
        }
        st(|s| s.last_seq = seq);
        match clipboard_get(hwnd) {
            Some(Clip::Text(t)) if !t.is_empty() && t.len() < 500_000 => net::send(&Msg::Clip(t)),
            Some(Clip::Image(b)) if !b.is_empty() && b.len() <= MAX_IMAGE => net::send(&Msg::ClipImg(b)),
            Some(Clip::Files(p)) if !p.is_empty() => send_files(p),
            _ => {}
        }
    }
}

/// maior imagem sincronizada (DIB sem compressao: uma tela cheia passa de 8 MiB)
const MAX_IMAGE: usize = 24 << 20;

enum Clip {
    Text(String),
    Image(Vec<u8>),
    Files(Vec<String>),
}

/// Gerenciadores de senha e outras fontes privadas pedem que ninguem copie o conteudo.
unsafe fn clipboard_is_private() -> bool {
    unsafe {
        for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")] {
            let f = RegisterClipboardFormatW(name);
            if f != 0 && IsClipboardFormatAvailable(f).is_ok() {
                return true;
            }
        }
        let f = RegisterClipboardFormatW(w!("CanIncludeInClipboardHistory"));
        if f != 0 && IsClipboardFormatAvailable(f).is_ok() {
            if let Ok(h) = GetClipboardData(f) {
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const i32;
                let zero = !p.is_null() && GlobalSize(g) >= 4 && *p == 0;
                let _ = GlobalUnlock(g);
                if zero {
                    return true;
                }
            }
        }
        false
    }
}

unsafe fn clipboard_get(hwnd: HWND) -> Option<Clip> {
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return None;
        }
        let mut out = None;
        if !clipboard_is_private() {
            if let Ok(h) = GetClipboardData(15) {
                // CF_HDROP: arquivos copiados no Explorer
                let hd = windows::Win32::UI::Shell::HDROP(h.0);
                let count = windows::Win32::UI::Shell::DragQueryFileW(hd, u32::MAX, None);
                let mut paths = Vec::new();
                for i in 0..count.min(500) {
                    let len = windows::Win32::UI::Shell::DragQueryFileW(hd, i, None) as usize;
                    let mut buf = vec![0u16; len + 1];
                    windows::Win32::UI::Shell::DragQueryFileW(hd, i, Some(&mut buf));
                    paths.push(String::from_utf16_lossy(&buf[..len]));
                }
                out = Some(Clip::Files(paths));
            } else if let Ok(h) = GetClipboardData(13) {
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u16;
                if !p.is_null() {
                    let mut n = 0usize;
                    while *p.add(n) != 0 && n < 400_000 {
                        n += 1;
                    }
                    out = Some(Clip::Text(String::from_utf16_lossy(std::slice::from_raw_parts(p, n))));
                    let _ = GlobalUnlock(g);
                }
            } else if let Ok(h) = GetClipboardData(8) {
                // CF_DIB: imagem copiada
                let g = HGLOBAL(h.0);
                let size = GlobalSize(g);
                let p = GlobalLock(g) as *const u8;
                if !p.is_null() && size > 0 && size <= MAX_IMAGE {
                    out = Some(Clip::Image(std::slice::from_raw_parts(p, size).to_vec()));
                }
                let _ = GlobalUnlock(g);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

unsafe fn clipboard_set_image(dib: &[u8]) {
    unsafe {
        let hwnd = st(|s| s.hwnd);
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, dib.len()) {
            let p = GlobalLock(g) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(dib.as_ptr(), p, dib.len());
                let _ = GlobalUnlock(g);
                let _ = EmptyClipboard();
                let _ = SetClipboardData(8, Some(HANDLE(g.0)));
            }
        }
        let _ = CloseClipboard();
        st(|s| s.last_seq = GetClipboardSequenceNumber());
    }
}

unsafe fn clipboard_set(text: &str) {
    unsafe {
        let hwnd = st(|s| s.hwnd);
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * 2;
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let p = GlobalLock(g) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(g);
                let _ = EmptyClipboard();
                let _ = SetClipboardData(13, Some(HANDLE(g.0)));
            }
        }
        let _ = CloseClipboard();
        // nao reenviar o que acabamos de receber
        st(|s| s.last_seq = GetClipboardSequenceNumber());
    }
}


// ---------------------------------------------------------------- arquivos na area de transferencia

/// Limite do que se copia pela rede: a copia e feita inteira assim que voce da Ctrl+C.
const MAX_FILES_TOTAL: u64 = 256 << 20;
const MAX_FILE_COUNT: usize = 5000;
const CHUNK: usize = 128 << 10;

struct Incoming {
    id: u32,
    dir: std::path::PathBuf,
    files: Vec<(String, u64)>,
    cur: Option<(u32, std::fs::File)>,
    got: u64,
    total: u64,
}

fn walk(rel: String, path: &std::path::Path, out: &mut Vec<(String, std::path::PathBuf, u64)>, total: &mut u64) -> bool {
    let Ok(md) = std::fs::metadata(path) else { return true };
    if md.is_dir() {
        let Ok(rd) = std::fs::read_dir(path) else { return true };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !walk(format!("{rel}\\{name}"), &e.path(), out, total) {
                return false;
            }
        }
        true
    } else {
        *total += md.len();
        out.push((rel, path.to_path_buf(), md.len()));
        out.len() <= MAX_FILE_COUNT && *total <= MAX_FILES_TOTAL
    }
}

/// Manda os arquivos copiados para o outro PC (em outra thread, aos pedacos, sem travar o mouse).
fn send_files(paths: Vec<String>) {
    std::thread::spawn(move || {
        let mut list = Vec::new();
        let mut total = 0u64;
        for p in &paths {
            let path = std::path::Path::new(p);
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
            if !walk(name, path, &mut list, &mut total) {
                println!("[clip] Arquivos grandes demais para copiar pela rede (limite {} MB ou {} arquivos).", MAX_FILES_TOTAL >> 20, MAX_FILE_COUNT);
                return;
            }
        }
        if list.is_empty() {
            return;
        }
        let id = (now_ms() & 0xFFFF_FFFF) as u32;
        let conn = net::conn_id();
        println!("[clip] Enviando {} arquivo(s), {:.1} MB...", list.len(), total as f64 / 1_048_576.0);
        net::send(&Msg::FileBegin(id, list.iter().map(|(r, _, s)| (r.clone(), *s)).collect()));
        use std::io::Read;
        let mut buf = vec![0u8; CHUNK];
        for (i, (_, path, _)) in list.iter().enumerate() {
            let Ok(mut f) = std::fs::File::open(path) else {
                println!("[clip] Nao consegui ler {} (em uso?). Copia cancelada.", path.display());
                return;
            };
            loop {
                // controle de fluxo: nao enche a fila de envio (o mouse passa pela mesma fila)
                while net::pending_bytes() > (2 << 20) {
                    if net::conn_id() != conn || !net::is_connected() {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                let n = f.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                net::send(&Msg::FileData(id, i as u32, buf[..n].to_vec()));
            }
        }
        net::send(&Msg::FileEnd(id));
    });
}

fn safe_rel(p: &str) -> bool {
    !p.is_empty()
        && p.split(['\\', '/']).all(|c| !c.is_empty() && c != "." && c != ".." && !c.contains(':'))
}

fn file_begin(id: u32, files: Vec<(String, u64)>) {
    let total: u64 = files.iter().map(|f| f.1).sum();
    if files.is_empty() || files.len() > MAX_FILE_COUNT || total > MAX_FILES_TOTAL || !files.iter().all(|f| safe_rel(&f.0)) {
        println!("[clip] Arquivos recebidos recusados (caminho invalido ou grandes demais).");
        return;
    }
    // pasta so nossa, no temporario; a copia anterior e apagada
    let root = std::env::temp_dir().join("horus-clip");
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join(id.to_string());
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (rel, size) in &files {
        if *size == 0 {
            let p = dir.join(rel);
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = std::fs::File::create(p);
        }
    }
    println!("[clip] Recebendo {} arquivo(s), {:.1} MB...", files.len(), total as f64 / 1_048_576.0);
    st(|s| s.incoming = Some(Incoming { id, dir, files, cur: None, got: 0, total }));
}

fn file_data(id: u32, idx: u32, data: &[u8]) {
    use std::io::Write;
    st(|s| {
        let Some(inc) = s.incoming.as_mut().filter(|i| i.id == id) else { return };
        let Some((rel, _)) = inc.files.get(idx as usize) else { return };
        inc.got += data.len() as u64;
        if inc.got > inc.total {
            s.incoming = None; // mandou mais do que anunciou
            return;
        }
        if inc.cur.as_ref().map(|c| c.0) != Some(idx) {
            let p = inc.dir.join(rel);
            if let Some(d) = p.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            match std::fs::File::create(&p) {
                Ok(f) => inc.cur = Some((idx, f)),
                Err(_) => {
                    s.incoming = None;
                    return;
                }
            }
        }
        if let Some((_, f)) = inc.cur.as_mut() {
            let _ = f.write_all(data);
        }
    });
}

fn file_end(id: u32) {
    let Some(inc) = st(|s| s.incoming.take()).filter(|i| i.id == id) else { return };
    drop(inc.cur);
    let mut tops: Vec<std::path::PathBuf> = Vec::new();
    for (rel, _) in &inc.files {
        let first = rel.split(['\\', '/']).next().unwrap_or(rel);
        let p = inc.dir.join(first);
        if !tops.contains(&p) {
            tops.push(p);
        }
    }
    unsafe { clipboard_set_files(&tops) };
    println!("[clip] {} item(ns) na area de transferencia: use Ctrl+V.", tops.len());
}

unsafe fn clipboard_set_files(paths: &[std::path::PathBuf]) {
    unsafe {
        let hwnd = st(|s| s.hwnd);
        // DROPFILES: pFiles = 20, pt = (0,0), fNC = 0, fWide = 1; depois os caminhos UTF-16 separados por 0 e um 0 final
        let mut buf: Vec<u8> = Vec::new();
        for v in [20i32, 0, 0, 0, 1] {
            buf.extend(v.to_le_bytes());
        }
        for p in paths {
            for u in p.to_string_lossy().encode_utf16().chain(std::iter::once(0)) {
                buf.extend(u.to_le_bytes());
            }
        }
        buf.extend([0u8, 0]);
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, buf.len()) {
            let p = GlobalLock(g) as *mut u8;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(buf.as_ptr(), p, buf.len());
                let _ = GlobalUnlock(g);
                let _ = EmptyClipboard();
                let _ = SetClipboardData(15, Some(HANDLE(g.0)));
            }
        }
        let _ = CloseClipboard();
        st(|s| s.last_seq = GetClipboardSequenceNumber());
    }
}
