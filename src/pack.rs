// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Pacotes de cursores: os esquemas ja instalados no Windows e os pacotes baixados (um .inf com os
// .cur/.ani, ou so os arquivos numa pasta). O .inf e apenas lido, nunca executado, e os cursores
// sao copiados para a pasta do Horus: nada e instalado no Windows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use windows::Win32::System::Registry::*;
use windows::core::{PCWSTR, w};

/// As formas, na ordem dos esquemas do Windows: (id do cursor, nome no registro, nome na tela).
pub const ROLES: [(u32, &str, &str); 15] = [
    (32512, "Arrow", "Normal"),
    (32651, "Help", "Ajuda"),
    (32650, "AppStarting", "Trabalhando"),
    (32514, "Wait", "Ocupado"),
    (32515, "Crosshair", "Precisao"),
    (32513, "IBeam", "Texto"),
    (32631, "NWPen", "Caneta"),
    (32648, "No", "Indisponivel"),
    (32645, "SizeNS", "Vertical"),
    (32644, "SizeWE", "Horizontal"),
    (32642, "SizeNWSE", "Diagonal 1"),
    (32643, "SizeNESW", "Diagonal 2"),
    (32646, "SizeAll", "Mover"),
    (32516, "UpArrow", "Alternativo"),
    (32649, "Hand", "Link"),
];

/// Pedacos de nome de arquivo que dizem a forma, para pacotes sem .inf. Vale a primeira que bater,
/// entao as mais especificas vem antes (ex.: "help select" antes de "select").
const HINTS: &[(usize, &[&str])] = &[
    (1, &["help", "ajuda"]),
    (2, &["working", "appstarting", "background", "segundo plano", "trabalhando"]),
    (3, &["busy", "wait", "loading", "ocupado", "carregando"]),
    (4, &["precision", "cross", "precis"]),
    (5, &["ibeam", "beam", "text"]),
    (6, &["handwriting", "nwpen", "pen", "escrita", "caneta"]),
    (7, &["unavail", "forbidden", "not allowed", "sizeno", "indispon"]),
    (10, &["nwse", "dgn1", "diagonal1", "diagonal 1", "diagonal resize 1", "diag1"]),
    (11, &["nesw", "dgn2", "diagonal2", "diagonal 2", "diagonal resize 2", "diag2"]),
    (8, &["vert", "sizens", "size ns", "_ns"]),
    (9, &["horz", "horiz", "sizewe", "size we", "_ew", "_we"]),
    (12, &["move", "sizeall", "size all", "mover"]),
    (13, &["alternat", "uparrow", "_up"]),
    (14, &["link", "hand", "mao"]),
    (0, &["arrow", "normal", "pointer", "default", "seta", "cursor"]),
];

type Files = HashMap<usize, PathBuf>; // forma (posicao em ROLES) -> arquivo

fn packs_dir() -> PathBuf {
    crate::ui::config_path().with_file_name("cursores")
}

#[derive(Serialize)]
pub struct Item {
    id: String,
    name: String,
    mine: bool, // adicionado no Horus (da para remover)
}

fn reg_schemes() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let places = [
        (HKEY_CURRENT_USER, w!("Control Panel\\Cursors\\Schemes")),
        (HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Control Panel\\Cursors\\Schemes")),
    ];
    for (root, path) in places {
        unsafe {
            let mut key = HKEY::default();
            if RegOpenKeyExW(root, path, Some(0), KEY_READ, &mut key).is_err() {
                continue;
            }
            let (mut name, mut data) = (vec![0u16; 1024], vec![0u16; 16384]);
            for i in 0..500 {
                let mut n = name.len() as u32;
                let mut len = (data.len() * 2) as u32;
                let r = RegEnumValueW(key, i, Some(windows::core::PWSTR(name.as_mut_ptr())), &mut n, None, None, Some(data.as_mut_ptr() as *mut u8), Some(&mut len));
                if r == windows::Win32::Foundation::ERROR_NO_MORE_ITEMS {
                    break;
                }
                if r.is_err() || n == 0 {
                    continue;
                }
                let title = String::from_utf16_lossy(&name[..n as usize]);
                let list = String::from_utf16_lossy(&data[..len as usize / 2]).trim_end_matches('\0').to_string();
                if !out.iter().any(|(t, _)| *t == title) {
                    out.push((title, list));
                }
            }
            let _ = RegCloseKey(key);
        }
    }
    out
}

/// Troca %SystemRoot% e outras variaveis do ambiente.
fn expand(p: &str) -> String {
    let mut out = String::new();
    let mut parts = p.split('%');
    out.push_str(parts.next().unwrap_or(""));
    let rest: Vec<&str> = parts.collect();
    let mut i = 0;
    while i < rest.len() {
        if i + 1 < rest.len() {
            if let Ok(v) = std::env::var(rest[i]) {
                out.push_str(&v);
                out.push_str(rest[i + 1]);
                i += 2;
                continue;
            }
        }
        out.push('%');
        out.push_str(rest[i]);
        i += 1;
    }
    out
}

