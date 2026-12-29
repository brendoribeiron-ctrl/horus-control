// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
//
// Achar o outro PC sozinho: cada Horus aberto anuncia na rede local, a cada 2 s, um pacote UDP
// pequeno com o nome do PC, a porta e o estado, e escuta os anuncios dos outros. A janela mostra
// quem apareceu e um botao para conectar. O anuncio nao tem senha nem nada secreto; a conexao em
// si continua pedindo a senha e criptografada como sempre.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;

/// Porta UDP dos anuncios (fixa, igual em todos os PCs).
pub const PORT: u16 = 47777;
const MAGIC: &str = "HORUS1";
const EVERY: Duration = Duration::from_secs(2);
const FORGET: Duration = Duration::from_secs(7);

#[derive(Clone, Serialize)]
pub struct Peer {
    pub name: String,
    pub ip: String,
    pub port: String,
    pub state: String, // "esperando", "ativo" ou "parado"
    pub version: String,
}

struct Seen {
    peer: Peer,
    at: Instant,
    ips: Vec<(Ipv4Addr, Instant)>, // o mesmo PC chega por mais de uma placa (rede local, VPN...)
}

static PEERS: Mutex<Option<HashMap<u64, Seen>>> = Mutex::new(None);
static MY_ID: OnceLock<u64> = OnceLock::new();
static LISTENING: OnceLock<bool> = OnceLock::new();

fn my_id() -> u64 {
    *MY_ID.get_or_init(|| {
        let mut b = [0u8; 8];
        let _ = getrandom::getrandom(&mut b);
        u64::from_le_bytes(b) | 1
    })
}

/// Comeca a anunciar e a escutar. `info` devolve (porta, estado) na hora de cada anuncio.
pub fn start(info: fn() -> (String, &'static str)) {
    std::thread::spawn(listen);
    std::thread::spawn(move || announce(info));
}

/// PCs vistos nos ultimos segundos (sem este), em ordem de nome.
pub fn peers() -> Vec<Peer> {
    let mut g = PEERS.lock().unwrap();
    let map = g.get_or_insert_with(HashMap::new);
    map.retain(|_, s| s.at.elapsed() < FORGET);
    let mine = local_ipv4s();
    let mut v: Vec<Peer> = map
        .values_mut()
        .filter_map(|s| {
            s.ips.retain(|(_, t)| t.elapsed() < FORGET);
            let mut p = s.peer.clone();
            // so os IPs da faixa escolhida; no empate vale sempre o mesmo (senao o IP ficaria trocando)
            let (ip, _) = s.ips.iter().filter(|(ip, _)| crate::range::allows(*ip)).max_by_key(|(ip, _)| (score(*ip, &mine), std::cmp::Reverse(*ip)))?;
            p.ip = ip.to_string();
            Some(p)
        })
        .collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.ip.cmp(&b.ip)));
    v
}

/// Quantos PCs apareceram so em outras faixas (estao escondidos pela faixa escolhida).
pub fn outside() -> usize {
    let g = PEERS.lock().unwrap();
    g.as_ref().map_or(0, |m| m.values().filter(|s| s.at.elapsed() < FORGET && !s.ips.iter().any(|(ip, t)| t.elapsed() < FORGET && crate::range::allows(*ip))).count())
}

/// false se a porta dos anuncios esta ocupada (outro programa, ou outra janela do Horus aberta).
pub fn listening() -> bool {
    LISTENING.get().copied().unwrap_or(true)
}

pub fn computer_name() -> String {
    #[cfg(windows)]
    let n = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into());
    #[cfg(not(windows))]
    let n = std::fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).unwrap_or_else(|_| "PC".into());
    clean(&n, 40)
}

/// Tira separadores e caracteres de controle, e corta o tamanho.
pub fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control() && *c != '\t').take(max).collect()
}

