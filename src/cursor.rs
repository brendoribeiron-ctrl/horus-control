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

/// Guarda a imagem escolhida (RGBA vindo da tela).
pub fn save_image(own: bool, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    if w == 0 || h == 0 || w > MAX as u32 || h > MAX as u32 || rgba.len() != (w * h * 4) as usize {
        return Err("imagem invalida".into());
    }
    if rgba.chunks(4).all(|p| p[3] == 0) {
        return Err("a imagem e toda transparente".into());
    }
    let mut out = Vec::with_capacity(rgba.len() + 8);
    out.extend(w.to_le_bytes());
    out.extend(h.to_le_bytes());
    out.extend(rgba);
    write(image_file(own), &out)
}

pub fn has_image(own: bool) -> bool {
    load_image(own).is_some()
}

fn load_image(own: bool) -> Option<Pic> {
    let d = std::fs::read(file(image_file(own))).ok()?;
    let n = |i: usize| d.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let (w, h) = (n(0)?, n(4)?);
    if w == 0 || h == 0 || w > MAX as u32 || h > MAX as u32 || d.len() != 8 + (w * h * 4) as usize {
        return None;
    }
    let px = d[8..].chunks(4).flat_map(|p| {
        let m = |c: u8| (c as u32 * p[3] as u32 / 255) as u8;
        [m(p[2]), m(p[1]), m(p[0]), p[3]]
    }).collect();
    Some(Pic { w: w as i32, h: h as i32, hot: (0, 0), px })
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
fn dress(l: &Look, own: bool, base: &Pic) -> Pic {
    let pct = l.size.clamp(50, 400) as i32;
    if l.kind == "scheme" {
        if let Some(p) = scheme_files(l).first().and_then(|f| file_pic(&f.2, base.w * pct / 100)) {
            return p;
        }
    }
    if l.kind == "image" {
        if let Some(img) = load_image(own) {
            // a imagem cabe no quadrado da seta, sem esticar
            let side = (base.w.max(base.h) * pct / 100).clamp(8, MAX);
            let big = img.w.max(img.h);
            let mut r = resize(&img, img.w * side / big, img.h * side / big);
            r.hot = (((r.w - 1) * l.hot[0].min(100) as i32) / 100, ((r.h - 1) * l.hot[1].min(100) as i32) / 100);
            return r;
        }
    }
    let big = base.w.max(base.h).max(1);
    let pct = pct.min(MAX * 100 / big);
    let p = resize(base, base.w * pct / 100, base.h * pct / 100);
    // imagem sumida: o 2o cursor continua colorido, para nao se confundir com o daqui
    if l.kind == "color" || (!own && l.kind != "win") { tint(&p, l.color) } else { p }
}

// ---------------------------------------------------------------- setas do Windows

/// Seta do sistema como esta agora: desenha em fundo preto e em fundo branco e tira a
/// transparencia da diferenca (funciona com qualquer tipo de cursor).
pub fn capture(id: u32) -> Option<Pic> {
    unsafe { draw(LoadCursorW(None, PCWSTR(id as usize as *const u16)).ok()?) }
}

/// Abre um .cur ou .ani no tamanho pedido (os animados continuam animados).
fn load_file(p: &std::path::Path, size: i32) -> Option<HCURSOR> {
    let size = size.clamp(8, MAX);
    let name = windows::core::HSTRING::from(p.as_os_str());
    unsafe { LoadImageW(None, &name, IMAGE_CURSOR, size, size, LR_LOADFROMFILE).ok().map(|h| HCURSOR(h.0)) }
}

fn file_pic(p: &std::path::Path, size: i32) -> Option<Pic> {
    let c = load_file(p, size)?;
    let pic = draw(c);
    unsafe { let _ = DestroyCursor(c); }
    pic
}

/// Formas do pacote escolhido; vazio se ele sumiu ou nao tem a seta normal.
fn scheme_files(l: &Look) -> Vec<(u32, &'static str, std::path::PathBuf)> {
    let f = crate::pack::files(&l.scheme);
    if f.first().is_some_and(|f| f.0 == ARROW) { f } else { Vec::new() }
}

/// Desenho (primeiro quadro) de um cursor.
fn draw(cur: HCURSOR) -> Option<Pic> {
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
    pct: i32,
    arrow: Option<Pic>, // seta original do Windows
    set: Vec<(u32, Pic)>,
    files: Vec<(u32, std::path::PathBuf)>, // pacote: abre de novo a cada vez, para manter a animacao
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
        let files: Vec<_> = if l.kind == "scheme" { scheme_files(&l).into_iter().map(|f| (f.0, f.2)).collect() } else { Vec::new() };
        let set = if !files.is_empty() {
            Vec::new()
        } else if l.kind == "image" && has_image(true) {
            arrow.iter().map(|a| (ARROW, dress(&l, true, a))).collect()
        } else if l.kind == "color" || l.size != 100 {
            TINTED.iter().filter_map(|&id| capture(id).map(|p| (id, dress(&l, true, &p)))).collect()
        } else {
            Vec::new()
        };
        *g = Some(Ready { stamp: now, arrow, set, files, pct: l.size.clamp(50, 400) as i32 });
    }
    if let Some(r) = g.as_ref() {
        for (id, p) in &r.set {
            unsafe { set_system(*id, p) };
        }
        let size = r.arrow.as_ref().map_or(32, |a| a.w) * r.pct / 100;
        for (id, p) in &r.files {
            if let Some(c) = load_file(p, size) {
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
pub fn picture(own: bool) -> Option<Pic> {
    let l = load();
    Some(dress(if own { &l.own } else { &l.red }, own, &original_arrow()?))
}

/// Todas as formas do pacote, para mostrar na tela: (nome, desenho). Vazio se nao for pacote.
pub fn sheet(own: bool) -> Vec<(&'static str, Pic)> {
    let l = load();
    let l = if own { l.own } else { l.red };
    if l.kind != "scheme" {
        return Vec::new();
    }
    scheme_files(&l).iter().filter_map(|f| file_pic(&f.2, 32 * l.size.clamp(50, 200) as i32 / 100).map(|p| (f.1, p))).collect()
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
}
