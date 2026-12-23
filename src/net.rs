// Horus-control - feito por Brendo/Pocoyo (github.com/brendoribeiron-ctrl/horus-control). Licenca MIT.
// Camada de rede do Horus-control: TCP + ChaCha20-Poly1305.
//
// Handshake: cada ponta manda 16 bytes aleatorios; a chave da sessao e
// SHA-256(chave_da_senha || nonce_conector || nonce_ouvinte). Todas as mensagens
// seguintes vao cifradas e autenticadas (contador como nonce, uma direcao por
// byte de "dir"). Senha errada = a primeira mensagem nao decifra e a conexao cai.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Mutex;
use std::time::Duration;

/// Sem nenhum sinal do outro PC por este tempo, a conexao e considerada perdida.
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(6);
/// Quantas mensagens cabem na fila de envio antes de a rede ser considerada travada.
const SEND_QUEUE: usize = 4096;

#[derive(Clone, Debug)]
pub enum Msg {
    Hello(u8),            // lado configurado na ponta (0=esq 1=dir 2=cima 3=baixo)
    Enter(u16),           // o controle entrou neste PC (posicao 0..65535 na borda)
    LeaveHome,            // atalho de voltar: o PC de origem recebe o cursor no meio do monitor
    EnterFar(u16),        // entrou pela borda oposta (fecha o ciclo)
    LeaveFar(u16),        // saiu pela borda oposta
    Leave(u16),           // o controle voltou para o PC de origem
    Release,              // solta teclas e volta ao estado local
    Move(i16, i16),       // deslocamento do mouse
    Button(u16, u16),     // flags de botao (formato Raw Input) + dado (roda)
    Key(u16, u16, u8),    // vk, scancode, bit0=extended bit1=soltar
    Clip(String),         // texto da area de transferencia
    FileBegin(u32, Vec<(String, u64)>), // arquivos copiados: id da copia, (caminho relativo, tamanho)
    FileData(u32, u32, Vec<u8>),        // id, indice do arquivo, pedaco
    FileEnd(u32),                       // todos os arquivos enviados
    ClipImg(Vec<u8>),     // imagem da area de transferencia (DIB)
    Ping,                 // batimento: mantem a conexao viva e detecta quedas
    M2(u16, i16, i16, u16), // modo "segundo mouse": flags, dx, dy, dado
    EnterAt(i32, i32),    // o controle entrou neste PC neste ponto (coordenadas de quem recebe)
    LeaveAt(i32, i32),    // o controle volta para o PC de origem neste ponto (coordenadas dele)
    Monitors(Vec<[i32; 4]>), // monitores de quem manda: x, y, largura, altura
    Layout(i32, i32),     // onde fica a origem da tela de quem RECEBE, nas coordenadas de quem manda
    Lock(bool),           // borda travada: o cursor nao troca de PC pela borda
    Name(String),         // nome deste PC (para reconectar nele depois)
    Macs(u8, Vec<[u8; 6]>), // placas de rede de quem manda (para ligar este PC pela rede)
    // eventos internos (nao vao pela rede)
    Connected(u8),
    Disconnected,
}

