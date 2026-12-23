// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
//
// Ligar o outro PC pela rede (Wake-on-LAN). Ao conectar, cada PC conta ao outro o endereco (MAC) das
// suas placas de rede. Com o outro desligado, o "pacote magico" e gritado na rede local: quem acorda o
// PC e a placa de rede dele, se a BIOS e o sistema de la deixarem.

use std::net::{Ipv4Addr, UdpSocket};

pub type Mac = [u8; 6];

// o que o outro PC diz sobre si
const KNOWN: u8 = 1; // deu para conferir se a placa pode acordar o PC
const ARMED: u8 = 2; // pode
const WIFI: u8 = 4; // a rede principal dele e Wi-Fi

struct Card {
    mac: Mac,
    ips: Vec<Ipv4Addr>,
    wifi: bool,
    armed: Option<bool>,
}

/// Placas deste PC para contar ao outro (a da rede principal primeiro). Demora um pouco: fora da thread principal.
pub fn mine() -> (u8, Vec<Mac>) {
    let main = UdpSocket::bind("0.0.0.0:0").and_then(|s| { s.connect("192.0.2.1:9")?; s.local_addr() }).ok().map(|a| a.ip());
    let mut c = cards();
    c.sort_by_key(|c| !c.ips.iter().any(|ip| Some(std::net::IpAddr::V4(*ip)) == main));
    let mut flags = 0;
    if let Some(f) = c.first() {
        flags |= if f.armed.is_some() { KNOWN } else { 0 } | if f.armed == Some(true) { ARMED } else { 0 } | if f.wifi { WIFI } else { 0 };
    }
    let mut macs: Vec<Mac> = Vec::new();
    for m in c.iter().map(|c| c.mac) {
        if !macs.contains(&m) && macs.len() < 8 {
            macs.push(m);
        }
    }
    (flags, macs)
}

/// Conta as placas deste PC ao outro, sem segurar o motor.
pub fn tell() {
    std::thread::spawn(|| {
        let (flags, macs) = mine();
        if !macs.is_empty() {
            crate::net::send(&crate::net::Msg::Macs(flags, macs));
        }
    });
}

/// O outro PC contou as placas dele: passa para a janela e avisa se ele nao vai acordar.
pub fn heard(flags: u8, macs: &[Mac]) {
    println!("@macs {}", macs.iter().map(text).collect::<Vec<_>>().join(","));
    if flags & KNOWN != 0 && flags & ARMED == 0 {
        println!("[ligar] A placa de rede do outro PC nao esta autorizada a ligar o PC. No Windows de la: Gerenciador de Dispositivos > placa de rede > Gerenciamento de Energia.");
    } else if flags & WIFI != 0 {
        println!("[ligar] O outro PC esta no Wi-Fi: ligar pela rede costuma funcionar so no cabo.");
    }
}

fn text(m: &Mac) -> String {
    m.map(|b| format!("{b:02x}")).join(":")
}

fn parse(s: &str) -> Vec<Mac> {
    s.split(',')
        .filter_map(|m| {
            let b: Vec<u8> = m.trim().split(':').map(|x| u8::from_str_radix(x, 16)).collect::<Result<_, _>>().ok()?;
            b.try_into().ok().filter(|m: &Mac| *m != [0; 6] && *m != [0xFF; 6])
        })
        .take(8)
        .collect()
}

/// So os enderecos validos, no formato padrao (para gravar no config.ini).
pub fn clean(s: &str) -> String {
    parse(s).iter().map(text).collect::<Vec<_>>().join(",")
}

/// Pacote magico: seis FF e o endereco da placa repetido 16 vezes.
fn magic(m: &Mac) -> Vec<u8> {
    let mut v = vec![0xFF; 6];
    for _ in 0..16 {
        v.extend(m);
    }
    v
}

