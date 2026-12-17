// Horus-control GUI: janela de configuracao + icone na bandeja.
// Ela abre o motor (este mesmo exe, com argumentos) escondido e mostra o que ele diz.



use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Mutex;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

const ID_MODE: i32 = 101;
const ID_IP: i32 = 102;
const ID_PORT: i32 = 103;
const ID_PASS: i32 = 104;
const ID_CANVAS: i32 = 105;
const ID_AUTO: i32 = 106;
const ID_START: i32 = 107;
const ID_STATUS: i32 = 108;
const ID_LOG: i32 = 109;
const ID_EXIT: i32 = 110;
const ID_LBL_IP: i32 = 111;
const ID_LBL_SIDE: i32 = 112;
const ID_LBL_PASS: i32 = 113;
const ID_LBL_PASS2: i32 = 114;
const IDM_OPEN: usize = 201;
const IDM_TOGGLE: usize = 202;
const IDM_QUIT: usize = 203;

const WM_LOG: u32 = WM_APP + 1;
const WM_TRAY: u32 = WM_APP + 2;

static SIDE: AtomicU8 = AtomicU8::new(1); // 0 esq, 1 dir, 2 cima, 3 baixo
static CHILD: Mutex<Option<Child>> = Mutex::new(None);
static LOG_Q: Mutex<Vec<String>> = Mutex::new(Vec::new());
static MAIN: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static SCALE: Mutex<f32> = Mutex::new(1.0);
static BANNER: Mutex<(u8, String)> = Mutex::new((0, String::new()));

fn sc(v: i32) -> i32 {
    (v as f32 * *SCALE.lock().unwrap()).round() as i32
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

pub fn gui_main() -> Result<()> {
    unsafe {
        let _ = SetProcessDPIAware();
        *SCALE.lock().unwrap() = GetDpiForSystem() as f32 / 96.0;
        let hinst = GetModuleHandleW(None)?;

        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(canvas_proc), hInstance: hinst.into(),
            lpszClassName: w!("HorusLayout"), hCursor: LoadCursorW(None, IDC_HAND)?, ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(banner_proc), hInstance: hinst.into(),
            lpszClassName: w!("HorusBanner"), hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default()
        });
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(main_proc), hInstance: hinst.into(), lpszClassName: w!("HorusGui"),
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut _),
            hCursor: LoadCursorW(None, IDC_ARROW)?, hIcon: LoadIconW(None, IDI_APPLICATION)?, ..Default::default()
        });

        let (w, h) = (sc(480), sc(762));
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0), w!("HorusGui"), w!("Horus-control"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            CW_USEDEFAULT, CW_USEDEFAULT, w, h, None, None, Some(hinst.into()), None,
        )?;
        MAIN.store(hwnd.0 as isize, Ordering::SeqCst);

        let autostart_flag = std::env::args().any(|a| a == "--autostart");
        if autostart_flag && !load_config(hwnd).is_empty() {
            start_engine(hwnd);
        } else if !autostart_flag {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- criacao dos controles

unsafe fn mk(hwnd: HWND, class: PCWSTR, text: &str, style: u32, ex: u32, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap();
        let c = CreateWindowExW(
            WINDOW_EX_STYLE(ex), class, &HSTRING::from(text), WINDOW_STYLE(style | WS_CHILD.0 | WS_VISIBLE.0),
            sc(x), sc(y), sc(w), sc(h), Some(hwnd), Some(HMENU(id as isize as *mut _)), Some(hinst.into()), None,
        ).unwrap();
        c
    }
}

/// espaco no topo para as abas (Conexao / Atalhos)
const TOP: i32 = 40;
const ID_TAB: i32 = 120;
// aba Atalhos: 301..=304 caixas de tecla, 311..=314 rotulos, 320 restaurar, 321 notas, 322 titulo
const ID_HK0: i32 = 301;
const ID_HK_RESET: i32 = 320;

/// como mk(), mas abaixo da barra de abas
unsafe fn mkc(hwnd: HWND, class: PCWSTR, text: &str, style: u32, ex: u32, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
    unsafe { mk(hwnd, class, text, style, ex, x, y + TOP, w, h, id) }
}

fn hk_to_ctl(h: HWND, i: usize, hk: crate::engine::Hk) {
    unsafe {
        if let Ok(c) = GetDlgItem(Some(h), ID_HK0 + i as i32) {
            // HKM_SETHOTKEY: byte baixo = tecla, byte alto = modificadores
            // teclas "estendidas" (Insert, Home, setas...) precisam do bit EXT, senao o controle mostra a tecla do teclado numerico
            let ext = if matches!(hk.vk, 0x21..=0x28 | 0x2D | 0x2E) { 8 } else { 0 };
            SendMessageW(c, 0x0401, Some(WPARAM((((hk.mods & 7) | ext) << 8 | (hk.vk & 0xFF)) as usize)), None);
        }
    }
}