fn announce(info: fn() -> (String, &'static str)) {
    let name = computer_name();
    loop {
        let (port, state) = info();
        let msg = format!("{MAGIC}\t{:x}\t{name}\t{port}\t{state}\t{}", my_id(), env!("CARGO_PKG_VERSION"));
        if crate::range::current().is_some() {
            // faixa escolhida: anuncia so pelas placas que estao nela
            for ip in local_ipv4s().into_iter().filter(|ip| crate::range::allows(*ip)) {
                shout(ip, &[Ipv4Addr::BROADCAST, subnet_broadcast(ip)], &msg);
            }
        } else {
            shout(Ipv4Addr::UNSPECIFIED, &targets(), &msg);
        }
        std::thread::sleep(EVERY);
    }
}

fn shout(from: Ipv4Addr, to: &[Ipv4Addr], msg: &str) {
    let Ok(sock) = UdpSocket::bind((from, 0)) else { return };
    let _ = sock.set_broadcast(true);
    for ip in to {
        let _ = sock.send_to(msg.as_bytes(), (*ip, PORT));
    }
}

/// Broadcast da rede desta placa (a maioria das redes de casa e /24).
pub fn subnet_broadcast(ip: Ipv4Addr) -> Ipv4Addr {
    let o = ip.octets();
    Ipv4Addr::new(o[0], o[1], o[2], 255)
}

/// Para onde mandar: o broadcast geral e o da rede de cada placa (o geral as vezes so sai por uma).
fn targets() -> Vec<Ipv4Addr> {
    let mut v = vec![Ipv4Addr::BROADCAST];
    for ip in local_ipv4s() {
        let a = subnet_broadcast(ip);
        if !v.contains(&a) {
            v.push(a);
        }
    }
    v
}

/// IPv4 das placas de rede deste PC (sem loopback e sem 169.254).
#[cfg(target_os = "linux")]
pub fn local_ipv4s() -> Vec<Ipv4Addr> {
    let mut v = Vec::new();
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return v;
        }
        let mut p = list;
        while !p.is_null() {
            let a = (*p).ifa_addr;
            if !a.is_null() && (*a).sa_family as i32 == libc::AF_INET {
                let sin = &*(a as *const libc::sockaddr_in);
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                if !ip.is_loopback() && !ip.is_link_local() && !v.contains(&ip) {
                    v.push(ip);
                }
            }
            p = (*p).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    v
}

#[cfg(windows)]
pub fn local_ipv4s() -> Vec<Ipv4Addr> {
    std::env::var("COMPUTERNAME")
        .ok()
        .and_then(|h| std::net::ToSocketAddrs::to_socket_addrs(&(h.as_str(), 0)).ok())
        .map(|it| {
            it.filter_map(|a| match a.ip() {
                std::net::IpAddr::V4(v4) if !v4.is_loopback() && !v4.is_link_local() => Some(v4),
                _ => None,
            })
            .collect()
        })
        .unwrap_or_default()
}

/// Um IP deste PC, com o nome da placa e o tamanho da rede (mostrado na janela "Selecionar IP").
pub struct Iface {
    pub ip: Ipv4Addr,
    pub name: String,
    pub prefix: u8,
}

/// Todas as placas ligadas que tem IPv4 (sem loopback e sem 169.254).
#[cfg(windows)]
pub fn interfaces() -> Vec<Iface> {
    use windows::Win32::NetworkManagement::IpHelper::*;
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    let mut out = Vec::new();
    unsafe {
        let mut len = 32 * 1024u32;
        let mut buf: Vec<u64> = Vec::new();
        let mut r = 111; // ERROR_BUFFER_OVERFLOW
        for _ in 0..3 {
            buf = vec![0; len as usize / 8 + 1];
            r = GetAdaptersAddresses(AF_INET.0 as u32, GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_ANYCAST, None, Some(buf.as_mut_ptr() as *mut _), &mut len);
            if r != 111 {
                break;
            }
        }
        if r != 0 {
            return out;
        }
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !p.is_null() {
            let a = &*p;
            p = a.Next;
            if a.OperStatus != IfOperStatusUp {
                continue;
            }
            let name = a.FriendlyName.to_string().unwrap_or_default();
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                let sa = (*u).Address.lpSockaddr as *const SOCKADDR_IN;
                if !sa.is_null() && (*sa).sin_family == AF_INET {
                    let ip = Ipv4Addr::from(u32::from_be((*sa).sin_addr.S_un.S_addr));
                    if !ip.is_loopback() && !ip.is_link_local() {
                        out.push(Iface { ip, name: clean(&name, 60), prefix: (*u).OnLinkPrefixLength });
                    }
                }
                u = (*u).Next;
            }
        }
    }
    out
}