/// Pacotes adicionados e, depois, os esquemas instalados no Windows.
pub fn list() -> Vec<Item> {
    let mut mine: Vec<String> = std::fs::read_dir(packs_dir())
        .map(|d| d.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    mine.sort_by_key(|n| n.to_lowercase());
    let mut v: Vec<Item> = mine.into_iter().map(|n| Item { id: format!("pack:{n}"), name: n, mine: true }).collect();
    v.extend(reg_schemes().into_iter().filter(|(_, l)| scheme_files(l).contains_key(&0)).map(|(n, _)| Item { id: format!("win:{n}"), name: n, mine: false }));
    v
}

fn scheme_files(list: &str) -> Files {
    list.split(',')
        .take(ROLES.len())
        .enumerate()
        .map(|(i, p)| (i, PathBuf::from(expand(p.trim().trim_matches('"')))))
        .filter(|(_, p)| is_cursor(p))
        .collect()
}

/// Arquivos do pacote escolhido: (id do cursor, nome da forma, arquivo).
pub fn files(id: &str) -> Vec<(u32, &'static str, PathBuf)> {
    let found: Files = if let Some(n) = id.strip_prefix("win:") {
        reg_schemes().iter().find(|(t, _)| t == n).map(|(_, l)| scheme_files(l)).unwrap_or_default()
    } else if let Some(d) = id.strip_prefix("pack:").and_then(pack_dir) {
        (0..ROLES.len())
            .filter_map(|i| ["cur", "ani"].iter().map(|e| d.join(ROLES[i].1).with_extension(e)).find(|p| is_cursor(p)).map(|p| (i, p)))
            .collect()
    } else {
        Files::new()
    };
    (0..ROLES.len()).filter_map(|i| found.get(&i).map(|p| (ROLES[i].0, ROLES[i].2, p.clone()))).collect()
}

/// Pasta de um pacote adicionado (o nome nunca pode sair da pasta do Horus).
fn pack_dir(name: &str) -> Option<PathBuf> {
    (!name.is_empty() && clean_name(name) == name).then(|| packs_dir().join(name))
}

fn clean_name(n: &str) -> String {
    let s: String = n.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { ' ' } else { c }).take(60).collect();
    s.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string()
}

/// E mesmo um .cur ou .ani? (confere o comeco do arquivo, nao so o nome)
fn is_cursor(p: &Path) -> bool {
    use std::io::Read;
    let mut b = [0u8; 12];
    let small = std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() < 20_000_000);
    small && std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok() && (b[..4] == [0, 0, 2, 0] || (&b[..4] == b"RIFF" && &b[8..] == b"ACON"))
}

pub fn remove(id: &str) -> Result<(), String> {
    let d = id.strip_prefix("pack:").and_then(pack_dir).ok_or("so da para remover pacotes adicionados no Horus")?;
    std::fs::remove_dir_all(&d).map_err(|e| format!("nao consegui remover: {e}"))
}

/// Adiciona um pacote a partir do .inf (ou de qualquer cursor da pasta). Devolve o id.
pub fn import(chosen: &Path) -> Result<String, String> {
    let dir = chosen.parent().ok_or("pasta desconhecida")?;
    let mut all = Vec::new();
    collect(dir, 0, &mut all);
    let is_inf = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("inf"));
    let infs: Vec<PathBuf> = if is_inf(chosen) { vec![chosen.into()] } else { all.iter().filter(|p| is_inf(p)).cloned().collect() };
    let cursors: Vec<PathBuf> = all.iter().filter(|p| is_cursor(p)).cloned().collect();
    if cursors.is_empty() {
        return Err("Nao achei cursores (.cur ou .ani) nessa pasta. Se o pacote veio em .zip, extraia tudo primeiro.".into());
    }
    let mut name = String::new();
    let mut found = Files::new();
    for inf in infs {
        let Ok(raw) = std::fs::read(&inf) else { continue };
        let (n, map) = parse_inf(&decode(&raw));
        for (role, file) in map {
            if let Some(p) = cursors.iter().find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(&file))) {
                found.entry(role).or_insert_with(|| p.clone());
            }
        }
        if !found.is_empty() {
            name = n;
            break;
        }
    }
    if found.is_empty() {
        found = guess(&cursors);
    }
    if !found.contains_key(&0) {
        return Err("Nao descobri qual arquivo e a seta normal. Escolha o arquivo .inf do pacote, se ele tiver um.".into());
    }
    let mut title = clean_name(&name);
    if title.is_empty() {
        title = clean_name(&dir.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default());
    }
    if title.is_empty() {
        title = "Pacote".into();
    }
    let dest = packs_dir().join(&title);
    // copia para uma pasta nova e troca no fim: um erro no meio nao estraga o pacote que ja existia
    let tmp = packs_dir().with_file_name("cursores.tmp");
    let _ = std::fs::remove_dir_all(&tmp);
    let copy = || -> std::io::Result<()> {
        std::fs::create_dir_all(&tmp)?;
        std::fs::create_dir_all(packs_dir())?;
        for (role, p) in &found {
            let mut head = [0u8; 4];
            std::io::Read::read_exact(&mut std::fs::File::open(p)?, &mut head)?;
            std::fs::copy(p, tmp.join(ROLES[*role].1).with_extension(if &head == b"RIFF" { "ani" } else { "cur" }))?;
        }
        if dest.exists() {
            std::fs::remove_dir_all(&dest)?;
        }
        std::fs::rename(&tmp, &dest)
    };
    if let Err(e) = copy() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(format!("nao consegui copiar o pacote: {e}"));
    }
    Ok(format!("pack:{title}"))
}