fn hk_from_ctl(h: HWND, i: usize) -> crate::engine::Hk {
    unsafe {
        let c = GetDlgItem(Some(h), ID_HK0 + i as i32).unwrap();
        let v = SendMessageW(c, 0x0402, None, None).0 as u32; // HKM_GETHOTKEY
        crate::engine::Hk { mods: (v >> 8) & 7, vk: v & 0xFF }
    }
}

/// ids de todos os controles filhos
unsafe fn all_ids(h: HWND) -> Vec<(i32, HWND)> {
    unsafe {
        let mut v: Vec<(i32, HWND)> = Vec::new();
        let _ = EnumChildWindows(Some(h), Some(collect_child), LPARAM(&mut v as *mut _ as isize));
        v
    }
}

unsafe extern "system" fn collect_child(c: HWND, l: LPARAM) -> BOOL {
    unsafe {
        let v = &mut *(l.0 as *mut Vec<(i32, HWND)>);
        v.push((GetDlgCtrlID(c), c));
        BOOL(1)
    }
}

/// Aba 0 = Conexao, 1 = Atalhos. Mostra so os controles da aba (o resto fica sempre visivel).
unsafe fn show_tab(h: HWND, tab: i32) {
    unsafe {
        for (id, c) in all_ids(h) {
            let hk_tab = (300..=330).contains(&id);
            let always = matches!(id, ID_TAB | ID_STATUS | ID_LOG | ID_START | ID_EXIT | ID_AUTO);
            if !always {
                let _ = ShowWindow(c, if hk_tab == (tab == 1) { SW_SHOW } else { SW_HIDE });
            }
        }
    }
}