#[cfg(target_os = "linux")]
pub fn interfaces() -> Vec<Iface> {
    let mut out = Vec::new();
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut p = list;
        while !p.is_null() {
            let (a, m) = ((*p).ifa_addr, (*p).ifa_netmask);
            if !a.is_null() && (*a).sa_family as i32 == libc::AF_INET && (*p).ifa_flags & libc::IFF_UP as u32 != 0 {
                let ip = Ipv4Addr::from(u32::from_be((*(a as *const libc::sockaddr_in)).sin_addr.s_addr));
                if !ip.is_loopback() && !ip.is_link_local() {
                    let prefix = if m.is_null() { 24 } else { (*(m as *const libc::sockaddr_in)).sin_addr.s_addr.count_ones() as u8 };
                    let name = std::ffi::CStr::from_ptr((*p).ifa_name).to_string_lossy().into_owned();
                    out.push(Iface { ip, name: clean(&name, 60), prefix });
                }
            }
            p = (*p).ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out
}

fn listen() {
    let sock = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)) {
        Ok(s) => {
            let _ = LISTENING.set(true);
            s
        }
        Err(_) => {
            let _ = LISTENING.set(false);
            return;
        }
    };
    let mut buf = [0u8; 512];
    loop {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        let Ok(text) = std::str::from_utf8(&buf[..n]) else { continue };
        if let Some((id, peer)) = parse(text, from) {
            if id == my_id() {
                continue;
            }
            let ip: Ipv4Addr = peer.ip.parse().unwrap_or(Ipv4Addr::UNSPECIFIED);
            let now = Instant::now();
            let mut g = PEERS.lock().unwrap();
            let e = g.get_or_insert_with(HashMap::new).entry(id).or_insert_with(|| Seen { peer: peer.clone(), at: now, ips: Vec::new() });
            e.peer = peer;
            e.at = now;
            e.ips.retain(|(x, _)| *x != ip);
            e.ips.push((ip, now));
        }
    }
}

/// Qual IP do outro PC usar: o da mesma rede que um IP daqui; depois rede privada (casa,
/// escritorio); por ultimo o resto (VPN como Radmin e Hamachi usa faixas publicas).
fn score(ip: Ipv4Addr, mine: &[Ipv4Addr]) -> u8 {
    let o = ip.octets();
    if mine.iter().any(|m| m.octets()[..3] == o[..3]) {
        3
    } else if ip.is_private() {
        2
    } else {
        1
    }
}

fn parse(text: &str, from: SocketAddr) -> Option<(u64, Peer)> {
    let f: Vec<&str> = text.split('\t').collect();
    if f.len() < 6 || f[0] != MAGIC {
        return None;
    }
    let id = u64::from_str_radix(f[1], 16).ok()?;
    let port: u16 = f[3].parse().ok()?;
    let state = match f[4] {
        "esperando" | "ativo" | "parado" => f[4],
        _ => "parado",
    };
    let SocketAddr::V4(v4) = from else { return None };
    Some((
        id,
        Peer {
            name: clean(f[2], 40),
            ip: v4.ip().to_string(),
            port: port.to_string(),
            state: state.into(),
            version: clean(f[5], 16),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn le_anuncio() {
        let from: SocketAddr = "10.0.0.50:51000".parse().unwrap();
        let (id, p) = parse("HORUS1\tab12\tPC-SALA\t7777\tesperando\t0.6.8", from).unwrap();
        assert_eq!(id, 0xab12);
        assert_eq!((p.name.as_str(), p.ip.as_str(), p.port.as_str(), p.state.as_str()), ("PC-SALA", "10.0.0.50", "7777", "esperando"));
        assert!(parse("OUTRA\tab12\tPC\t7777\tativo\t1", from).is_none());
        assert!(parse("HORUS1\tzz\tPC\t7777\tativo\t1", from).is_none());
        assert!(parse("HORUS1\tab\tPC\t99999\tativo\t1", from).is_none(), "porta invalida");
        let (_, p) = parse("HORUS1\tab\tPC\t7777\t<script>\t1", from).unwrap();
        assert_eq!(p.state, "parado", "estado desconhecido vira parado");
    }

    #[test]
    fn prefere_a_rede_local() {
        let mine = [Ipv4Addr::new(10, 0, 0, 104), Ipv4Addr::new(26, 214, 67, 185)];
        let lan = Ipv4Addr::new(10, 0, 0, 50);
        let vpn = Ipv4Addr::new(26, 1, 2, 3);
        let other = Ipv4Addr::new(192, 168, 1, 9);
        assert!(score(lan, &mine) > score(other, &mine));
        assert!(score(other, &mine) > score(Ipv4Addr::new(25, 1, 2, 3), &mine));
        // VPN na mesma faixa que uma placa daqui empata com a rede local; ai vale a rede privada
        assert_eq!(score(vpn, &mine[..1]), 1);
    }
}