impl Msg {
    fn encode(&self) -> Option<Vec<u8>> {
        let mut v = Vec::new();
        match self {
            Msg::Hello(s) => { v.push(1); v.push(*s); }
            Msg::Enter(r) => { v.push(2); v.extend(r.to_le_bytes()); }
            Msg::Leave(r) => { v.push(3); v.extend(r.to_le_bytes()); }
            Msg::Release => v.push(4),
            Msg::Move(x, y) => { v.push(5); v.extend(x.to_le_bytes()); v.extend(y.to_le_bytes()); }
            Msg::Button(f, d) => { v.push(6); v.extend(f.to_le_bytes()); v.extend(d.to_le_bytes()); }
            Msg::Key(vk, sc, fl) => { v.push(7); v.extend(vk.to_le_bytes()); v.extend(sc.to_le_bytes()); v.push(*fl); }
            Msg::Clip(t) => { v.push(8); v.extend(t.as_bytes()); }
            Msg::Ping => v.push(10),
            Msg::ClipImg(b) => { v.push(14); v.extend(b); }
            Msg::FileBegin(id, files) => {
                v.push(15);
                v.extend(id.to_le_bytes());
                v.extend((files.len() as u32).to_le_bytes());
                for (p, size) in files {
                    let pb = p.as_bytes();
                    v.extend((pb.len() as u16).to_le_bytes());
                    v.extend(pb);
                    v.extend(size.to_le_bytes());
                }
            }
            Msg::FileData(id, idx, data) => {
                v.push(16);
                v.extend(id.to_le_bytes());
                v.extend(idx.to_le_bytes());
                v.extend(data);
            }
            Msg::FileEnd(id) => { v.push(17); v.extend(id.to_le_bytes()); }
            Msg::LeaveHome => v.push(13),
            Msg::EnterFar(r) => { v.push(11); v.extend(r.to_le_bytes()); }
            Msg::LeaveFar(r) => { v.push(12); v.extend(r.to_le_bytes()); }
            Msg::EnterAt(x, y) => { v.push(18); v.extend(x.to_le_bytes()); v.extend(y.to_le_bytes()); }
            Msg::LeaveAt(x, y) => { v.push(19); v.extend(x.to_le_bytes()); v.extend(y.to_le_bytes()); }
            Msg::Layout(x, y) => { v.push(21); v.extend(x.to_le_bytes()); v.extend(y.to_le_bytes()); }
            Msg::Lock(on) => { v.push(22); v.push(*on as u8); }
            Msg::Macs(f, list) => { v.push(24); v.push(*f); list.iter().for_each(|m| v.extend(m)); }
            Msg::Name(n) => { v.push(23); v.extend(n.as_bytes()); }
            Msg::Monitors(list) => {
                v.push(20);
                for m in list.iter().take(16) {
                    for n in m { v.extend(n.to_le_bytes()); }
                }
            }
            Msg::M2(f, x, y, d) => {
                v.push(9);
                v.extend(f.to_le_bytes()); v.extend(x.to_le_bytes());
                v.extend(y.to_le_bytes()); v.extend(d.to_le_bytes());
            }
            _ => return None,
        }
        Some(v)
    }

    fn decode(b: &[u8]) -> Option<Msg> {
        let u16at = |i: usize| -> Option<u16> { Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?])) };
        let i16at = |i: usize| -> Option<i16> { Some(i16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?])) };
        let i32at = |i: usize| -> Option<i32> { Some(i32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?)) };
        Some(match *b.first()? {
            1 => Msg::Hello(*b.get(1)?),
            2 => Msg::Enter(u16at(1)?),
            3 => Msg::Leave(u16at(1)?),
            4 => Msg::Release,
            5 => Msg::Move(i16at(1)?, i16at(3)?),
            6 => Msg::Button(u16at(1)?, u16at(3)?),
            7 => Msg::Key(u16at(1)?, u16at(3)?, *b.get(5)?),
            8 => Msg::Clip(String::from_utf8_lossy(&b[1..]).into_owned()),
            9 => Msg::M2(u16at(1)?, i16at(3)?, i16at(5)?, u16at(7)?),
            10 => Msg::Ping,
            14 => Msg::ClipImg(b[1..].to_vec()),
            15 => {
                let id = u32::from_le_bytes(b.get(1..5)?.try_into().ok()?);
                let count = u32::from_le_bytes(b.get(5..9)?.try_into().ok()?) as usize;
                if count > 20_000 {
                    return None;
                }
                let mut at = 9;
                let mut files = Vec::with_capacity(count.min(1024));
                for _ in 0..count {
                    let len = u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize;
                    at += 2;
                    let path = String::from_utf8_lossy(b.get(at..at + len)?).into_owned();
                    at += len;
                    let size = u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?);
                    at += 8;
                    files.push((path, size));
                }
                Msg::FileBegin(id, files)
            }
            16 => Msg::FileData(
                u32::from_le_bytes(b.get(1..5)?.try_into().ok()?),
                u32::from_le_bytes(b.get(5..9)?.try_into().ok()?),
                b.get(9..)?.to_vec(),
            ),
            17 => Msg::FileEnd(u32::from_le_bytes(b.get(1..5)?.try_into().ok()?)),
            13 => Msg::LeaveHome,
            11 => Msg::EnterFar(u16at(1)?),
            12 => Msg::LeaveFar(u16at(1)?),
            18 => Msg::EnterAt(i32at(1)?, i32at(5)?),
            19 => Msg::LeaveAt(i32at(1)?, i32at(5)?),
            21 => Msg::Layout(i32at(1)?, i32at(5)?),
            24 => Msg::Macs(*b.get(1)?, b[2..].chunks_exact(6).take(8).filter_map(|m| m.try_into().ok()).collect()),
            22 => Msg::Lock(*b.get(1)? != 0),
            23 => Msg::Name(crate::discovery::clean(&String::from_utf8_lossy(&b[1..]), 40)),
            20 => {
                let n = ((b.len() - 1) / 16).min(16);
                let mut list = Vec::with_capacity(n);
                for k in 0..n {
                    let at = 1 + k * 16;
                    list.push([i32at(at)?, i32at(at + 4)?, i32at(at + 8)?, i32at(at + 12)?]);
                }
                Msg::Monitors(list)
            }
            _ => return None,
        })
    }
}

