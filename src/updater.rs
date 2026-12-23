// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Atualizacao pelo GitHub: le o release mais recente, baixa o exe, confere o SHA256 publicado
// nas notas do release e troca o executavel atual pelo novo.

use sha2::{Digest, Sha256};
#[cfg(windows)]
use windows::Win32::Networking::WinHttp::*;
#[cfg(windows)]
use windows::core::{HSTRING, PCWSTR, w};

/// Nome do arquivo no release e a linha do SHA256 nas notas, por sistema.
#[cfg(windows)]
const ASSET: &str = "horus-control.exe";
#[cfg(windows)]
const SHA_TAG: &str = "SHA256: ";
#[cfg(not(windows))]
const ASSET: &str = "horus-control-linux";
#[cfg(not(windows))]
const SHA_TAG: &str = "SHA256 (Linux): ";

const REPO: &str = "brendoribeiron-ctrl/horus-control";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, PartialEq)]
pub struct Release {
    pub tag: String,
    url: String,
    sha256: String,
}

/// GET por HTTPS com o curl ou o wget do Linux (um dos dois vem em toda distribuicao comum).
#[cfg(not(windows))]
fn http_get(url: &str) -> Result<Vec<u8>, String> {
    if !url.starts_with("https://") {
        return Err("endereco precisa ser https".into());
    }
    let tries: [(&str, Vec<&str>); 2] = [
        ("curl", vec!["-fsSL", "--proto", "=https", "-H", "Accept: application/vnd.github+json", "-A", "horus-control-updater", url]),
        ("wget", vec!["-q", "-O", "-", "--header", "Accept: application/vnd.github+json", "-U", "horus-control-updater", url]),
    ];
    let mut last = String::from("nem curl nem wget instalados (sudo apt install curl)");
    for (prog, args) in tries {
        match std::process::Command::new(prog).args(&args).output() {
            Ok(o) if o.status.success() => return Ok(o.stdout),
            Ok(o) => last = format!("{prog} falhou: {}", String::from_utf8_lossy(&o.stderr).trim()),
            Err(_) => continue,
        }
    }
    Err(last)
}

