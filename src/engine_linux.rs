// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Motor do Linux (testado para o Zorin OS / Ubuntu, X11 e Wayland): este PC RECEBE o mouse e o
// teclado do PC com Windows (modo vai e volta) e troca a area de transferencia nos dois sentidos.
//
// - Mouse e teclado entram pelo kernel (/dev/uinput): funciona no Wayland, onde programas comuns
//   nao podem mexer no cursor. O mouse e um dispositivo de posicao absoluta: o Horus sabe sempre
//   onde o cursor esta (o Wayland nao deixa perguntar) e devolve o controle ao passar da borda.
// - Area de transferencia pelo X11 (no Wayland, pelo XWayland, que o GNOME sincroniza).
//
//   horus-control link <porta> <senha|-> <left|right|top|bottom> [ip]

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::geom::*;
pub use crate::keys::{hk_name, Hk, DEFAULT_HK};
use crate::net;
use crate::net::Msg;

// ---------------------------------------------------------------- uinput (kernel)

mod uinput {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    pub const EV_SYN: u16 = 0;
    pub const EV_KEY: u16 = 1;
    pub const EV_REL: u16 = 2;
    pub const EV_ABS: u16 = 3;
    pub const REL_HWHEEL: u16 = 6;
    pub const REL_WHEEL: u16 = 8;
    pub const REL_WHEEL_HI_RES: u16 = 11;
    pub const REL_HWHEEL_HI_RES: u16 = 12;
    pub const ABS_X: u16 = 0;
    pub const ABS_Y: u16 = 1;
    pub const ABS_MAX: i32 = 65535;

    const UI_DEV_CREATE: libc::c_ulong = 0x5501;
    const UI_DEV_DESTROY: libc::c_ulong = 0x5502;
    const UI_DEV_SETUP: libc::c_ulong = 0x405C_5503;
    const UI_ABS_SETUP: libc::c_ulong = 0x401C_5504;
    const UI_SET_EVBIT: libc::c_ulong = 0x4004_5564;
    const UI_SET_KEYBIT: libc::c_ulong = 0x4004_5565;
    const UI_SET_RELBIT: libc::c_ulong = 0x4004_5566;
    const UI_SET_ABSBIT: libc::c_ulong = 0x4004_5567;

    #[repr(C)]
    struct InputId { bustype: u16, vendor: u16, product: u16, version: u16 }
    #[repr(C)]
    struct Setup { id: InputId, name: [u8; 80], ff_effects_max: u32 }
    #[repr(C)]
    struct AbsInfo { value: i32, minimum: i32, maximum: i32, fuzz: i32, flat: i32, resolution: i32 }
    #[repr(C)]
    struct AbsSetup { code: u16, info: AbsInfo }
    #[repr(C)]
    struct Event { sec: libc::time_t, usec: libc::suseconds_t, kind: u16, code: u16, value: i32 }

    pub struct Dev(OwnedFd);