unsafe fn create_controls(hwnd: HWND) {
    unsafe {
        let tab = WS_TABSTOP.0;
        let _ = windows::Win32::UI::Controls::InitCommonControlsEx(&windows::Win32::UI::Controls::INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<windows::Win32::UI::Controls::INITCOMMONCONTROLSEX>() as u32,
            dwICC: windows::Win32::UI::Controls::ICC_HOTKEY_CLASS | windows::Win32::UI::Controls::ICC_TAB_CLASSES,
        });

        // barra de abas (so os cabecalhos)
        let tc = mk(hwnd, w!("SysTabControl32"), "", tab | WS_CLIPSIBLINGS.0, 0, 20, 6, 430, 30, ID_TAB);
        for (i, name) in ["Conexao", "Atalhos"].iter().enumerate() {
            let mut txt: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let item = windows::Win32::UI::Controls::TCITEMW {
                mask: windows::Win32::UI::Controls::TCIF_TEXT,
                pszText: PWSTR(txt.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(tc, 0x133E, Some(WPARAM(i)), Some(LPARAM(&item as *const _ as isize))); // TCM_INSERTITEMW
        }

        // ---- aba Atalhos
        mk(hwnd, w!("STATIC"), "Clique numa caixa e aperte as teclas desejadas.", 0, 0, 20, TOP + 4, 430, 22, 322);
        let names = ["Voltar ao PC de origem", "Alternar entre os 2 PCs", "Sair do programa", "Enviar mouse 2 (liga/desliga)", "Segurar: mexe o cursor do outro"];
        for (i, n) in names.iter().enumerate() {
            let y = TOP + 40 + i as i32 * 44;
            mk(hwnd, w!("STATIC"), n, 0, 0, 20, y + 4, 215, 22, 311 + i as i32);
            mk(hwnd, w!("msctls_hotkey32"), "", tab | WS_BORDER.0, 0, 240, y, 210, 26, ID_HK0 + i as i32);
            hk_to_ctl(hwnd, i, crate::engine::DEFAULT_HK[i]);
        }
        mk(hwnd, w!("BUTTON"), "Restaurar padrao", BS_PUSHBUTTON as u32 | tab, 0, 20, TOP + 262, 200, 32, ID_HK_RESET);
        mk(hwnd, w!("STATIC"),
            "Vale ao Parar e Iniciar de novo.\r\nUse Ctrl ou Alt junto, para nao atrapalhar a digitacao.\r\nEmergencia: Ctrl+Alt+End sempre devolve o controle.\r\nSegurar vale no modo 2 cursores (sem Ctrl/Alt).",
            0, 0, 20, TOP + 306, 430, 84, 321);

        mkc(hwnd, w!("STATIC"), "Modo", 0, 0, 20, 20, 90, 22, 0);
        let mode = mkc(hwnd, w!("COMBOBOX"), "", CBS_DROPDOWNLIST as u32 | WS_VSCROLL.0 | tab, 0, 140, 16, 310, 200, ID_MODE);
        for t in ["Vai e volta: teclado + mouse nos 2 PCs", "Receber mouse 2 (este PC tem o monitor)", "Enviar mouse 2 (este PC tem o mouse)", "2 mouses neste PC (mesma tela)", "2 cursores nos 2 PCs (sempre, nos dois sentidos)"] {
            SendMessageW(mode, CB_ADDSTRING, None, Some(LPARAM(HSTRING::from(t).as_ptr() as isize)));
        }
        SendMessageW(mode, CB_SETCURSEL, Some(WPARAM(0)), None);

        mkc(hwnd, w!("STATIC"), "IP do outro PC", 0, 0, 20, 58, 100, 22, ID_LBL_IP);
        mkc(hwnd, w!("EDIT"), "", ES_AUTOHSCROLL as u32 | WS_BORDER.0 | tab, 0, 140, 54, 190, 26, ID_IP);
        mkc(hwnd, w!("STATIC"), "(opcional)", 0, 0, 338, 58, 130, 22, 0);

        mkc(hwnd, w!("STATIC"), "Porta", 0, 0, 20, 96, 90, 22, 0);
        mkc(hwnd, w!("EDIT"), "7777", ES_NUMBER as u32 | WS_BORDER.0 | tab, 0, 140, 92, 80, 26, ID_PORT);

        mkc(hwnd, w!("STATIC"), "Senha", 0, 0, 20, 134, 90, 22, ID_LBL_PASS);
        mkc(hwnd, w!("STATIC"), "(opcional)", 0, 0, 338, 134, 120, 22, ID_LBL_PASS2);
        mkc(hwnd, w!("EDIT"), "", ES_PASSWORD as u32 | ES_AUTOHSCROLL as u32 | WS_BORDER.0 | tab, 0, 140, 130, 190, 26, ID_PASS);

        mkc(hwnd, w!("STATIC"), "Onde fica o outro PC? (clique no lado)", 0, 0, 20, 172, 430, 22, ID_LBL_SIDE);
        mkc(hwnd, w!("HorusLayout"), "", 0, 0, 20, 196, 430, 190, ID_CANVAS);

        mkc(hwnd, w!("BUTTON"), "Iniciar junto com o Windows", BS_AUTOCHECKBOX as u32 | tab, 0, 20, 396, 300, 24, ID_AUTO);
        mkc(hwnd, w!("BUTTON"), "Iniciar", BS_DEFPUSHBUTTON as u32 | tab, 0, 20, 430, 200, 38, ID_START);
        mkc(hwnd, w!("BUTTON"), "Sair do programa", BS_PUSHBUTTON as u32 | tab, 0, 240, 430, 210, 38, ID_EXIT);

        mkc(hwnd, w!("HorusBanner"), "", 0, 0, 20, 476, 430, 92, ID_STATUS);
        mkc(hwnd, w!("EDIT"), "", ES_MULTILINE as u32 | ES_READONLY as u32 | ES_AUTOVSCROLL as u32 | WS_VSCROLL.0 | WS_BORDER.0, 0, 20, 576, 430, 80, ID_LOG);

        // fonte moderna em todos os controles
        let font = CreateFontW(-sc(16), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
        let _ = EnumChildWindows(Some(hwnd), Some(set_font), LPARAM(font.0 as isize));
        show_tab(hwnd, 0);
        let _ = SetFocus(Some(mode));
    }
}

unsafe extern "system" fn set_font(h: HWND, l: LPARAM) -> BOOL {
    unsafe {
        SendMessageW(h, WM_SETFONT, Some(WPARAM(l.0 as usize)), Some(LPARAM(1)));
        BOOL(1)
    }
}

// ---------------------------------------------------------------- janela principal

unsafe extern "system" fn main_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_CREATE => {
                create_controls(h);
                add_tray(h);
                set_banner(h, 0, "Parado");
                load_config(h);
                update_mode_ui(h);
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (w.0 & 0xFFFF) as i32;
                let code = ((w.0 >> 16) & 0xFFFF) as u32;
                match id {
                    ID_START => toggle_engine(h),
                    ID_EXIT => quit(h),
                    ID_MODE if code == CBN_SELCHANGE => update_mode_ui(h),
                    ID_HK_RESET => {
                        for i in 0..5 {
                            hk_to_ctl(h, i, crate::engine::DEFAULT_HK[i]);
                        }
                    }
                    ID_AUTO => set_autostart(is_checked(h, ID_AUTO)),
                    x if x as usize == IDM_OPEN => show_window(h),
                    x if x as usize == IDM_TOGGLE => toggle_engine(h),
                    x if x as usize == IDM_QUIT => quit(h),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_NOTIFY => {
                let nm = &*(l.0 as *const windows::Win32::UI::Controls::NMHDR);
                // TCN_SELCHANGE = -551
                if nm.idFrom == ID_TAB as usize && nm.code == (-551i32) as u32 {
                    let sel = SendMessageW(GetDlgItem(Some(h), ID_TAB).unwrap(), 0x130B, None, None).0 as i32; // TCM_GETCURSEL
                    show_tab(h, sel);
                }
                LRESULT(0)
            }
            WM_LOG => {
                let lines: Vec<String> = std::mem::take(&mut *LOG_Q.lock().unwrap());
                for line in lines {
                    on_engine_line(h, &line);
                }
                LRESULT(0)
            }
            WM_TRAY => {
                match (l.0 & 0xFFFF) as u32 {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => show_window(h),
                    WM_RBUTTONUP => tray_menu(h),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_SYSCOMMAND if (w.0 & 0xFFF0) == SC_MINIMIZE as usize => {
                let _ = ShowWindow(h, SW_HIDE); // minimizar = ir para a bandeja
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = ShowWindow(h, SW_HIDE); // fechar a janela mantem na bandeja
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, w, l),
        }
    }
}

unsafe fn show_window(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_SHOW);
        let _ = ShowWindow(h, SW_RESTORE);
        let _ = SetForegroundWindow(h);
    }
}

unsafe fn quit(h: HWND) {
    unsafe {
        save_config(h);
        stop_engine();
        remove_tray(h);
        let _ = DestroyWindow(h);
    }
}

fn is_checked(h: HWND, id: i32) -> bool {
    unsafe { SendMessageW(GetDlgItem(Some(h), id).unwrap(), BM_GETCHECK, None, None).0 == 1 }
}

fn get_text(h: HWND, id: i32) -> String {
    unsafe {
        let c = GetDlgItem(Some(h), id).unwrap();
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(c, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

fn set_text(h: HWND, id: i32, t: &str) {
    unsafe {
        let _ = SetWindowTextW(GetDlgItem(Some(h), id).unwrap(), &HSTRING::from(t));
    }
}

fn mode_index(h: HWND) -> usize {
    unsafe { SendMessageW(GetDlgItem(Some(h), ID_MODE).unwrap(), CB_GETCURSEL, None, None).0.max(0) as usize }
}

unsafe fn update_mode_ui(h: HWND) {
    unsafe {
        let m = mode_index(h);
        // 0 link: IP opcional, canvas ativo | 1 receber: sem IP | 2 enviar: IP obrigatorio
        // 3 = 2 mouses neste PC: nao usa rede (IP, porta e senha desligados)
        let net = m != 3;
        let _ = EnableWindow(GetDlgItem(Some(h), ID_IP).unwrap(), m != 1 && net);
        let _ = EnableWindow(GetDlgItem(Some(h), ID_PORT).unwrap(), net);
        let _ = EnableWindow(GetDlgItem(Some(h), ID_PASS).unwrap(), net);
        let _ = EnableWindow(GetDlgItem(Some(h), ID_LBL_PASS).unwrap(), net);
        let _ = EnableWindow(GetDlgItem(Some(h), ID_LBL_PASS2).unwrap(), net);
        let _ = EnableWindow(GetDlgItem(Some(h), ID_CANVAS).unwrap(), m == 0);
        let _ = EnableWindow(GetDlgItem(Some(h), ID_LBL_SIDE).unwrap(), m == 0);
        let _ = InvalidateRect(GetDlgItem(Some(h), ID_CANVAS).ok(), None, true);
    }
}

// ---------------------------------------------------------------- canvas do layout

unsafe extern "system" fn canvas_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                let enabled = IsWindowEnabled(h).as_bool();
                let (cw, ch) = (rc.right, rc.bottom);

                let bg = CreateSolidBrush(rgb(250, 250, 252));
                FillRect(dc, &rc, bg);
                let _ = DeleteObject(bg.into());
                let border = CreatePen(PS_SOLID, 1, rgb(200, 200, 208));
                let old_pen = SelectObject(dc, border.into());
                let nb = GetStockObject(NULL_BRUSH);
                let old_b = SelectObject(dc, nb);
                let _ = Rectangle(dc, 0, 0, cw, ch);
                SelectObject(dc, old_pen);
                SelectObject(dc, old_b);
                let _ = DeleteObject(border.into());

                let (bw, bh, gap) = (sc(110), sc(56), sc(8));
                let (cx, cy) = (cw / 2 - bw / 2, ch / 2 - bh / 2);
                let side = SIDE.load(Ordering::SeqCst);
                let (ox, oy) = match side {
                    0 => (cx - bw - gap, cy),
                    1 => (cx + bw + gap, cy),
                    2 => (cx, cy - bh - gap),
                    _ => (cx, cy + bh + gap),
                };
                let (c_this, c_other) = if enabled {
                    (rgb(60, 66, 80), rgb(0, 120, 212))
                } else {
                    (rgb(170, 170, 176), rgb(200, 200, 206))
                };
                draw_box(dc, cx, cy, bw, bh, c_this, "ESTE PC");
                draw_box(dc, ox, oy, bw, bh, c_other, "OUTRO PC");
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if !IsWindowEnabled(h).as_bool() {
                    return LRESULT(0);
                }
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                let x = (l.0 & 0xFFFF) as i16 as f32 - rc.right as f32 / 2.0;
                let y = ((l.0 >> 16) & 0xFFFF) as i16 as f32 - rc.bottom as f32 / 2.0;
                let side = if (x.abs() / rc.right as f32) > (y.abs() / rc.bottom as f32) {
                    if x < 0.0 { 0 } else { 1 }
                } else if y < 0.0 { 2 } else { 3 };
                SIDE.store(side, Ordering::SeqCst);
                let _ = InvalidateRect(Some(h), None, true);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, w, l),
        }
    }
}