struct Conn {
    stream: TcpStream,
    cipher: ChaCha20Poly1305,
    dir: u8,
    ctr: u64,
    tx: SyncSender<Vec<u8>>, // fila de envio: quem chama send() nunca bloqueia na rede
}

/// true se este PC foi quem abriu a conexao (usado para desempatar quando os dois
/// PCs tentam assumir o controle ao mesmo tempo).
pub static IS_CONNECTOR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

static CONN: Mutex<Option<Conn>> = Mutex::new(None);
static QUEUE: Mutex<Vec<Msg>> = Mutex::new(Vec::new());
static CONN_ID: AtomicU64 = AtomicU64::new(0);
/// bytes ja entregues a fila de envio e ainda nao escritos na rede (controle de fluxo dos arquivos)
static PENDING: AtomicUsize = AtomicUsize::new(0);

#[cfg_attr(not(windows), allow(dead_code))]
pub fn pending_bytes() -> usize {
    PENDING.load(Ordering::Relaxed)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn conn_id() -> u64 {
    CONN_ID.load(Ordering::SeqCst)
}
static WAKE: Mutex<Option<fn()>> = Mutex::new(None);

pub fn drain() -> Vec<Msg> {
    std::mem::take(&mut *QUEUE.lock().unwrap())
}

fn push(m: Msg) {
    QUEUE.lock().unwrap().push(m);
    if let Some(w) = *WAKE.lock().unwrap() {
        w();
    }
}

/// Traduz o erro de conexao em um motivo claro e uma sugestao.
fn explain_connect_error(e: &std::io::Error, ip: &str, port: u16) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        ConnectionRefused => format!(
            "O outro PC ({ip}) recusou a conexao: o Horus-control nao esta rodando la, ou a porta {port} la e diferente. Inicie o programa no outro PC primeiro."
        ),
        TimedOut | WouldBlock => format!(
            "Sem resposta de {ip}:{port}. Confira: o IP esta certo? o outro PC esta ligado e na mesma rede? o Firewall dele libera a porta {port} (rede privada)?"
        ),
        HostUnreachable | NetworkUnreachable => format!(
            "{ip} esta inalcancavel. Confira o IP e se os dois PCs estao na mesma rede (Wi-Fi de convidados costuma isolar os aparelhos)."
        ),
        _ => format!("Nao consegui conectar a {ip}:{port} ({e})."),
    }
}

/// Sem senha, so aceita quem esta na rede local (IPv4 privado, loopback ou link-local).
fn is_local_peer(s: &TcpStream) -> bool {
    match s.peer_addr().map(|a| a.ip()) {
        Ok(std::net::IpAddr::V4(v4)) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        Ok(std::net::IpAddr::V6(v6)) => v6.is_loopback(),
        Err(_) => false,
    }
}

pub fn is_connected() -> bool {
    CONN.lock().unwrap().is_some()
}

fn nonce(dir: u8, ctr: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[0] = dir;
    n[4..12].copy_from_slice(&ctr.to_le_bytes());
    n
}

pub fn derive_key(password: &str) -> [u8; 32] {
    let mut h: [u8; 32] = Sha256::digest(format!("horus-control-v1|{password}").as_bytes()).into();
    for _ in 0..200_000 {
        h = Sha256::digest(h).into();
    }
    h
}