    fn ctl(fd: i32, req: libc::c_ulong, arg: libc::c_ulong) -> std::io::Result<()> {
        if unsafe { libc::ioctl(fd, req as _, arg) } < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    pub fn open() -> std::io::Result<OwnedFd> {
        let fd = unsafe { libc::open(c"/dev/uinput".as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    impl Dev {
        /// keys: teclas/botoes; rel: eixos relativos; abs: eixos absolutos (0..ABS_MAX)
        pub fn new(name: &str, product: u16, keys: &[u16], rel: &[u16], abs: &[u16]) -> std::io::Result<Dev> {
            let fd = open()?;
            let f = fd.as_raw_fd();
            if !keys.is_empty() {
                ctl(f, UI_SET_EVBIT, EV_KEY as _)?;
                for k in keys {
                    ctl(f, UI_SET_KEYBIT, *k as _)?;
                }
            }
            if !rel.is_empty() {
                ctl(f, UI_SET_EVBIT, EV_REL as _)?;
                for r in rel {
                    ctl(f, UI_SET_RELBIT, *r as _)?;
                }
            }
            if !abs.is_empty() {
                ctl(f, UI_SET_EVBIT, EV_ABS as _)?;
                for a in abs {
                    ctl(f, UI_SET_ABSBIT, *a as _)?;
                    let s = AbsSetup { code: *a, info: AbsInfo { value: 0, minimum: 0, maximum: ABS_MAX, fuzz: 0, flat: 0, resolution: 0 } };
                    ctl(f, UI_ABS_SETUP, &s as *const _ as _)?;
                }
            }
            let mut setup = Setup { id: InputId { bustype: 0x06, vendor: 0x484F, product, version: 1 }, name: [0; 80], ff_effects_max: 0 };
            for (d, s) in setup.name.iter_mut().zip(name.bytes().take(79)) {
                *d = s;
            }
            ctl(f, UI_DEV_SETUP, &setup as *const _ as _)?;
            ctl(f, UI_DEV_CREATE, 0)?;
            Ok(Dev(fd))
        }

        pub fn emit(&self, list: &[(u16, u16, i32)]) {
            let mut buf: Vec<Event> = list.iter().map(|&(kind, code, value)| Event { sec: 0, usec: 0, kind, code, value }).collect();
            buf.push(Event { sec: 0, usec: 0, kind: EV_SYN, code: 0, value: 0 });
            let bytes = std::mem::size_of_val(buf.as_slice());
            unsafe {
                libc::write(self.0.as_raw_fd(), buf.as_ptr() as *const _, bytes);
            }
        }
    }

    impl Drop for Dev {
        fn drop(&mut self) {
            let _ = ctl(self.0.as_raw_fd(), UI_DEV_DESTROY, 0);
        }
    }
}

/// O /dev/uinput pode ser usado por este usuario? (a interface mostra isso no topo)
pub fn input_ok() -> bool {
    uinput::open().is_ok()
}

// ---------------------------------------------------------------- estado

#[derive(Clone, Copy, PartialEq)]
enum Ctl { Local, Controlled }

struct State {
    side: Side,
    ctl: Ctl,
    connected: bool,
    pos: (i32, i32),
    own: Vec<[i32; 4]>,
    remote_mons: Vec<[i32; 4]>,
    layout: Option<(i32, i32)>,
    layout_rev: u32,
    cfg_stamp: Option<std::time::SystemTime>,
    keys: Vec<u16>,   // teclas apertadas agora (codigos do Linux)
    buttons: u32,     // botoes apertados agora (bit = botao)
    wheel: (i32, i32), // resto da rodinha (unidades de 1/120 de clique)
    files_warned: bool,
    locked: bool, // borda travada (atalho no Windows)
}

static ST: Mutex<Option<State>> = Mutex::new(None);
static KB: Mutex<Option<uinput::Dev>> = Mutex::new(None);
static MOUSE: Mutex<Option<uinput::Dev>> = Mutex::new(None);
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn st<R>(f: impl FnOnce(&mut State) -> R) -> R {
    f(ST.lock().unwrap().as_mut().expect("estado do motor"))
}

fn wake() {
    *WAKE.0.lock().unwrap() = true;
    WAKE.1.notify_one();
}

/// No Linux o cursor nao some (o mouse do outro PC usa o proprio cursor daqui).
pub fn show_cursor() {}

fn config_file() -> std::path::PathBuf {
    crate::ui::config_path()
}

/// Monitores deste PC: a interface os descobre (GTK) e passa ao motor por HORUS_MONITORS.
pub fn own_monitors() -> Vec<[i32; 4]> {
    let v = std::env::var("HORUS_MONITORS").map(|s| parse_mons(&s)).unwrap_or_default();
    if v.is_empty() { vec![[0, 0, 1920, 1080]] } else { v }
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

fn side_name(id: u8) -> &'static str {
    match id { 0 => "a esquerda", 1 => "a direita", 2 => "em cima", _ => "embaixo" }
}

fn dir_name(dx: i32, dy: i32) -> &'static str {
    if dx.abs() >= dy.abs() { if dx > 0 { "para a direita" } else { "para a esquerda" } } else if dy > 0 { "para baixo" } else { "para cima" }
}

// ---------------------------------------------------------------- monitores

fn own_rects() -> Vec<Rc> {
    st(|s| s.own.iter().map(|m| Rc::of(*m)).collect())
}

fn remote_rects() -> Vec<Rc> {
    let (own, mons, layout, side) = st(|s| (s.own.clone(), s.remote_mons.clone(), s.layout, s.side));
    let mons = if mons.is_empty() { vec![[0, 0, 1920, 1080]] } else { mons };
    let (ox, oy) = layout.unwrap_or_else(|| auto_layout(&own, &mons, side));
    mons.iter().map(|m| Rc::of([m[0] + ox, m[1] + oy, m[2], m[3]])).collect()
}

fn route(p: (i32, i32), dx: i32, dy: i32) -> Route {
    let own = own_rects();
    let q = (p.0 + dx, p.1 + dy);
    if own.iter().any(|r| r.has(q.0, q.1)) {
        return Route::Stay;
    }
    let remote = remote_rects();
    let (own_m, mons, layout, side) = st(|s| (s.own.clone(), s.remote_mons.clone(), s.layout, s.side));
    let off = layout.unwrap_or_else(|| if mons.is_empty() { (remote[0].l, remote[0].t) } else { auto_layout(&own_m, &mons, side) });
    route_in(&own, &remote, off, p, dx, dy)
}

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

fn entry_point(side: Side, ratio: u16) -> (i32, i32) {
    let b = bbox(&st(|s| s.own.clone()));
    let f = ratio as f32 / 65535.0;
    let inset = 6;
    match side {
        Side::Left => (b.l + inset, b.t + (f * (b.b - b.t - 1) as f32) as i32),
        Side::Right => (b.r - 1 - inset, b.t + (f * (b.b - b.t - 1) as f32) as i32),
        Side::Top => (b.l + (f * (b.r - b.l - 1) as f32) as i32, b.t + inset),
        Side::Bottom => (b.l + (f * (b.r - b.l - 1) as f32) as i32, b.b - 1 - inset),
    }
}

fn describe_layout() {
    let own = st(|s| s.own.clone());
    let remote = remote_rects();
    let a = bbox(&own);
    let b = bbox(&remote.iter().map(|r| [r.l, r.t, r.r - r.l, r.b - r.t]).collect::<Vec<_>>());
    let dx = (b.l + b.r) - (a.l + a.r);
    let dy = (b.t + b.b) - (a.t + a.b);
    let lado = if dx.abs() >= dy.abs() { if dx > 0 { "a direita" } else { "a esquerda" } } else if dy > 0 { "embaixo" } else { "em cima" };
    println!("[monitores] o outro PC fica {lado} deste (bloco em {},{} ate {},{})", b.l, b.t, b.r, b.b);
}

/// Mesma regra do Windows: so vale a arrumacao nova se o usuario mexeu (layout_rev mudou).
fn reload_layout(first: bool) {
    let stamp = std::fs::metadata(config_file()).and_then(|m| m.modified()).ok();
    if !first && stamp == st(|s| s.cfg_stamp) {
        return;
    }
    let Ok(txt) = std::fs::read_to_string(config_file()) else { return };
    if !txt.contains("hk_hold=") {
        return; // arquivo sendo gravado agora
    }
    let (mut mons, mut layout, mut rev) = (Vec::new(), None, 0);
    for line in txt.lines() {
        if let Some(v) = line.strip_prefix("layout_rev=") {
            rev = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("remote_mons=") {
            mons = parse_mons(v);
        } else if let Some(v) = line.strip_prefix("layout=") {
            let n: Vec<i32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            if n.len() == 2 {
                layout = Some((n[0], n[1]));
            }
        }
    }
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
        if !first && st(|s| s.connected) {
            if let Some((x, y)) = st(|s| s.layout) {
                net::send(&Msg::Layout(x, y));
                println!("[monitores] arrumacao enviada ao outro PC");
            }
        }
    }
}

// ---------------------------------------------------------------- mouse e teclado

/// Poe o cursor no ponto (coordenadas da area de trabalho), pelo mouse absoluto.
fn move_to(p: (i32, i32)) {
    let b = bbox(&st(|s| s.own.clone()));
    let (w, h) = ((b.r - b.l - 1).max(1) as i64, (b.b - b.t - 1).max(1) as i64);
    let x = ((p.0 - b.l) as i64 * uinput::ABS_MAX as i64 / w) as i32;
    let y = ((p.1 - b.t) as i64 * uinput::ABS_MAX as i64 / h) as i32;
    if let Some(m) = MOUSE.lock().unwrap().as_ref() {
        m.emit(&[(uinput::EV_ABS, uinput::ABS_X, x.clamp(0, uinput::ABS_MAX)), (uinput::EV_ABS, uinput::ABS_Y, y.clamp(0, uinput::ABS_MAX))]);
    }
}

const BTN_CODES: [u16; 5] = [0x110, 0x111, 0x112, 0x113, 0x114]; // esquerdo, direito, meio, lado, extra

/// Botoes e rodinha no formato Raw Input do Windows (o que vem pela rede).
fn buttons(flags: u16, data: u16) {
    let f = flags as u32;
    let mut ev = Vec::new();
    for (i, code) in BTN_CODES.iter().enumerate() {
        let (down, up) = (1u32 << (i * 2), 1u32 << (i * 2 + 1));
        if f & down != 0 {
            ev.push((uinput::EV_KEY, *code, 1));
            st(|s| s.buttons |= 1 << i);
        }
        if f & up != 0 {
            ev.push((uinput::EV_KEY, *code, 0));
            st(|s| s.buttons &= !(1 << i));
        }
    }
    for (bit, hi, lo, horizontal) in [(0x400u32, uinput::REL_WHEEL_HI_RES, uinput::REL_WHEEL, false), (0x800, uinput::REL_HWHEEL_HI_RES, uinput::REL_HWHEEL, true)] {
        if f & bit != 0 {
            let d = data as i16 as i32;
            ev.push((uinput::EV_REL, hi, d));
            // cliques inteiros para os programas que nao leem a alta resolucao
            let whole = st(|s| {
                let acc = if horizontal { &mut s.wheel.1 } else { &mut s.wheel.0 };
                *acc += d;
                let n = *acc / 120;
                *acc -= n * 120;
                n
            });
            if whole != 0 {
                ev.push((uinput::EV_REL, lo, whole));
            }
        }
    }
    if !ev.is_empty() {
        if let Some(m) = MOUSE.lock().unwrap().as_ref() {
            m.emit(&ev);
        }
    }
}

fn key(vk: u16, sc: u16, fl: u8) {
    let up = fl & 2 != 0;
    let Some(code) = crate::keys::evdev_key(vk, sc, fl & 1 != 0) else { return };
    st(|s| {
        if up {
            s.keys.retain(|k| *k != code);
        } else if !s.keys.contains(&code) {
            s.keys.push(code);
        }
    });
    if let Some(k) = KB.lock().unwrap().as_ref() {
        k.emit(&[(uinput::EV_KEY, code, if up { 0 } else { 1 })]);
    }
}

/// Solta tudo que o outro PC deixou apertado (troca de PC, queda da conexao).
fn release_all() {
    let (keys, btns) = st(|s| (std::mem::take(&mut s.keys), std::mem::replace(&mut s.buttons, 0)));
    if let Some(k) = KB.lock().unwrap().as_ref() {
        for c in keys {
            k.emit(&[(uinput::EV_KEY, c, 0)]);
        }
    }
    if let Some(m) = MOUSE.lock().unwrap().as_ref() {
        for (i, code) in BTN_CODES.iter().enumerate() {
            if btns & (1 << i) != 0 {
                m.emit(&[(uinput::EV_KEY, *code, 0)]);
            }
        }
    }
}

fn create_devices() -> Result<(), String> {
    // teclado: todas as teclas comuns (1..=248); os botoes do mouse ficam no outro aparelho
    let keys: Vec<u16> = (1..=248).collect();
    let kb = uinput::Dev::new("Horus-control teclado", 1, &keys, &[], &[]);
    let mouse = uinput::Dev::new(
        "Horus-control mouse",
        2,
        &BTN_CODES,
        &[uinput::REL_WHEEL, uinput::REL_HWHEEL, uinput::REL_WHEEL_HI_RES, uinput::REL_HWHEEL_HI_RES],
        &[uinput::ABS_X, uinput::ABS_Y],
    );
    match (kb, mouse) {
        (Ok(k), Ok(m)) => {
            *KB.lock().unwrap() = Some(k);
            *MOUSE.lock().unwrap() = Some(m);
            std::thread::sleep(Duration::from_millis(400)); // o sistema leva um instante para ver os aparelhos novos
            Ok(())
        }
        (Err(e), _) | (_, Err(e)) => Err(format!(
            "Sem permissao para controlar mouse e teclado ({e}). Clique em \"Permitir\" no topo da janela (pede a senha do Linux uma vez) e inicie de novo."
        )),
    }
}

// ---------------------------------------------------------------- area de transferencia

mod clip {
    use super::*;
    use std::hash::{Hash, Hasher};

    /// limite igual ao do Windows
    const MAX_IMAGE: usize = 24 << 20;

    static BOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    /// o que este motor acabou de colocar (para nao mandar de volta)
    static LAST: Mutex<u64> = Mutex::new(0);

    fn hash(b: &[u8]) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        b.hash(&mut h);
        h.finish()
    }

    fn with<R>(f: impl FnOnce(&mut arboard::Clipboard) -> R) -> Option<R> {
        let mut g = BOARD.lock().unwrap();
        if g.is_none() {
            *g = arboard::Clipboard::new().ok();
        }
        g.as_mut().map(f)
    }

    pub fn set_text(t: &str) {
        *LAST.lock().unwrap() = hash(t.as_bytes());
        with(|c| c.set_text(t.to_string()));
    }

    pub fn set_image(dib: &[u8]) {
        let Some((w, h, px)) = crate::dib::to_rgba(dib) else {
            println!("[aviso] imagem copiada no outro PC num formato que o Linux nao abre; ignorada.");
            return;
        };
        *LAST.lock().unwrap() = hash(&px);
        with(|c| c.set_image(arboard::ImageData { width: w, height: h, bytes: px.into() }));
    }

    /// O que esta copiado agora mudou: manda para o outro PC (se nao foi o proprio Horus).
    fn changed() {
        std::thread::sleep(Duration::from_millis(60));
        if !net::is_connected() {
            return;
        }
        if let Some(Ok(t)) = with(|c| c.get_text()) {
            if !t.is_empty() && t.len() < 500_000 {
                if hash(t.as_bytes()) != *LAST.lock().unwrap() {
                    *LAST.lock().unwrap() = hash(t.as_bytes());
                    net::send(&Msg::Clip(t));
                }
                return;
            }
        }
        if let Some(Ok(img)) = with(|c| c.get_image()) {
            let h = hash(&img.bytes);
            if h == *LAST.lock().unwrap() {
                return;
            }
            *LAST.lock().unwrap() = h;
            if let Some(dib) = crate::dib::from_rgba(img.width, img.height, &img.bytes) {
                if dib.len() <= MAX_IMAGE {
                    net::send(&Msg::ClipImg(dib));
                }
            }
        }
    }

    /// Fica olhando a area de transferencia pelo X11 (XFixes avisa quando outro programa copia).
    pub fn watch() {
        use x11rb::connection::Connection;
        use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
        use x11rb::protocol::xproto::ConnectionExt as _;
        use x11rb::protocol::Event;
        std::thread::spawn(|| {
            let run = || -> Result<(), Box<dyn std::error::Error>> {
                let (conn, screen) = x11rb::connect(None)?;
                conn.xfixes_query_version(5, 0)?.reply()?;
                let root = conn.setup().roots[screen].root;
                let atom = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
                conn.xfixes_select_selection_input(root, atom, SelectionEventMask::SET_SELECTION_OWNER)?;
                conn.flush()?;
                loop {
                    if let Event::XfixesSelectionNotify(_) = conn.wait_for_event()? {
                        changed();
                    }
                }
            };
            if let Err(e) = run() {
                println!("[aviso] Area de transferencia do Linux indisponivel ({e}); o mouse e o teclado continuam funcionando.");
            }
        });
    }
}

// ---------------------------------------------------------------- mensagens da rede

fn handle(m: Msg) {
    let side = st(|s| s.side);
    match m {
        Msg::Connected(peer) => {
            st(|s| s.connected = true);
            println!("[rede] pareado com o outro PC");
            net::send(&Msg::Name(crate::discovery::computer_name()));
            crate::wake::tell();
            net::send(&Msg::Monitors(st(|s| s.own.clone())));
            if peer != side.opposite_id() {
                println!(
                    "[aviso] Conectado, mas os lados nao combinam: aqui o outro PC fica {} e la este PC fica {} (deveriam ser opostos).",
                    side_name(side.id()), side_name(peer)
                );
            }
        }
        Msg::Disconnected => {
            release_all();
            st(|s| { s.connected = false; s.ctl = Ctl::Local; s.locked = false; });
            println!("[rede] desconectado");
        }
        Msg::Monitors(list) => {
            let n = list.len();
            st(|s| s.remote_mons = list.clone());
            println!("[monitores] o outro PC tem {n} monitor{}", if n == 1 { "" } else { "es" });
            println!("@remote_mons {}", mons_text(&list));
            if !net::IS_CONNECTOR.load(std::sync::atomic::Ordering::SeqCst) {
                let (own, saved) = st(|s| (s.own.clone(), s.layout));
                let (ox, oy) = saved.unwrap_or_else(|| auto_layout(&own, &list, side));
                st(|s| s.layout = Some((ox, oy)));
                net::send(&Msg::Layout(ox, oy));
                println!("@layout {ox},{oy}");
                describe_layout();
            }
        }
        Msg::Name(n) => println!("@peer {n}"),
        Msg::Macs(f, list) => crate::wake::heard(f, &list),
        Msg::Lock(on) => {
            st(|s| s.locked = on);
            println!("@lock {}", on as u8);
            println!("[trava] borda {} pelo outro PC", if on { "travada" } else { "destravada" });
        }
        Msg::Layout(x, y) => {
            st(|s| s.layout = Some((-x, -y)));
            println!("@layout {},{}", -x, -y);
            describe_layout();
        }
        Msg::Enter(r) | Msg::EnterFar(r) => {
            let far = matches!(m, Msg::EnterFar(_));
            let p = entry_point(if far { side.flip() } else { side }, r);
            st(|s| { s.ctl = Ctl::Controlled; s.pos = p; });
            move_to(p);
            println!("[controle] o mouse do outro PC chegou aqui");
        }
        Msg::EnterAt(x, y) => {
            let p = clamp_own((x, y), (x, y));
            st(|s| { s.ctl = Ctl::Controlled; s.pos = p; });
            move_to(p);
            println!("[controle] o mouse do outro PC chegou aqui");
        }
        Msg::Release => {
            release_all();
            st(|s| s.ctl = Ctl::Local);
        }
        Msg::Move(dx, dy) if st(|s| s.ctl) == Ctl::Controlled => {
            let p = st(|s| s.pos);
            let (dx, dy) = (dx as i32, dy as i32);
            let target = match route(p, dx, dy) {
                Route::There(..) | Route::Here(..) if st(|s| s.locked) => clamp_own(p, (p.0 + dx, p.1 + dy)),
                Route::There(x, y) => {
                    println!("[monitores] o mouse do outro PC saiu daqui em {},{} indo {}: volta para la em {x},{y}", p.0, p.1, dir_name(dx, dy));
                    release_all();
                    st(|s| s.ctl = Ctl::Local);
                    net::send(&Msg::LeaveAt(x, y));
                    return;
                }
                Route::Here(x, y) => (x, y),
                Route::Stay => clamp_own(p, (p.0 + dx, p.1 + dy)),
            };
            st(|s| s.pos = target);
            move_to(target);
        }
        Msg::Button(f, d) if st(|s| s.ctl) == Ctl::Controlled => buttons(f, d),
        Msg::Key(vk, sc, fl) if st(|s| s.ctl) == Ctl::Controlled => key(vk, sc, fl),
        Msg::Clip(t) => clip::set_text(&t),
        Msg::ClipImg(b) => clip::set_image(&b),
        Msg::FileBegin(..) => {
            if !st(|s| std::mem::replace(&mut s.files_warned, true)) {
                println!("[aviso] Copiar arquivos entre Windows e Linux ainda nao funciona; texto e imagens sim.");
            }
        }
        _ => {}
    }
}

// ---------------------------------------------------------------- inicio

pub fn engine_main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) != Some("link") || args.len() < 5 {
        println!("[erro] No Linux o Horus-control funciona no modo Vai e volta (este PC recebe o mouse e o teclado do Windows).");
        println!("Uso: horus-control link <porta> <senha|-> <left|right|top|bottom> [ip-do-outro-pc]");
        return Ok(());
    }
    let port: u16 = args[2].parse().unwrap_or(7777);
    let mut pass = args[3].clone();
    if pass == "-" {
        pass = std::env::var("HORUS_PASSWORD").unwrap_or_default();
    }
    let side = match args[4].as_str() {
        "left" => Side::Left,
        "top" => Side::Top,
        "bottom" => Side::Bottom,
        _ => Side::Right,
    };
    let conn = args.get(5).map(|ip| (ip.clone(), port));
    if pass.is_empty() {
        println!("[aviso] SEM SENHA: a conexao nao e protegida. Por seguranca, so aceito PCs da rede local.");
    }
    let own = own_monitors();
    *ST.lock().unwrap() = Some(State {
        side, ctl: Ctl::Local, connected: false, pos: (own[0][0] + own[0][2] / 2, own[0][1] + own[0][3] / 2),
        own: own.clone(), remote_mons: Vec::new(), layout: None, layout_rev: 0, cfg_stamp: None,
        keys: Vec::new(), buttons: 0, wheel: (0, 0), files_warned: false, locked: false,
    });
    if let Err(e) = create_devices() {
        println!("[erro] {e}");
        return Ok(());
    }
    println!("[monitores] este PC tem {} monitor{}: {}", own.len(), if own.len() == 1 { "" } else { "es" }, mons_text(&own));
    reload_layout(true);
    clip::watch();
    net::start(conn, port, &pass, side.id(), wake);
    println!(
        "Link: o outro PC fica no lado {}. Este PC recebe o mouse e o teclado do Windows; o atalho de voltar funciona la.",
        ["left", "right", "top", "bottom"][side.id() as usize]
    );
    let mut last_cfg = Instant::now();
    loop {
        {
            let g = WAKE.0.lock().unwrap();
            let (mut g, _) = WAKE.1.wait_timeout_while(g, Duration::from_millis(500), |w| !*w).unwrap();
            *g = false;
        }
        for m in net::drain() {
            handle(m);
        }
        if last_cfg.elapsed() > Duration::from_millis(700) {
            last_cfg = Instant::now();
            reload_layout(false);
        }
    }
}