unsafe fn draw_box(dc: HDC, x: i32, y: i32, w: i32, h: i32, color: COLORREF, label: &str) {
    unsafe {
        let br = CreateSolidBrush(color);
        let pen = CreatePen(PS_NULL, 0, color);
        let ob = SelectObject(dc, br.into());
        let op = SelectObject(dc, pen.into());
        let _ = RoundRect(dc, x, y, x + w, y + h, sc(10), sc(10));
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(br.into());
        let _ = DeleteObject(pen.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, rgb(255, 255, 255));
        let mut rc = RECT { left: x, top: y, right: x + w, bottom: y + h };
        let mut t: Vec<u16> = label.encode_utf16().collect();
        DrawTextW(dc, &mut t, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}

// ---------------------------------------------------------------- motor (processo filho)

unsafe fn toggle_engine(h: HWND) {
    unsafe {
        if CHILD.lock().unwrap().is_some() {
            stop_engine();
            set_banner(h, 0, "Parado");
            set_text(h, ID_START, "Iniciar");
            append_log(h, "[gui] parado");
        } else {
            save_config(h);
            start_engine(h);
        }
    }
}

fn stop_engine() {
    if let Some(mut c) = CHILD.lock().unwrap().take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

unsafe fn start_engine(h: HWND) {
    unsafe {
        let mode = mode_index(h);
        let ip = get_text(h, ID_IP).trim().to_string();
        let port = get_text(h, ID_PORT).trim().to_string();
        let pass = get_text(h, ID_PASS);
        if mode == 2 && ip.is_empty() {
            set_banner(h, 3, "Neste modo e preciso informar o IP do outro PC (rode ipconfig nele e use o IPv4).");
            return;
        }
        let hks: Vec<_> = (0..5).map(|i| hk_from_ctl(h, i)).collect();
        for i in 0..5 {
            for j in (i + 1)..5 {
                if hks[i] == hks[j] && hks[i].vk != 0 {
                    set_banner(h, 3, &format!("Dois atalhos estao iguais ({}). Mude um deles na aba Atalhos.", crate::engine::hk_name(hks[i])));
                    return;
                }
            }
        }
        let port = if port.is_empty() { "7777".to_string() } else { port };
        let side = ["left", "right", "top", "bottom"][SIDE.load(Ordering::SeqCst) as usize % 4];
        let args: Vec<String> = match mode {
            0 => {
                let mut a = vec!["link".into(), port.clone(), "-".into(), side.into()];
                if !ip.is_empty() { a.push(ip.clone()); }
                a
            }
            1 => vec!["receive".into(), port.clone(), "-".into()],
            2 => vec!["send".into(), ip.clone(), port.clone(), "-".into()],
            4 => {
                let mut a = vec!["dual".into(), port.clone(), "-".into()];
                if !ip.is_empty() { a.push(ip.clone()); }
                a
            }
            _ => vec!["local".into()], // 2 mouses neste PC
        };
        // o proprio executavel, com argumentos, roda como motor
        let Ok(exe) = std::env::current_exe() else {
            set_banner(h, 3, "Nao consegui localizar o proprio executavel para iniciar o motor.");
            return;
        };
        let child = Command::new(exe)
            .args(&args)
            .env("HORUS_PASSWORD", &pass)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .spawn();
        match child {
            Ok(mut c) => {
                let out = c.stdout.take();
                let err = c.stderr.take();
                *CHILD.lock().unwrap() = Some(c);
                let hw = h.0 as isize;
                let readers = [
                    out.map(|o| Box::new(o) as Box<dyn std::io::Read + Send>),
                    err.map(|e| Box::new(e) as Box<dyn std::io::Read + Send>),
                ];
                for (i, r) in readers.into_iter().flatten().enumerate() {
                    std::thread::spawn(move || {
                        for line in BufReader::new(r).lines().map_while(|l| l.ok()) {
                            LOG_Q.lock().unwrap().push(line);
                            let _ = PostMessageW(Some(HWND(hw as *mut _)), WM_LOG, WPARAM(0), LPARAM(0));
                        }
                        // o motor fechou sozinho (nao foi o botao Parar, que ja limpou CHILD)
                        if i == 0 && CHILD.lock().unwrap().is_some() {
                            LOG_Q.lock().unwrap().push("[erro] O motor parou inesperadamente. Veja o registro acima.".into());
                            let _ = PostMessageW(Some(HWND(hw as *mut _)), WM_LOG, WPARAM(0), LPARAM(0));
                        }
                    });
                }
                set_text(h, ID_START, "Parar");
                set_banner(h, 1, if mode == 3 {
                    "Aperte o botao do MEIO no mouse que sera o mouse 2"
                } else if mode == 1 || ((mode == 0 || mode == 4) && ip.is_empty()) {
                    "Aguardando o outro PC conectar..."
                } else {
                    "Conectando ao outro PC..."
                });
                if pass.is_empty() && mode != 3 {
                    append_log(h, "[gui] aviso: sem senha. So PCs da rede local conseguem conectar.");
                }
                append_log(h, "[gui] iniciado");
            }
            Err(e) => set_banner(h, 3, &format!("Falha ao iniciar o motor: {e}")),
        }
    }
}

unsafe fn on_engine_line(h: HWND, line: &str) {
    unsafe {
        append_log(h, line);
        let cur = BANNER.lock().unwrap().0;
        if let Some(motivo) = line.strip_prefix("[erro] ") {
            // erro: faixa vermelha com o motivo e o que fazer
            set_banner(h, 3, motivo);
            if motivo.starts_with("O motor parou") {
                stop_engine();
                set_text(h, ID_START, "Iniciar");
            }
        } else if line.contains("pareado") {
            set_banner(h, 2, "CONECTADO ao outro PC");
        } else if let Some(aviso) = line.strip_prefix("[aviso] Conectado, mas") {
            set_banner(h, 1, &format!("Conectado, mas{aviso}"));
        } else if line.contains("controlando o OUTRO PC") {
            let volta = line.split("Volte com: ").nth(1).unwrap_or("Ctrl+Alt+End");
            set_banner(h, 4, &format!("Controlando o OUTRO PC. Para voltar: {volta}"));
        } else if line.contains("controle de volta") || line.contains("controle devolvido") {
            set_banner(h, 2, "CONECTADO. O controle esta neste PC");
        } else if line.contains("desconectado") {
            // nao apaga uma falha vermelha ja mostrada (ex.: senha errada)
            if cur != 3 {
                set_banner(h, 1, "Conexao perdida. Tentando de novo...");
            }
        } else if line.contains("aguardando conexao") {
            set_banner(h, 1, "Aguardando o outro PC conectar...");
        } else if line.contains("Mouse 2 definido") {
            set_banner(h, 2, "Mouse 2 ATIVO (cursor vermelho na tela)");
        }
    }
}

// ---------------------------------------------------------------- faixa de status

/// kind: 0 parado (cinza), 1 espera (amarelo), 2 sucesso (verde), 3 erro (vermelho), 4 controlando (azul)
fn set_banner(h: HWND, kind: u8, text: &str) {
    let changed = {
        let mut b = BANNER.lock().unwrap();
        let ch = b.0 != kind;
        *b = (kind, text.to_string());
        ch
    };
    unsafe {
        let _ = InvalidateRect(GetDlgItem(Some(h), ID_STATUS).ok(), None, true);
        update_tray_tip(h, text);
        // com a janela escondida, avisa pela bandeja quando conecta ou falha
        if changed && (kind == 2 || kind == 3) && !IsWindowVisible(h).as_bool() {
            let title = if kind == 2 { "Horus-control: conectado" } else { "Horus-control: erro" };
            balloon(h, title, text, kind == 3);
        }
    }
}

unsafe fn balloon(h: HWND, title: &str, text: &str, error: bool) {
    unsafe {
        let mut nid = tray_data(h, "");
        nid.uFlags = NIF_INFO;
        let t: Vec<u16> = title.encode_utf16().take(63).collect();
        nid.szInfoTitle[..t.len()].copy_from_slice(&t);
        let b: Vec<u16> = text.encode_utf16().take(255).collect();
        nid.szInfo[..b.len()].copy_from_slice(&b);
        nid.dwInfoFlags = if error { NIIF_ERROR } else { NIIF_INFO };
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

unsafe extern "system" fn banner_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if m != WM_PAINT {
            return DefWindowProcW(h, m, w, l);
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        let (kind, text) = BANNER.lock().unwrap().clone();
        let color = match kind {
            0 => rgb(110, 114, 125),
            1 => rgb(205, 130, 0),
            2 => rgb(22, 150, 70),
            3 => rgb(200, 40, 40),
            _ => rgb(0, 120, 212),
        };
        let null_pen = CreatePen(PS_NULL, 0, color);
        let brush = CreateSolidBrush(color);
        let white = CreateSolidBrush(rgb(255, 255, 255));
        let old_pen = SelectObject(dc, null_pen.into());
        let old_brush = SelectObject(dc, brush.into());
        let _ = RoundRect(dc, 0, 0, rc.right, rc.bottom, sc(12), sc(12));

        // icone: circulo branco com a marca na cor da faixa
        let d = sc(38);
        let (ix, iy) = (sc(14), (rc.bottom - d) / 2);
        SelectObject(dc, white.into());
        let _ = Ellipse(dc, ix, iy, ix + d, iy + d);
        let px = |p: i32| ix + d * p / 100;
        let py = |p: i32| iy + d * p / 100;
        match kind {
            2 | 3 => {
                let pen = CreatePen(PS_SOLID, sc(4), color);
                SelectObject(dc, pen.into());
                if kind == 2 {
                    // visto
                    let _ = MoveToEx(dc, px(26), py(52), None);
                    let _ = LineTo(dc, px(43), py(68));
                    let _ = LineTo(dc, px(76), py(33));
                } else {
                    // X
                    let _ = MoveToEx(dc, px(31), py(31), None);
                    let _ = LineTo(dc, px(69), py(69));
                    let _ = MoveToEx(dc, px(69), py(31), None);
                    let _ = LineTo(dc, px(31), py(69));
                }
                SelectObject(dc, null_pen.into());
                let _ = DeleteObject(pen.into());
            }
            1 => {
                // tres pontinhos (aguardando)
                SelectObject(dc, brush.into());
                for i in 0..3 {
                    let cx = px(24 + i * 26);
                    let r = d * 7 / 100 + 1;
                    let _ = Ellipse(dc, cx - r, py(50) - r, cx + r, py(50) + r);
                }
            }
            4 => {
                // seta para a direita (controlando o outro PC)
                SelectObject(dc, brush.into());
                let tri = [POINT { x: px(36), y: py(28) }, POINT { x: px(36), y: py(72) }, POINT { x: px(74), y: py(50) }];
                let _ = Polygon(dc, &tri);
            }
            _ => {
                // pausa (parado)
                SelectObject(dc, brush.into());
                let _ = Rectangle(dc, px(32), py(28), px(45), py(72));
                let _ = Rectangle(dc, px(55), py(28), px(68), py(72));
            }
        }
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        let _ = DeleteObject(null_pen.into());
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(white.into());

        // texto branco, centralizado na vertical
        let font = CreateFontW(-sc(13), 0, 0, 0, 700, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY, 0, w!("Segoe UI"));
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, rgb(255, 255, 255));
        let mut t: Vec<u16> = text.encode_utf16().collect();
        let left = ix + d + sc(14);
        let width = rc.right - left - sc(12);
        let mut calc = RECT { left: 0, top: 0, right: width, bottom: 0 };
        DrawTextW(dc, &mut t, &mut calc, DT_CALCRECT | DT_WORDBREAK);
        let th = calc.bottom.min(rc.bottom - sc(8));
        let top = (rc.bottom - th) / 2;
        let mut draw = RECT { left, top, right: left + width, bottom: top + th };
        DrawTextW(dc, &mut t, &mut draw, DT_WORDBREAK);
        SelectObject(dc, old_font);
        let _ = DeleteObject(font.into());
        let _ = EndPaint(h, &ps);
        LRESULT(0)
    }
}

fn append_log(h: HWND, line: &str) {
    unsafe {
        let log = GetDlgItem(Some(h), ID_LOG).unwrap();
        let len = GetWindowTextLengthW(log);
        let _ = SendMessageW(log, 0x00B1u32, Some(WPARAM(len as usize)), Some(LPARAM(len as isize)));
        let t = HSTRING::from(format!("{line}\r\n"));
        let _ = SendMessageW(log, 0x00C2u32, Some(WPARAM(0)), Some(LPARAM(t.as_ptr() as isize)));
    }
}

// ---------------------------------------------------------------- bandeja

fn tray_data(h: HWND, tip: &str) -> NOTIFYICONDATAW {
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: h, uID: 1, uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP, uCallbackMessage: WM_TRAY,
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
            ..Default::default()
        };
        let t: Vec<u16> = format!("Horus-control - {tip}").encode_utf16().take(127).collect();
        nid.szTip[..t.len()].copy_from_slice(&t);
        nid
    }
}

unsafe fn add_tray(h: HWND) {
    unsafe { let _ = Shell_NotifyIconW(NIM_ADD, &tray_data(h, "Parado")); }
}

fn update_tray_tip(h: HWND, tip: &str) {
    unsafe { let _ = Shell_NotifyIconW(NIM_MODIFY, &tray_data(h, tip)); }
}

unsafe fn remove_tray(h: HWND) {
    unsafe { let _ = Shell_NotifyIconW(NIM_DELETE, &tray_data(h, "")); }
}

unsafe fn tray_menu(h: HWND) {
    unsafe {
        let menu = CreatePopupMenu().unwrap();
        let running = CHILD.lock().unwrap().is_some();
        let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN, w!("Abrir"));
        let _ = AppendMenuW(menu, MF_STRING, IDM_TOGGLE, if running { w!("Parar") } else { w!("Iniciar") });
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, IDM_QUIT, w!("Sair"));
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(h);
        let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, p.x, p.y, Some(0), h, None);
        let _ = DestroyMenu(menu);
    }
}