pub fn send(m: &Msg) {
    let Some(plain) = m.encode() else { return };
    let mut g = CONN.lock().unwrap();
    let Some(c) = g.as_mut() else { return };
    let n = nonce(c.dir, c.ctr);
    c.ctr += 1;
    let Ok(ct) = c.cipher.encrypt(Nonce::from_slice(&n), plain.as_ref()) else { return };
    let mut frame = (ct.len() as u32).to_le_bytes().to_vec();
    frame.extend(ct);
    // so entrega a mensagem para a fila; quem escreve na rede e outra thread.
    // Se a fila encheu, a rede travou: derruba a conexao em vez de travar o PC.
    let flen = frame.len();
    PENDING.fetch_add(flen, Ordering::Relaxed);
    if c.tx.try_send(frame).is_err() {
        PENDING.fetch_sub(flen, Ordering::Relaxed);
        println!("[rede] Conexao perdida: a rede ficou lenta demais ou travou (fila de envio cheia).");
        let _ = c.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// Explica por que a leitura da conexao parou.
fn report_read_error(e: &std::io::Error) {
    use std::io::ErrorKind::*;
    match e.kind() {
        WouldBlock | TimedOut => println!(
            "[rede] Conexao perdida: o outro PC parou de responder ha mais de {}s (Wi-Fi caiu, o PC dormiu, travou ou o programa foi fechado).",
            HEARTBEAT_TIMEOUT.as_secs()
        ),
        UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe => {
            println!("[rede] Conexao perdida: o outro PC encerrou a conexao (programa fechado ou rede caiu).")
        }
        _ => println!("[rede] Conexao perdida: {e}."),
    }
}

fn session(mut stream: TcpStream, key: [u8; 32], connector: bool, my_side: u8) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(8)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3))); // escrita nunca pendura
    IS_CONNECTOR.store(connector, Ordering::SeqCst);
    let mut mine = [0u8; 16];
    if getrandom::getrandom(&mut mine).is_err() {
        return;
    }
    let mut theirs = [0u8; 16];
    // handshake: o conector fala primeiro
    let ok = if connector {
        stream.write_all(&mine).is_ok() && stream.read_exact(&mut theirs).is_ok()
    } else {
        stream.read_exact(&mut theirs).is_ok() && stream.write_all(&mine).is_ok()
    };
    if !ok {
        if connector {
            println!("[erro] O outro lado nao respondeu como o Horus-control: pode ser outro programa usando essa porta, uma versao diferente, ou a conexao caiu no meio.");
        } else {
            println!("[aviso] Alguem conectou mas nao era o Horus-control (descartado).");
        }
        return;
    }
    let (cn, ln) = if connector { (mine, theirs) } else { (theirs, mine) };
    let mut h = Sha256::new();
    h.update(key);
    h.update(cn);
    h.update(ln);
    let skey: [u8; 32] = h.finalize().into();
    let cipher = ChaCha20Poly1305::new(Key::from_slice(&skey));
    let send_dir = if connector { 0u8 } else { 1u8 };
    let recv_dir = 1 - send_dir;

    let id = CONN_ID.fetch_add(1, Ordering::SeqCst) + 1;
    {
        let Ok(wr) = stream.try_clone() else { return };
        let Ok(mut writer) = stream.try_clone() else { return };
        let (tx, rx) = sync_channel::<Vec<u8>>(SEND_QUEUE);
        // thread que escreve na rede, na ordem; encerra quando a conexao e substituida/limpa
        std::thread::spawn(move || {
            for frame in rx {
                let r = writer.write_all(&frame);
                PENDING.fetch_sub(frame.len(), Ordering::Relaxed);
                if r.is_err() {
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                    break;
                }
            }
        });
        let mut g = CONN.lock().unwrap();
        if let Some(old) = g.take() {
            let _ = old.stream.shutdown(std::net::Shutdown::Both);
        }
        *g = Some(Conn { stream: wr, cipher: cipher.clone(), dir: send_dir, ctr: 0, tx });
    }
    send(&Msg::Hello(my_side));

    // batimento: 1 mensagem por segundo mantem a conexao ativa (roteador/Wi-Fi nao
    // derrubam sessao ociosa) e deixa os dois lados perceberem uma queda em segundos.
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(1));
            if CONN_ID.load(Ordering::SeqCst) != id || !is_connected() {
                break;
            }
            send(&Msg::Ping);
        }
    });

    let mut ctr = 0u64;
    let mut first = true;
    loop {
        let mut len = [0u8; 4];
        if let Err(e) = stream.read_exact(&mut len) {
            report_read_error(&e);
            break;
        }
        let len = u32::from_le_bytes(len) as usize;
        if len > (1 << 25) {
            break;
        }
        let mut ct = vec![0u8; len];
        if let Err(e) = stream.read_exact(&mut ct) {
            report_read_error(&e);
            break;
        }
        let n = nonce(recv_dir, ctr);
        ctr += 1;
        let Ok(pt) = cipher.decrypt(Nonce::from_slice(&n), ct.as_ref()) else {
            println!("[erro] Senha diferente nos dois PCs (ou versoes diferentes do programa). Digite a mesma senha nos dois, ou deixe as duas em branco.");
            break;
        };
        let Some(msg) = Msg::decode(&pt) else { continue };
        if first {
            first = false;
            match msg {
                Msg::Hello(side) => {
                    // a partir daqui o outro PC manda um Ping por segundo: silencio = queda
                    let _ = stream.set_read_timeout(Some(HEARTBEAT_TIMEOUT));
                    push(Msg::Connected(side));
                    continue;
                }
                _ => break,
            }
        }
        if matches!(msg, Msg::Ping) {
            continue; // so serve para mostrar que o outro lado esta vivo
        }
        push(msg);
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
    let mut g = CONN.lock().unwrap();
    if CONN_ID.load(Ordering::SeqCst) == id {
        *g = None;
        drop(g);
        push(Msg::Disconnected);
    }
}

