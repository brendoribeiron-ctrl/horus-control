// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Aparencia dos cursores (aba Mouse): cor, tamanho e imagem do cursor do outro PC (o 2o cursor) e
// do cursor deste PC. Fica em cursor.json, ao lado do config.ini; as imagens em cursor_*.bin.
// O cursor deste PC so muda enquanto o Horus esta aberto: nada e gravado no Windows.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

/// Maior lado de um cursor, em pixels.
const MAX: i32 = 256;
const ARROW: u32 = 32512;
/// Setas que ganham a cor e o tamanho. O cursor de texto fica de fora (ele inverte o fundo, nao tem
/// cor propria) e os de espera tambem (sao animados).
const TINTED: [u32; 8] = [ARROW, 32642, 32643, 32644, 32645, 32646, 32649, 32651];

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Look {
    pub kind: String,   // "win" (como no Windows), "color", "scheme" (pacote) ou "image"
    pub color: [u8; 3], // RGB
    pub size: u32,      // % do cursor do Windows
    pub hot: [u8; 2],   // ponta do clique na imagem, em % da largura e da altura
    #[serde(default)]
    pub scheme: String, // pacote de cursores (pack.rs)
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Looks {
    pub red: Look, // mouse do outro PC
    pub own: Look, // mouse deste PC
}

impl Default for Looks {
    fn default() -> Self {
        Looks {
            red: Look { kind: "color".into(), color: [235, 50, 60], size: 100, hot: [0, 0], scheme: String::new() },
            own: Look { kind: "win".into(), color: [79, 140, 255], size: 100, hot: [0, 0], scheme: String::new() },
        }
    }
}

/// Desenho de um cursor: BGRA pre-multiplicado, de cima para baixo.
#[derive(Clone)]
pub struct Pic {
    pub w: i32,
    pub h: i32,
    pub hot: (i32, i32),
    pub px: Vec<u8>,
}

/// Quadros de um cursor e o tempo de cada um, em ms. Os parados tem um quadro so.
pub type Anim = Vec<(Pic, u32)>;
const MAX_FRAMES: usize = 240;

fn file(name: &str) -> std::path::PathBuf {
    crate::ui::config_path().with_file_name(name)
}

/// Quando a aparencia foi gravada (muda = desenhar de novo).
pub fn stamp() -> Option<SystemTime> {
    std::fs::metadata(file("cursor.json")).and_then(|m| m.modified()).ok()
}

pub fn load() -> Looks {
    std::fs::read_to_string(file("cursor.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn write(name: &str, data: &[u8]) -> Result<(), String> {
    let p = file(name);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    // grava ao lado e troca: o motor nunca le um arquivo pela metade
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, data).and_then(|_| std::fs::rename(&tmp, &p)).map_err(|e| format!("nao consegui gravar {}: {e}", p.display()))
}

pub fn save(l: &Looks) -> Result<(), String> {
    write("cursor.json", serde_json::to_string_pretty(l).map_err(|e| e.to_string())?.as_bytes())
}

fn image_file(own: bool) -> &'static str {
    if own { "cursor_own.bin" } else { "cursor_red.bin" }
}

/// Guarda a imagem escolhida: quadros RGBA do mesmo tamanho e o tempo de cada um, em ms.
pub fn save_image(own: bool, w: u32, h: u32, ms: &[u32], rgba: &[u8]) -> Result<(), String> {
    let one = (w as usize) * (h as usize) * 4;
    if w == 0 || h == 0 || w > MAX as u32 || h > MAX as u32 || ms.is_empty() || ms.len() > MAX_FRAMES || rgba.len() != one * ms.len() {
        return Err("imagem invalida".into());
    }
    if rgba.chunks(4).all(|p| p[3] == 0) {
        return Err("a imagem e toda transparente".into());
    }
    let mut out = b"HCF1".to_vec();
    for n in [w, h, ms.len() as u32].iter().chain(ms) {
        out.extend(n.to_le_bytes());
    }
    out.extend(rgba);
    write(image_file(own), &out)
}

pub fn has_image(own: bool) -> bool {
    load_image(own).is_some()
}

fn load_image(own: bool) -> Option<Anim> {
    let d = std::fs::read(file(image_file(own))).ok()?;
    let n = |i: usize| d.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    // sem "HCF1" no comeco e o formato da 0.8 e 0.9: largura, altura e um quadro so
    let (w, h, ms, at) = if d.starts_with(b"HCF1") {
        let k = n(12)? as usize;
        if k == 0 || k > MAX_FRAMES {
            return None;
        }
        (n(4)?, n(8)?, (0..k).map(|i| n(16 + i * 4)).collect::<Option<Vec<u32>>>()?, 16 + k * 4)
    } else {
        (n(0)?, n(4)?, vec![0], 8)
    };
    if w == 0 || h == 0 || w > MAX as u32 || h > MAX as u32 {
        return None;
    }
    let one = (w * h * 4) as usize;
    if d.len() != at + one * ms.len() {
        return None;
    }
    let frames = d[at..].chunks(one).zip(ms).map(|(f, t)| {
        let px = f.chunks(4).flat_map(|p| {
            let m = |c: u8| (c as u32 * p[3] as u32 / 255) as u8;
            [m(p[2]), m(p[1]), m(p[0]), p[3]]
        }).collect();
        (Pic { w: w as i32, h: h as i32, hot: (0, 0), px }, t)
    });
    Some(frames.collect())
}

// ---------------------------------------------------------------- contas de pixel

/// Pinta o miolo da seta e mantem o contorno: num esquema claro (seta branca) o claro vira a cor,
/// num escuro (seta preta, como o Modest Dark) o escuro vira.
fn tint(p: &Pic, rgb: [u8; 3]) -> Pic {
    let opaque: Vec<&[u8]> = p.px.chunks(4).filter(|p| p[3] > 200).collect();
    let avg = opaque.iter().map(|p| (p[0] as u32 + p[1] as u32 + p[2] as u32) / 3).sum::<u32>() / opaque.len().max(1) as u32;
    let dark = avg < 110;
    let bgr = [rgb[2] as f32, rgb[1] as f32, rgb[0] as f32];
    let px = p.px.chunks(4).flat_map(|p| {
        let a = p[3] as f32;
        if a == 0.0 {
            return [0, 0, 0, 0];
        }
        let c = [p[0] as f32 * 255.0 / a, p[1] as f32 * 255.0 / a, p[2] as f32 * 255.0 / a];
        let t = (c[0] + c[1] + c[2]) / (3.0 * 255.0);
        let k = if dark { 1.0 - t } else { t }; // quanto deste pixel e miolo
        let mix = |i: usize| ((bgr[i] * (if dark { 1.0 } else { t }) * k + c[i] * (1.0 - k)) * a / 255.0).min(a) as u8;
        [mix(0), mix(1), mix(2), p[3]]
    }).collect();
    Pic { px, ..p.clone() }
}

/// Muda o tamanho com suavizacao (filtro triangular, nas duas direcoes).
fn resize(p: &Pic, w: i32, h: i32) -> Pic {
    let (w, h) = (w.clamp(1, MAX), h.clamp(1, MAX));
    if (w, h) == (p.w, p.h) {
        return p.clone();
    }
    fn axis(src: &[f32], sw: usize, sh: usize, dw: usize) -> Vec<f32> {
        // redimensiona a largura e devolve transposto; duas passadas = as duas direcoes
        let scale = sw as f32 / dw as f32;
        let sup = scale.max(1.0);
        let mut out = vec![0f32; dw * sh * 4];
        for x in 0..dw {
            let c = (x as f32 + 0.5) * scale - 0.5;
            let (a, b) = ((c - sup).floor() as i32, (c + sup).ceil() as i32);
            let ws: Vec<(usize, f32)> = (a..=b)
                .map(|i| (i.clamp(0, sw as i32 - 1) as usize, (1.0 - (i as f32 - c).abs() / sup).max(0.0)))
                .filter(|v| v.1 > 0.0)
                .collect();
            let sum: f32 = ws.iter().map(|v| v.1).sum();
            for y in 0..sh {
                for ch in 0..4 {
                    out[(x * sh + y) * 4 + ch] = ws.iter().map(|(i, k)| src[(y * sw + i) * 4 + ch] * k).sum::<f32>() / sum;
                }
            }
        }
        out
    }
    let f: Vec<f32> = p.px.iter().map(|b| *b as f32).collect();
    let t = axis(&f, p.w as usize, p.h as usize, w as usize);
    let r = axis(&t, p.h as usize, w as usize, h as usize);
    let hot = (p.hot.0 * w / p.w, p.hot.1 * h / p.h);
    Pic { w, h, hot, px: r.iter().map(|v| v.round().clamp(0.0, 255.0) as u8).collect() }
}

/// Aplica a aparencia a uma seta do Windows (`base`).
fn dress(l: &Look, own: bool, base: &Pic) -> Anim {
    let pct = l.size.clamp(50, 400) as i32;
    if l.kind == "scheme" {
        if let Some(a) = scheme_files(l).first().and_then(|f| file_anim(&f.2, base.w * pct / 100)) {
            return a;
        }
    }
    if l.kind == "image" {
        if let Some(img) = load_image(own) {
            // a imagem cabe no quadrado da seta, sem esticar
            let side = (base.w.max(base.h) * pct / 100).clamp(8, MAX);
            return img.iter().map(|(f, ms)| {
                let big = f.w.max(f.h);
                let mut r = resize(f, f.w * side / big, f.h * side / big);
                r.hot = (((r.w - 1) * l.hot[0].min(100) as i32) / 100, ((r.h - 1) * l.hot[1].min(100) as i32) / 100);
                (r, *ms)
            }).collect();
        }
    }
    // imagem ou pacote sumido: o 2o cursor continua colorido, para nao se confundir com o daqui
    let paint = l.kind == "color" || (!own && l.kind != "win");
    vec![(plain(l, paint, base), 0)]
}

/// Seta do Windows no tamanho pedido, pintada ou nao.
fn plain(l: &Look, paint: bool, base: &Pic) -> Pic {
    let big = base.w.max(base.h).max(1);
    let pct = (l.size.clamp(50, 400) as i32).min(MAX * 100 / big);
    let p = resize(base, base.w * pct / 100, base.h * pct / 100);
    if paint { tint(&p, l.color) } else { p }
}

// ---------------------------------------------------------------- arquivos .cur e .ani

/// Tempo de cada passo de um .ani, em ms (um passo so = .cur, parado).
fn ani_steps(d: &[u8]) -> Vec<u32> {
    let n = |i: usize| d.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if d.len() < 12 || &d[..4] != b"RIFF" || &d[8..12] != b"ACON" {
        return vec![0];
    }
    let (mut steps, mut rate, mut rates) = (1usize, 6u32, Vec::new());
    let mut at = 12;
    while let (Some(id), Some(len)) = (d.get(at..at + 4), n(at + 4)) {
        let body = at + 8;
        if id == b"anih" {
            steps = n(body + 8).unwrap_or(1).clamp(1, MAX_FRAMES as u32) as usize;
            rate = n(body + 28).unwrap_or(6);
        } else if id == b"rate" {
            rates = (0..(len as usize / 4).min(MAX_FRAMES)).filter_map(|i| n(body + i * 4)).collect();
        }
        at = body.saturating_add(len as usize).saturating_add(len as usize & 1);
    }
    // os tempos sao em 1/60 de segundo
    (0..steps).map(|i| rates.get(i).copied().unwrap_or(rate).clamp(1, 600) * 1000 / 60).collect()
}

/// .cur de 32 bits com este desenho, num quadrado (o Windows estica o que nao for quadrado).
fn cur_bytes(p: &Pic) -> Vec<u8> {
    let s = p.w.max(p.h) as usize;
    let mask = s.div_ceil(32) * 4 * s;
    let mut o = Vec::with_capacity(62 + s * s * 4 + mask);
    for v in [0u16, 2, 1] { o.extend(v.to_le_bytes()); }
    o.extend([s as u8, s as u8, 0, 0]); // 256 vira 0, como o formato pede
    for v in [p.hot.0 as u16, p.hot.1 as u16] { o.extend(v.to_le_bytes()); }
    for v in [(40 + s * s * 4 + mask) as u32, 22, 40, s as u32, s as u32 * 2] { o.extend(v.to_le_bytes()); }
    for v in [1u16, 32] { o.extend(v.to_le_bytes()); }
    o.extend([0u8; 24]);
    for y in (0..s).rev() {
        for x in 0..s {
            if x < p.w as usize && y < p.h as usize {
                let c = &p.px[(y * p.w as usize + x) * 4..][..4];
                let f = |v: u8| if c[3] == 0 { 0 } else { (v as u32 * 255 / c[3] as u32).min(255) as u8 };
                o.extend([f(c[0]), f(c[1]), f(c[2]), c[3]]);
            } else {
                o.extend([0; 4]);
            }
        }
    }
    o.resize(o.len() + mask, 0);
    o
}

/// Monta um .ani (o formato de cursor animado do Windows) com estes quadros.
fn ani_bytes(a: &Anim) -> Vec<u8> {
    fn chunk(o: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
        o.extend(id);
        o.extend((body.len() as u32).to_le_bytes());
        o.extend(body);
        if body.len() % 2 == 1 { o.push(0); }
    }
    let n = a.len() as u32;
    let nums = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    let mut body = b"ACON".to_vec();
    chunk(&mut body, b"anih", &nums(&[36, n, n, 0, 0, 0, 0, 6, 1]));
    chunk(&mut body, b"rate", &nums(&a.iter().map(|(_, ms)| (ms * 60 / 1000).max(1)).collect::<Vec<_>>()));
    let mut list = b"fram".to_vec();
    for (p, _) in a { chunk(&mut list, b"icon", &cur_bytes(p)); }
    chunk(&mut body, b"LIST", &list);
    let mut o = Vec::new();
    chunk(&mut o, b"RIFF", &body);
    o
}

// ---------------------------------------------------------------- setas do Windows

/// Seta do sistema como esta agora: desenha em fundo preto e em fundo branco e tira a
/// transparencia da diferenca (funciona com qualquer tipo de cursor).
pub fn capture(id: u32) -> Option<Pic> {
    unsafe { draw(LoadCursorW(None, PCWSTR(id as usize as *const u16)).ok()?, 0) }
}

/// Abre um .cur ou .ani no tamanho pedido (os animados continuam animados).
fn load_file(p: &std::path::Path, size: i32) -> Option<HCURSOR> {
    let size = size.clamp(8, MAX);
    let name = windows::core::HSTRING::from(p.as_os_str());
    unsafe { LoadImageW(None, &name, IMAGE_CURSOR, size, size, LR_LOADFROMFILE).ok().map(|h| HCURSOR(h.0)) }
}

fn file_anim(p: &std::path::Path, size: i32) -> Option<Anim> {
    let c = load_file(p, size)?;
    let steps = ani_steps(&std::fs::read(p).unwrap_or_default());
    let a: Anim = steps.iter().enumerate().map_while(|(k, ms)| draw(c, k as u32).map(|p| (p, *ms))).collect();
    unsafe { let _ = DestroyCursor(c); }
    (!a.is_empty()).then_some(a)
}

/// Formas do pacote escolhido; vazio se ele sumiu ou nao tem a seta normal.
fn scheme_files(l: &Look) -> Vec<(u32, &'static str, std::path::PathBuf)> {
    let f = crate::pack::files(&l.scheme);
    if f.first().is_some_and(|f| f.0 == ARROW) { f } else { Vec::new() }
}

/// Desenho de um cursor (`step`: o quadro, nos animados).
fn draw(cur: HCURSOR, step: u32) -> Option<Pic> {
    unsafe {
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
        if w <= 0 || h <= 0 || w > MAX || h > MAX {
            return None;
        }
        let render = |bg: u8| -> Option<Vec<u8>> {
            let (dc, bmp, bits) = new_dib(w, h)?;
            std::ptr::write_bytes(bits, bg, (w * h * 4) as usize);
            let ok = DrawIconEx(dc, 0, 0, icon, w, h, step, None, DI_NORMAL).is_ok();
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
        Some(Pic { w, h, hot: (ii.xHotspot as i32, ii.yHotspot as i32), px })
    }
}

/// DIB de 32 bits de cima para baixo, ja selecionado num DC proprio.
pub unsafe fn new_dib(w: i32, h: i32) -> Option<(HDC, HBITMAP, *mut u8)> {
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

/// Troca uma seta do sistema por este desenho (o Windows fica dono do cursor criado).
unsafe fn set_system(id: u32, p: &Pic) {
    unsafe {
        let Some((dc, bmp, bits)) = new_dib(p.w, p.h) else { return };
        // cursor com transparencia: o Windows espera a cor sem pre-multiplicar
        for (i, c) in p.px.chunks(4).enumerate() {
            let a = c[3] as u32;
            for k in 0..3 {
                *bits.add(i * 4 + k) = if a == 0 { 0 } else { (c[k] as u32 * 255 / a).min(255) as u8 };
            }
            *bits.add(i * 4 + 3) = c[3];
        }
        let _ = GdiFlush();
        let _ = DeleteDC(dc);
        let stride = ((p.w + 15) / 16 * 2) as usize;
        let zeros = vec![0u8; stride * p.h as usize];
        let mask = CreateBitmap(p.w, p.h, 1, 1, Some(zeros.as_ptr() as _));
        let ii = ICONINFO { fIcon: false.into(), xHotspot: p.hot.0 as u32, yHotspot: p.hot.1 as u32, hbmMask: mask, hbmColor: bmp };
        if let Ok(ic) = CreateIconIndirect(&ii) {
            let _ = SetSystemCursor(HCURSOR(ic.0), SYSTEM_CURSOR_ID(id));
        }
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(bmp.into());
    }
}

/// So a interface (e o motor aberto por ela) muda o cursor deste PC: e ela que devolve ao sair.
static OWN_ON: AtomicBool = AtomicBool::new(false);

/// Setas ja prontas, para nao desenhar tudo a cada volta do cursor.
struct Ready {
    stamp: Option<SystemTime>,
    arrow: Option<Pic>, // seta original do Windows
    set: Vec<(u32, Pic)>,
    files: Vec<(u32, std::path::PathBuf, i32)>, // pacote ou imagem animada, e o tamanho: abre de novo a cada vez, para manter a animacao
}
static READY: Mutex<Option<Ready>> = Mutex::new(None);

pub fn enable_own() {
    OWN_ON.store(true, Ordering::SeqCst);
}

/// A interface e o motor sao dois processos e os dois trocam as setas: um de cada vez, senao um
/// copiaria como original a seta que o outro acabou de mudar.
struct Turn(HANDLE);
impl Turn {
    fn take() -> Turn {
        unsafe {
            let h = CreateMutexW(None, false, w!("Local\\HorusControlCursor")).unwrap_or_default();
            if !h.is_invalid() {
                WaitForSingleObject(h, 1000);
            }
            Turn(h)
        }
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_invalid() {
                let _ = ReleaseMutex(self.0);
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Setas normais do Windows, sem nenhuma mudanca.
pub fn reset() {
    unsafe {
        let _ = SystemParametersInfoW(SPI_SETCURSORS, 0, None, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    }
}

/// Setas do Windows e, por cima, a aparencia escolhida para o cursor deste PC.
pub fn apply() {
    let mut g = READY.lock().unwrap();
    let _turn = Turn::take();
    reset();
    if !OWN_ON.load(Ordering::SeqCst) {
        return;
    }
    let now = stamp();
    if g.as_ref().is_none_or(|r| r.stamp != now) {
        let l = load().own;
        // agora as setas sao as originais: e a hora de copiar
        let arrow = capture(ARROW);
        let size = arrow.as_ref().map_or(32, |a| a.w) * l.size.clamp(50, 400) as i32 / 100;
        let mut files: Vec<_> = if l.kind == "scheme" { scheme_files(&l).into_iter().map(|f| (f.0, f.2, size)).collect() } else { Vec::new() };
        let mut set = Vec::new();
        if l.kind == "image" && has_image(true) {
            if let Some(mut a) = arrow.as_ref().map(|a| dress(&l, true, a)) {
                if a.len() > 1 {
                    if write("cursor_own.ani", &ani_bytes(&a)).is_ok() {
                        files.push((ARROW, file("cursor_own.ani"), a[0].0.w.max(a[0].0.h)));
                    }
                } else {
                    set.push((ARROW, a.remove(0).0));
                }
            }
        } else if files.is_empty() && (l.kind == "color" || l.size != 100) {
            set = TINTED.iter().filter_map(|&id| capture(id).map(|p| (id, plain(&l, l.kind == "color", &p)))).collect();
        }
        *g = Some(Ready { stamp: now, arrow, set, files });
    }
    if let Some(r) = g.as_ref() {
        for (id, p) in &r.set {
            unsafe { set_system(*id, p) };
        }
        for (id, p, size) in &r.files {
            if let Some(c) = load_file(p, *size) {
                unsafe { let _ = SetSystemCursor(c, SYSTEM_CURSOR_ID(*id)); } // o Windows fica com o cursor
            }
        }
    }
}

/// Seta original do Windows, mesmo com o cursor deste PC mudado.
fn original_arrow() -> Option<Pic> {
    if let Some(r) = READY.lock().unwrap().as_ref() {
        if !r.set.is_empty() || !r.files.is_empty() {
            return r.arrow.clone();
        }
    }
    capture(ARROW)
}

/// Desenho do cursor do outro PC (false) ou deste PC (true), com a aparencia gravada.
pub fn picture(own: bool) -> Option<Anim> {
    let l = load();
    Some(dress(if own { &l.own } else { &l.red }, own, &original_arrow()?))
}

/// O cursor deste PC como esta na tela agora (para o desenho que fica no lugar dele).
pub fn current() -> Option<Anim> {
    let k = load().own.kind;
    if OWN_ON.load(Ordering::SeqCst) && (k == "scheme" || k == "image") { picture(true) } else { capture(ARROW).map(|p| vec![(p, 0)]) }
}

/// Todas as formas do pacote, para mostrar na tela: (nome, desenho). Vazio se nao for pacote.
pub fn sheet(own: bool) -> Vec<(&'static str, Anim)> {
    let l = load();
    let l = if own { l.own } else { l.red };
    if l.kind != "scheme" {
        return Vec::new();
    }
    scheme_files(&l).iter().filter_map(|f| file_anim(&f.2, 32 * l.size.clamp(50, 200) as i32 / 100).map(|p| (f.1, p))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: i32, h: i32, c: [u8; 4]) -> Pic {
        Pic { w, h, hot: (w / 2, h - 1), px: c.repeat((w * h) as usize) }
    }

    #[test]
    fn tamanho_mantem_cor_e_ponta() {
        for (w, h) in [(16, 8), (64, 32), (33, 47)] {
            let r = resize(&solid(32, 16, [10, 20, 30, 200]), w, h);
            assert_eq!((r.w, r.h, r.px.len()), (w, h, (w * h * 4) as usize));
            assert!(r.px.chunks(4).all(|p| p == [10, 20, 30, 200]));
            assert!(r.hot.0 < w && r.hot.1 < h);
        }
    }

    #[test]
    fn nao_troca_largura_por_altura() {
        let mut p = solid(4, 2, [0, 0, 0, 255]);
        p.px[3 * 4] = 255; // canto de cima, a direita
        let r = resize(&p, 8, 4);
        assert!(r.px[7 * 4] > 200);
        assert!(r.px[(3 * 8) * 4] < 10);
    }

    #[test]
    fn cor_no_miolo() {
        let claro = tint(&solid(4, 4, [255, 255, 255, 255]), [10, 200, 30]);
        assert_eq!(&claro.px[..4], &[30, 200, 10, 255]);
        let escuro = tint(&solid(4, 4, [0, 0, 0, 255]), [10, 200, 30]);
        assert_eq!(&escuro.px[..4], &[30, 200, 10, 255]);
        // contorno preto de uma seta branca continua preto
        let mut p = solid(4, 4, [255, 255, 255, 255]);
        p.px[..3].fill(0);
        assert_eq!(&tint(&p, [10, 200, 30]).px[..4], &[0, 0, 0, 255]);
    }

    /// O .ani montado aqui e aberto pelo proprio Windows: todos os quadros, cores, tempos e a ponta.
    #[test]
    fn ani_abre_no_windows() {
        let cores = [[0u8, 0, 255, 255], [0, 255, 0, 255], [255, 0, 0, 255]];
        let a: Anim = cores.iter().enumerate().map(|(i, c)| (Pic { hot: (5, 3), ..solid(32, 20, *c) }, 100 * (i as u32 + 1))).collect();
        let bytes = ani_bytes(&a);
        assert_eq!(ani_steps(&bytes), vec![100, 200, 300]);
        let p = std::env::temp_dir().join(format!("horus-teste-{}.ani", std::process::id()));
        std::fs::write(&p, &bytes).unwrap();
        let r = file_anim(&p, 32);
        let _ = std::fs::remove_file(&p);
        let r = r.expect("o Windows nao abriu o .ani");
        assert_eq!(r.len(), 3);
        for (i, (f, _)) in r.iter().enumerate() {
            assert_eq!((f.w, f.h, f.hot), (32, 32, (5, 3)));
            let at = (10 * 32 + 10) * 4;
            assert_eq!(f.px[at..at + 4], cores[i], "quadro {i}");
            assert_eq!(f.px[(25 * 32 + 10) * 4 + 3], 0, "sobra transparente");
        }
        assert_eq!(ani_steps(b"nada"), vec![0]);
        assert_eq!(ani_steps(b"RIFF\xff\xff\xff\xffACONanih\xff\xff\xff\xff").len(), 1);
    }
}