/// Arquivos da pasta e das subpastas proximas (ha pacotes com os cursores numa subpasta).
fn collect(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for p in rd.flatten().map(|e| e.path()).take(2000) {
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if p.is_dir() {
            dirs.push(p);
        } else if ["cur", "ani", "inf"].contains(&ext.as_str()) {
            files.push(p);
        }
    }
    files.sort();
    out.append(&mut files);
    // a pasta escolhida ja tem os cursores: nao mistura com outras versoes nas subpastas
    if depth < 2 && !out.iter().any(|p| is_cursor(p)) {
        dirs.sort();
        for d in dirs.iter().take(50) {
            collect(d, depth + 1, out);
        }
    }
}

fn guess(cursors: &[PathBuf]) -> Files {
    let mut out = Files::new();
    for p in cursors {
        let n = p.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        if let Some((role, _)) = HINTS.iter().find(|(_, h)| h.iter().any(|h| n.contains(h))) {
            out.entry(*role).or_insert_with(|| p.clone());
        }
    }
    if cursors.len() == 1 {
        out.entry(0).or_insert_with(|| cursors[0].clone());
    }
    out
}

fn decode(raw: &[u8]) -> String {
    match raw {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8(raw.to_vec()).unwrap_or_else(|_| raw.iter().map(|b| *b as char).collect()),
    }
}

/// Campos de uma linha do .inf, separados por virgula fora de aspas.
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut q = false;
    for c in line.chars() {
        match c {
            '"' => q = !q,
            ',' if !q => out.push(String::new()),
            ';' if !q => break, // comentario
            c => out.last_mut().unwrap().push(c),
        }
    }
    out.iter().map(|f| f.trim().to_string()).collect()
}

/// Nome do esquema e o arquivo de cada forma, lidos das linhas de registro do .inf.
fn parse_inf(text: &str) -> (String, HashMap<usize, String>) {
    let text = text.replace("\r\n", "\n").replace("\\\n", ""); // barra no fim = a linha continua
    let mut strings: HashMap<String, String> = HashMap::new();
    let mut section = String::new();
    for l in text.lines().map(str::trim) {
        if let Some(s) = l.strip_prefix('[') {
            section = s.split(']').next().unwrap_or("").to_lowercase();
        } else if section == "strings" {
            if let Some((k, v)) = l.split_once('=') {
                strings.insert(k.trim().to_lowercase(), fields(v).join(","));
            }
        }
    }
    let subst = |s: &str| {
        let mut s = s.to_string();
        for _ in 0..3 {
            for (k, v) in &strings {
                let key = format!("%{k}%");
                while let Some(i) = s.to_ascii_lowercase().find(&key) {
                    if v.to_lowercase().contains(&key) {
                        break;
                    }
                    s.replace_range(i..i + key.len(), v);
                }
            }
        }
        s
    };
    let base = |p: &str| p.trim().trim_matches('"').rsplit(['\\', '/']).next().unwrap_or("").trim().to_string();
    let (mut name, mut map) = (String::new(), HashMap::new());
    for l in text.lines().map(str::trim) {
        let f = fields(l);
        if f.len() < 5 || !f[0].eq_ignore_ascii_case("hkcu") && !f[0].eq_ignore_ascii_case("hklm") {
            continue;
        }
        let key = subst(&f[1]).to_lowercase();
        let value = subst(&f[2]);
        if key.ends_with("cursors\\schemes") {
            if name.is_empty() {
                name = value;
            }
            for (i, p) in subst(&f[4..].join(",")).split(',').take(ROLES.len()).enumerate() {
                if !base(p).is_empty() {
                    map.entry(i).or_insert_with(|| base(p));
                }
            }
        } else if key.ends_with("control panel\\cursors") {
            if let Some(i) = ROLES.iter().position(|r| r.1.eq_ignore_ascii_case(&value)) {
                map.entry(i).or_insert_with(|| base(&subst(&f[4])));
            } else if value.is_empty() && name.is_empty() {
                name = subst(&f[4]);
            }
        }
    }
    (name, map)
}