/// O endereco esta na faixa de rede escolhida? (sem faixa, todos estao)
fn in_range(a: &std::net::SocketAddr) -> bool {
    match a.ip() {
        std::net::IpAddr::V4(v4) => crate::range::allows(v4),
        std::net::IpAddr::V6(_) => crate::range::current().is_none(),
    }
}

/// Inicia a rede em segundo plano. `connect_to` = Some((ip, porta)) conecta; None escuta em `port`.
pub fn start(connect_to: Option<(String, u16)>, port: u16, password: &str, my_side: u8, wake: fn()) {
    *WAKE.lock().unwrap() = Some(wake);
    let key = derive_key(password);
    let open = password.is_empty(); // sem senha: so rede local
    crate::range::set(&std::env::var("HORUS_NET").unwrap_or_default());
    if let Some(r) = crate::range::current() {
        println!("[rede] usando so a faixa {r}");
        if !crate::discovery::local_ipv4s().iter().any(|ip| r.contains(*ip)) {
            println!("[aviso] Este PC nao tem IP na faixa {r} agora. Confira o cabo ou o Wi-Fi dessa rede, ou troque a faixa em Conexao.");
        }
    }
    match connect_to {
        Some((ip, p)) => {
            std::thread::spawn(move || {
                let mut last = String::new(); // so repete o erro quando o motivo muda
                loop {
                    let all: Vec<_> = (ip.as_str(), p).to_socket_addrs().map(|a| a.collect()).unwrap_or_default();
                    // um nome de PC pode ter um IP em cada rede: vale o da faixa escolhida
                    let addr = all.iter().copied().find(in_range);
                    match addr {
                        None if !all.is_empty() => {
                            let r = crate::range::current().map(|r| r.to_string()).unwrap_or_default();
                            let m = format!("O IP {ip} esta fora da faixa escolhida ({r}). Use o IP do outro PC nessa faixa, ou troque a faixa em Conexao.");
                            if m != last { println!("[erro] {m}"); last = m; }
                        }
                        None => {
                            let m = format!("O endereco \"{ip}\" nao e um IP valido. Confira o IP do outro PC (use o numero do ipconfig, como 192.168.0.15).");
                            if m != last { println!("[erro] {m}"); last = m; }
                        }
                        Some(a) => match TcpStream::connect_timeout(&a, Duration::from_secs(4)) {
                            Ok(s) => {
                                last.clear();
                                println!("[rede] conectado a {ip}:{p}");
                                session(s, key, true, my_side);
                                println!("[rede] conexao encerrada; tentando de novo...");
                            }
                            Err(e) => {
                                let m = explain_connect_error(&e, &ip, p);
                                if m != last { println!("[erro] {m}"); last = m; }
                            }
                        },
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
            });
        }
        None => {
            std::thread::spawn(move || {
                let l = match TcpListener::bind(("0.0.0.0", port)) {
                    Ok(l) => l,
                    Err(e) => {
                        println!("[erro] Nao consegui abrir a porta {port} para esperar o outro PC ({e}). Provavelmente outro programa (ou outra copia do Horus-control) ja usa essa porta: troque a porta nos dois PCs.");
                        return;
                    }
                };
                println!("[rede] aguardando conexao na porta {port}...");
                let mut refused = None; // o outro tenta de novo a cada segundo: avisa uma vez so
                for c in l.incoming() {
                    if let Ok(s) = c {
                        let from = s.peer_addr().ok();
                        if !from.as_ref().is_some_and(in_range) {
                            let ip = from.map(|a| a.ip());
                            if ip != refused {
                                println!("[aviso] Conexao de {} recusada: fora da faixa escolhida.", ip.map(|i| i.to_string()).unwrap_or_default());
                                refused = ip;
                            }
                            continue;
                        }
                        println!("[rede] conexao de {:?}", s.peer_addr().ok());
                        if open && !is_local_peer(&s) {
                            println!("[aviso] Conexao recusada: sem senha so aceito PCs da rede local.");
                            continue;
                        }
                        std::thread::spawn(move || session(s, key, false, my_side));
                    }
                }
            });
        }
    }
}