// ---------------------------------------------------------------- configuracao e autostart

fn config_path() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    std::path::Path::new(&base).join("horus-control").join("config.ini")
}

const HK_KEYS: [&str; 5] = ["hk_ret", "hk_switch", "hk_quit", "hk_send", "hk_hold"];

fn save_config(h: HWND) {
    let p = config_path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let txt = format!(
        "mode={}\nip={}\nport={}\npass={}\nside={}\nauto={}\n",
        mode_index(h), get_text(h, ID_IP), get_text(h, ID_PORT), get_text(h, ID_PASS),
        SIDE.load(Ordering::SeqCst), is_checked(h, ID_AUTO) as u8
    );
    let mut txt = txt;
    for (i, key) in HK_KEYS.iter().enumerate() {
        let hk = hk_from_ctl(h, i);
        txt += &format!("{key}={}:{}\n", hk.mods, hk.vk);
    }
    let _ = std::fs::write(p, txt);
}

/// devolve a senha carregada (vazia = sem configuracao salva)
fn load_config(h: HWND) -> String {
    let Ok(txt) = std::fs::read_to_string(config_path()) else { return String::new() };
    let mut pass = String::new();
    for line in txt.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        unsafe {
            match k {
                "mode" => {
                    let i = v.parse::<usize>().unwrap_or(0).min(4);
                    SendMessageW(GetDlgItem(Some(h), ID_MODE).unwrap(), CB_SETCURSEL, Some(WPARAM(i)), None);
                }
                "ip" => set_text(h, ID_IP, v),
                "port" => set_text(h, ID_PORT, v),
                "pass" => { set_text(h, ID_PASS, v); pass = v.to_string(); }
                "side" => SIDE.store(v.parse::<u8>().unwrap_or(1).min(3), Ordering::SeqCst),
                "auto" => {
                    SendMessageW(GetDlgItem(Some(h), ID_AUTO).unwrap(), BM_SETCHECK, Some(WPARAM((v == "1") as usize)), None);
                }
                other => {
                    if let Some(i) = HK_KEYS.iter().position(|x| *x == other) {
                        if let Some((m, vk)) = v.split_once(':') {
                            if let (Ok(m), Ok(vk)) = (m.parse::<u32>(), vk.parse::<u32>()) {
                                if vk != 0 {
                                    hk_to_ctl(h, i, crate::engine::Hk { mods: m & 7, vk });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    unsafe {
        update_mode_ui(h);
        let _ = InvalidateRect(GetDlgItem(Some(h), ID_CANVAS).ok(), None, true);
    }
    pass
}

fn set_autostart(on: bool) {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"), Some(0), KEY_SET_VALUE, &mut key).is_err() {
            return;
        }
        if on {
            if let Ok(exe) = std::env::current_exe() {
                let cmd = format!("\"{}\" --autostart", exe.display());
                let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
                let _ = RegSetValueExW(key, w!("HorusControl"), None, REG_SZ, Some(bytes));
            }
        } else {
            let _ = RegDeleteValueW(key, w!("HorusControl"));
        }
        let _ = RegCloseKey(key);
    }
}
