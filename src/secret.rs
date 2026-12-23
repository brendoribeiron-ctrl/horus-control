// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
//
// A senha no config.ini. No Windows ela fica criptografada pelo proprio sistema (DPAPI): so esta conta
// de usuario, neste PC, consegue abrir. No Linux nao ha equivalente sempre presente: o arquivo fica
// legivel so para o dono (ver Cfg::save).

/// Linha da senha para o config.ini. "?" = havia senha e ela nao pode ser guardada ou aberta.
pub fn line(pass: &str, lost: bool) -> String {
    if pass.is_empty() {
        return if lost { "pass_enc=?".into() } else { "pass=".into() };
    }
    if cfg!(windows) { format!("pass_enc={}", protect(pass).unwrap_or_else(|| "?".into())) } else { format!("pass={pass}") }
}

/// Le uma linha do config.ini. None = nao e a da senha; Some(Err) = a senha nao abre aqui.
pub fn read(key: &str, value: &str) -> Option<Result<String, ()>> {
    match key {
        "pass" => Some(Ok(value.into())), // ate a 0.9.1 ficava assim, em texto
        "pass_enc" => Some(open(value).ok_or(())),
        _ => None,
    }
}

#[cfg(not(windows))]
fn protect(_: &str) -> Option<String> {
    None
}
#[cfg(not(windows))]
fn open(_: &str) -> Option<String> {
    None
}

#[cfg(windows)]
pub fn protect(pass: &str) -> Option<String> {
    let b = crypt(pass.as_bytes(), true)?;
    Some(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[cfg(windows)]
fn open(hex: &str) -> Option<String> {
    let h = hex.trim().as_bytes();
    if h.is_empty() || h.len() % 2 != 0 {
        return None;
    }
    let b: Option<Vec<u8>> = h.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect();
    String::from_utf8(crypt(&b?, false)?).ok()
}

#[cfg(windows)]
fn crypt(data: &[u8], seal: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let ok = if seal {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).is_ok()
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out).is_ok()
        };
        if !ok || out.pbData.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Some(v)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn back(l: &str) -> Result<String, ()> {
        let (k, v) = l.split_once('=').unwrap();
        read(k, v).unwrap()
    }

    #[test]
    fn senha_vai_e_volta_sem_aparecer() {
        for s in ["teste123", "com=igual e espaco ", "acentuação ç"] {
            let l = line(s, false);
            assert!(l.starts_with("pass_enc=") && !l.contains(s));
            assert_eq!(back(&l).unwrap(), s);
        }
        assert_eq!(back(&line("", false)).unwrap(), "");
    }

    #[test]
    fn senha_que_nao_abre_nao_vira_sem_senha() {
        assert!(back("pass_enc=0011223344").is_err());
        assert!(back("pass_enc=").is_err());
        assert!(back(&line("", true)).is_err());
        assert_eq!(back("pass=antiga").unwrap(), "antiga");
    }
}