/// Manda o pacote por todas as redes daqui (ou so pela faixa escolhida), tres vezes.
pub fn send(macs: &str) -> Result<(), String> {
    let macs = parse(macs);
    if macs.is_empty() {
        return Err("Ainda nao sei o endereco da placa do outro PC. Conecte os dois uma vez.".into());
    }
    let ips: Vec<Ipv4Addr> = crate::discovery::local_ipv4s().into_iter().filter(|ip| crate::range::allows(*ip)).collect();
    if ips.is_empty() {
        return Err("Este PC esta sem rede agora (ou sem IP na faixa escolhida).".into());
    }
    let mut sent = false;
    for round in 0..3 {
        if round > 0 {
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        for ip in &ips {
            let Ok(s) = UdpSocket::bind((*ip, 0)) else { continue };
            let _ = s.set_broadcast(true);
            for to in [Ipv4Addr::BROADCAST, crate::discovery::subnet_broadcast(*ip)] {
                for m in &macs {
                    for port in [9, 7] {
                        sent |= s.send_to(&magic(m), (to, port)).is_ok();
                    }
                }
            }
        }
    }
    if sent { Ok(()) } else { Err("A rede nao deixou mandar o pedido para ligar.".into()) }
}

#[cfg(windows)]
fn cards() -> Vec<Card> {
    use windows::Win32::NetworkManagement::IpHelper::*;
    use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};
    let armed = armed_devices();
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
            let wifi = a.IfType == 71;
            if (a.IfType != 6 && !wifi) || a.PhysicalAddressLength != 6 || a.OperStatus != IfOperStatusUp {
                continue;
            }
            let mut ips = Vec::new();
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                let sa = (*u).Address.lpSockaddr as *const SOCKADDR_IN;
                if !sa.is_null() && (*sa).sin_family == AF_INET {
                    ips.push(Ipv4Addr::from(u32::from_be((*sa).sin_addr.S_un.S_addr)));
                }
                u = (*u).Next;
            }
            if ips.is_empty() {
                continue;
            }
            let name = a.Description.to_string().unwrap_or_default();
            let mut mac = [0u8; 6];
            mac.copy_from_slice(&a.PhysicalAddress[..6]);
            out.push(Card { mac, ips, wifi, armed: armed.as_ref().map(|l| l.iter().any(|d| *d == name.trim())) });
        }
    }
    out
}

/// Aparelhos que o Windows deixa acordar o PC.
#[cfg(windows)]
fn armed_devices() -> Option<Vec<String>> {
    use std::os::windows::process::CommandExt;
    let o = std::process::Command::new("powercfg").args(["/devicequery", "wake_armed"]).creation_flags(0x0800_0000).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

#[cfg(target_os = "linux")]
fn cards() -> Vec<Card> {
    let ips = crate::discovery::local_ipv4s();
    let mut out = Vec::new();
    for e in std::fs::read_dir("/sys/class/net").into_iter().flatten().flatten() {
        let d = e.path();
        let get = |f: &str| std::fs::read_to_string(d.join(f)).unwrap_or_default().trim().to_string();
        if !d.join("device").exists() || get("operstate") != "up" {
            continue; // placa virtual ou sem cabo
        }
        if let Some(mac) = parse(&get("address")).first() {
            let w = get("device/power/wakeup");
            out.push(Card { mac: *mac, ips: ips.clone(), wifi: d.join("wireless").exists(), armed: (!w.is_empty()).then(|| w == "enabled") });
        }
    }
    out.sort_by_key(|c| c.wifi); // cabo primeiro
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pacote_magico() {
        let p = magic(&[1, 2, 3, 4, 5, 6]);
        assert_eq!(p.len(), 102);
        assert_eq!(&p[..12], &[255, 255, 255, 255, 255, 255, 1, 2, 3, 4, 5, 6]);
        assert_eq!(&p[96..], &[1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn so_aceita_endereco_valido() {
        assert_eq!(clean("AA:bb:0c:1:2:3, lixo,00:00:00:00:00:00,1:2:3,\nff:ff:ff:ff:ff:ff"), "aa:bb:0c:01:02:03");
        assert!(send("").is_err());
    }
}