/// Janela do Windows para escolher o .inf ou um cursor do pacote. None = cancelou.
pub fn pick() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var_os("HORUS_TEST_PACK") {
        return Some(p.into());
    }
    use windows::Win32::UI::Controls::Dialogs::*;
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let mut buf = vec![0u16; 4096];
    let filter: Vec<u16> = "Pacote de cursores (*.inf, *.cur, *.ani)\0*.inf;*.cur;*.ani\0\0".encode_utf16().collect();
    let title: Vec<u16> = "Escolha o .inf do pacote (ou qualquer cursor da pasta)\0".encode_utf16().collect();
    unsafe {
        let mut o = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: GetForegroundWindow(),
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrTitle: PCWSTR(title.as_ptr()),
            lpstrFile: windows::core::PWSTR(buf.as_mut_ptr()),
            nMaxFile: buf.len() as u32,
            Flags: OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | OFN_EXPLORER,
            ..Default::default()
        };
        if !GetOpenFileNameW(&mut o).as_bool() {
            return None;
        }
    }
    let n = buf.iter().position(|c| *c == 0).unwrap_or(0);
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..n])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inf_com_esquema() {
        let t = "[Version]\r\nsignature=\"$CHICAGO$\"\r\n[Scheme.Reg]\r\nHKCU,\"Control Panel\\Cursors\\Schemes\",\"%SCHEME_NAME%\",,\"%10%\\%CUR_DIR%\\%pointer%,%10%\\%CUR_DIR%\\%help%,,%10%\\%CUR_DIR%\\%busy%\"\r\n[Strings]\r\nCUR_DIR = \"Cursors\\Meu\"\r\nSCHEME_NAME = \"Meu Pacote, v2\"\r\npointer = \"Seta 1.cur\" ; comentario\r\nhelp=ajuda.cur\r\nbusy = \"b.ani\"\r\n";
        let (n, m) = parse_inf(t);
        assert_eq!(n, "Meu Pacote, v2");
        assert_eq!((m[&0].as_str(), m[&1].as_str(), m[&3].as_str(), m.len()), ("Seta 1.cur", "ajuda.cur", "b.ani", 3));
    }

    #[test]
    fn inf_uma_linha_por_forma() {
        let (n, m) = parse_inf("[Reg]\nHKCU,\"Control Panel\\Cursors\",,0x20000,\"Azul\"\nHKCU,\"Control Panel\\Cursors\",Hand,0x20000,\"%10%\\Cursors\\Azul\\mao.cur\"\nHKCU,\"Control Panel\\Cursors\",IBeam,0x20000,\"%10%\\Cursors\\Azul\\t.cur\"");
        assert_eq!((n.as_str(), m[&14].as_str(), m[&5].as_str(), m.len()), ("Azul", "mao.cur", "t.cur", 2));
    }

    #[test]
    fn nome_dos_arquivos() {
        let p = |n: &str| PathBuf::from(n);
        let names = ["pointer.cur", "help.cur", "working.ani", "busy.ani", "precision.cur", "beam.cur", "handwriting.cur", "unavailable.cur", "vert.cur", "horz.cur", "dgn1.cur", "dgn2.cur", "move.cur", "alternate.cur", "link.cur"];
        let g = guess(&names.map(p));
        for (i, n) in names.iter().enumerate() {
            assert_eq!(g[&i], p(n), "{n}");
        }
        let g = guess(&["Normal Select.cur", "Help Select.cur", "Text Select.cur", "Link Select.cur", "Working in Background.ani", "Diagonal Resize 2.cur", "Vertical Resize.cur"].map(p));
        assert_eq!((g[&0].clone(), g[&1].clone(), g[&14].clone(), g[&2].clone(), g[&11].clone(), g[&8].clone()), (p("Normal Select.cur"), p("Help Select.cur"), p("Link Select.cur"), p("Working in Background.ani"), p("Diagonal Resize 2.cur"), p("Vertical Resize.cur")));
    }

    #[test]
    fn nome_nao_sai_da_pasta() {
        for n in ["..", "../x", "a\\b", "", "C:x"] {
            assert!(pack_dir(n).is_none(), "{n}");
        }
        assert!(pack_dir("Meu Pacote v2.1").is_some());
        assert_eq!(clean_name("../../Bad:Name."), "Bad Name");
    }
}