/// GET por HTTPS com o WinHTTP do proprio Windows (segue redirecionamentos).
#[cfg(windows)]
fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let rest = url.strip_prefix("https://").ok_or("endereco precisa ser https")?;
    let (host, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    unsafe {
        let session = WinHttpOpen(w!("horus-control-updater"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0);
        if session.is_null() {
            return Err("WinHTTP indisponivel".into());
        }
        let result = (|| {
            let conn = WinHttpConnect(session, &HSTRING::from(host), 443, 0);
            if conn.is_null() {
                return Err(format!("nao conectei em {host}"));
            }
            let req = WinHttpOpenRequest(conn, w!("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE);
            let out = (|| {
                if req.is_null() {
                    return Err("falha ao montar o pedido".to_string());
                }
                let hdr = w!("Accept: application/vnd.github+json\r\n");
                WinHttpSendRequest(req, Some(hdr.as_wide()), None, 0, 0, 0).map_err(|e| format!("sem resposta do GitHub ({e})"))?;
                WinHttpReceiveResponse(req, std::ptr::null_mut()).map_err(|e| format!("sem resposta do GitHub ({e})"))?;
                let mut status = 0u32;
                let mut len = 4u32;
                let _ = WinHttpQueryHeaders(
                    req,
                    WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                    PCWSTR::null(),
                    Some(&mut status as *mut u32 as *mut _),
                    &mut len,
                    std::ptr::null_mut(),
                );
                if status != 200 {
                    return Err(format!("o GitHub respondeu {status}"));
                }
                let mut body = Vec::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let mut got = 0u32;
                    WinHttpReadData(req, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut got).map_err(|e| format!("download interrompido ({e})"))?;
                    if got == 0 {
                        break;
                    }
                    body.extend_from_slice(&buf[..got as usize]);
                    if body.len() > 64 << 20 {
                        return Err("resposta grande demais".into());
                    }
                }
                Ok(body)
            })();
            if !req.is_null() {
                let _ = WinHttpCloseHandle(req);
            }
            let _ = WinHttpCloseHandle(conn);
            out
        })();
        let _ = WinHttpCloseHandle(session);
        result
    }
}

/// Valor de um campo texto simples do JSON (sem escapes no meio, como tag e URLs).
fn json_str(json: &str, key: &str, from: usize) -> Option<(String, usize)> {
    let pat = format!("\"{key}\":");
    let i = json[from..].find(&pat)? + from + pat.len();
    let rest = json[i..].trim_start();
    let start = i + (json[i..].len() - rest.len()) + 1;
    let end = start + json[start..].find('"')?;
    Some((json[start..end].to_string(), end))
}

fn version_tuple(v: &str) -> (u32, u32, u32) {
    let mut p = v.trim_start_matches('v').split('.').map(|x| x.parse::<u32>().unwrap_or(0));
    (p.next().unwrap_or(0), p.next().unwrap_or(0), p.next().unwrap_or(0))
}

/// Release mais recente, se for mais nova que esta versao.
pub fn check() -> Result<Option<Release>, String> {
    let body = http_get(&format!("https://api.github.com/repos/{REPO}/releases/latest"))?;
    let json = String::from_utf8_lossy(&body);
    let (tag, _) = json_str(&json, "tag_name", 0).ok_or("resposta do GitHub sem versao")?;
    if version_tuple(&tag) <= version_tuple(VERSION) {
        return Ok(None);
    }
    // o exe anexado ao release
    let mut at = 0;
    let mut url = None;
    while let Some((u, end)) = json_str(&json, "browser_download_url", at) {
        if u.ends_with(&format!("/{ASSET}")) && u.starts_with(&format!("https://github.com/{REPO}/releases/download/")) {
            url = Some(u);
            break;
        }
        at = end;
    }
    let url = url.ok_or_else(|| format!("o release nao tem o {ASSET} anexado"))?;
    // o SHA256 publicado nas notas do release
    let sha256 = json
        .match_indices(SHA_TAG)
        .filter_map(|(i, _)| json.get(i + SHA_TAG.len()..i + SHA_TAG.len() + 64))
        .find(|h| h.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|h| h.to_ascii_lowercase())
        .ok_or("as notas do release nao trazem o SHA256 para conferir o arquivo")?;
    Ok(Some(Release { tag, url, sha256 }))
}

fn old_path() -> Option<std::path::PathBuf> {
    std::env::current_exe().ok().map(|p| p.with_extension("exe.old"))
}

/// Apaga o executavel antigo que sobrou da ultima atualizacao.
pub fn cleanup() {
    if let Some(p) = old_path() {
        let _ = std::fs::remove_file(p);
    }
}

/// Baixa, confere o SHA256 e troca o exe. Depois disso basta abrir o exe de novo.
pub fn install(r: &Release) -> Result<std::path::PathBuf, String> {
    let data = http_get(&r.url)?;
    let got: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    if got != r.sha256 {
        return Err(format!("o arquivo baixado nao confere com o SHA256 do release (esperado {}, veio {got}). Nada foi trocado.", r.sha256));
    }
    let magic: &[u8] = if cfg!(windows) { b"MZ" } else { b"\x7fELF" };
    if !data.starts_with(magic) {
        return Err("o arquivo baixado nao e um executavel. Nada foi trocado.".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let new = exe.with_extension("exe.new");
    std::fs::write(&new, &data).map_err(|e| format!("nao consegui gravar o arquivo novo: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755));
    }
    let old = old_path().ok_or("caminho do executavel desconhecido")?;
    let _ = std::fs::remove_file(&old);
    // o Windows deixa renomear um exe em uso (mas nao sobrescrever)
    std::fs::rename(&exe, &old).map_err(|e| format!("nao consegui tirar o exe atual do lugar: {e}"))?;
    if let Err(e) = std::fs::rename(&new, &exe) {
        let _ = std::fs::rename(&old, &exe); // desfaz
        return Err(format!("nao consegui colocar o exe novo no lugar: {e}"));
    }
    Ok(exe)
}
