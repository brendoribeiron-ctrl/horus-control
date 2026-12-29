// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Faixa de rede escolhida pelo usuario (ex.: 192.168.80.x). Com ela, a busca de PCs, o IP mostrado
// e a conexao ignoram as outras redes do PC (outra placa, VPN, maquina virtual).

use std::net::Ipv4Addr;
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Range {
    net: u32,
    bits: u32,
}

/// Faixa em uso neste processo (None = todas).
static CURRENT: Mutex<Option<Range>> = Mutex::new(None);

pub fn set(text: &str) {
    *CURRENT.lock().unwrap() = Range::parse(text).ok().flatten();
}

pub fn current() -> Option<Range> {
    *CURRENT.lock().unwrap()
}

/// Este endereco pode ser usado? (sem faixa escolhida, todos podem)
pub fn allows(ip: Ipv4Addr) -> bool {
    current().is_none_or(|r| r.contains(ip))
}

/// A faixa da rede de um IP deste PC, a partir do tamanho que a placa informa.
pub fn of(ip: Ipv4Addr, prefix: u8) -> String {
    let o = ip.octets();
    let bits = match prefix {
        8..=30 => prefix,
        // Tailscale informa /32, mas os PCs dele ficam todos em 100.64.0.0/10
        _ if o[0] == 100 && (64..128).contains(&o[1]) => 10,
        _ => 24,
    };
    Range::parse(&format!("{ip}/{bits}")).ok().flatten().map(|r| r.to_string()).unwrap_or_default()
}

impl Range {
    /// Aceita 192.168.80.x, 192.168.80, 192.168.80.*, 192.168.80.0/24, 10.0.x.x ou um IP inteiro
    /// (vale a faixa dele). Vazio = todas.
    pub fn parse(text: &str) -> Result<Option<Range>, String> {
        let t = text.trim().to_lowercase();
        if t.is_empty() {
            return Ok(None);
        }
        let bad = || format!("\"{}\" nao e uma faixa valida. Use, por exemplo, 192.168.80.x", text.trim());
        let (addr, mask) = match t.split_once('/') {
            Some((a, m)) => (a.to_string(), Some(m.parse::<u32>().ok().filter(|m| (8..=32).contains(m)).ok_or_else(bad)?)),
            None => (t.clone(), None),
        };
        let parts: Vec<&str> = addr.trim_end_matches('.').split('.').collect();
        if parts.len() > 4 {
            return Err(bad());
        }
        let mut o = [0u8; 4];
        let mut n = 0;
        let mut open = false; // depois de um x so pode vir x
        for (i, p) in parts.iter().enumerate() {
            if *p == "x" || *p == "*" {
                open = true;
            } else if open {
                return Err(bad());
            } else {
                o[i] = p.parse().map_err(|_| bad())?;
                n += 1;
            }
        }
        if n == 0 || o[0] == 0 || (mask.is_some() && (open || parts.len() != 4)) {
            return Err(bad());
        }
        let bits = mask.unwrap_or(8 * n.min(3));
        Ok(Some(Range { net: u32::from(Ipv4Addr::from(o)) & (u32::MAX << (32 - bits)), bits }))
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & (u32::MAX << (32 - self.bits)) == self.net
    }
}

impl std::fmt::Display for Range {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ip = Ipv4Addr::from(self.net);
        let o = ip.octets();
        match self.bits {
            8 => write!(f, "{}.x.x.x", o[0]),
            16 => write!(f, "{}.{}.x.x", o[0], o[1]),
            24 => write!(f, "{}.{}.{}.x", o[0], o[1], o[2]),
            b => write!(f, "{ip}/{b}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_faixas() {
        let p = |t: &str| Range::parse(t).map(|r| r.map(|r| r.to_string()));
        for t in ["192.168.80.x", "192.168.80", "192.168.80.", "192.168.80.*", "192.168.80.0/24", " 192.168.80.15 "] {
            assert_eq!(p(t), Ok(Some("192.168.80.x".into())), "{t}");
        }
        assert_eq!(p("10.0.x.x"), Ok(Some("10.0.x.x".into())));
        assert_eq!(p("192.168.80.0/22"), Ok(Some("192.168.80.0/22".into())));
        assert_eq!(p(""), Ok(None));
        for t in ["abc", "192.168.300.x", "x", "192.x.80.x", "1.2.3.4.5", "192.168.80/24", "192.168.80.0/99", "192.168.80.0/0", "/24"] {
            assert!(p(t).is_err(), "{t}");
        }
    }

    #[test]
    fn faixa_de_cada_placa() {
        assert_eq!(of(Ipv4Addr::new(10, 0, 0, 109), 24), "10.0.0.x");
        assert_eq!(of(Ipv4Addr::new(26, 250, 78, 221), 8), "26.x.x.x");
        assert_eq!(of(Ipv4Addr::new(100, 80, 24, 68), 32), "100.64.0.0/10");
        assert_eq!(of(Ipv4Addr::new(192, 168, 1, 5), 32), "192.168.1.x");
    }

    #[test]
    fn separa_as_redes() {
        let r = Range::parse("192.168.80.x").unwrap().unwrap();
        assert!(r.contains(Ipv4Addr::new(192, 168, 80, 200)));
        assert!(!r.contains(Ipv4Addr::new(192, 168, 0, 200)));
        assert!(!r.contains(Ipv4Addr::new(192, 168, 8, 80)));
        let g = Range::parse("192.168.80.0/22").unwrap().unwrap();
        assert!(g.contains(Ipv4Addr::new(192, 168, 83, 1)) && !g.contains(Ipv4Addr::new(192, 168, 84, 1)));
    }
}
