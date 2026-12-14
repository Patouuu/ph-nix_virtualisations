//! Pile réseau utilisateur filtrante pour le mode `internet_only`.
//!
//! QEMU est lancé avec `-netdev stream` connecté à un port local de Phénix :
//! chaque trame Ethernet de l'invité arrive ici (préfixe de longueur 4 octets).
//! - DHCP et DNS sont servis directement (10.0.2.2 passerelle, 10.0.2.3 DNS).
//! - Le TCP est terminé par smoltcp puis relayé vers la vraie destination
//!   **uniquement si** elle est une adresse IPv4 publique qui n'appartient pas à l'hôte.
//! - Tout le reste (UDP hors DNS, IPv6, LAN, boucle locale de l'hôte) est abandonné.
//! - Le coupe-circuit (`set_enabled(false)`) coupe toutes les connexions et refuse
//!   les nouvelles, en plus du `set_link` QMP.

pub mod packet;
pub mod policy;

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};
use std::time::Duration;

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{EthernetAddress, HardwareAddress, IpAddress, IpCidr, IpEndpoint};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use packet::{Frame, DNS_IP, GATEWAY_IP, GATEWAY_MAC};

const MAX_CONNS: usize = 256;
const SOCKET_BUF: usize = 128 * 1024;

/// Poignée de la pile d'une session ; l'abandon arrête la pile.
pub struct NetHandle {
    pub port: u16,
    enabled: watch::Sender<bool>,
    shutdown: watch::Sender<bool>,
}

impl NetHandle {
    pub fn set_enabled(&self, on: bool) {
        let _ = self.enabled.send(on);
    }
}

impl Drop for NetHandle {
    fn drop(&mut self) {
        let _ = self.shutdown.send(true);
    }
}

/// Ouvre l'écoute locale ; QEMU s'y connecte au démarrage.
pub async fn start(enabled: bool) -> std::io::Result<NetHandle> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let (en_tx, en_rx) = watch::channel(enabled);
    let (sd_tx, sd_rx) = watch::channel(false);
    tokio::spawn(async move {
        let mut sd = sd_rx.clone();
        let accepted = tokio::select! {
            r = listener.accept() => r.ok(),
            _ = sd.changed() => None,
            _ = tokio::time::sleep(Duration::from_secs(120)) => None,
        };
        drop(listener); // une seule connexion : celle de QEMU
        if let Some((stream, peer)) = accepted {
            if peer.ip().is_loopback() {
                run(stream, en_rx, sd_rx).await;
            }
        }
    });
    Ok(NetHandle { port, enabled: en_tx, shutdown: sd_tx })
}

// ------------------------------------------------------------ périphérique smoltcp

#[derive(Default)]
struct QueueDevice {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
}

struct QRx(Vec<u8>);
struct QTx<'a>(&'a mut VecDeque<Vec<u8>>);

impl RxToken for QRx {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&self.0)
    }
}

impl TxToken for QTx<'_> {
    fn consume<R, F>(self, len: usize, f: F) -> R
    where
        F: FnOnce(&mut [u8]) -> R,
    {
        let mut buf = vec![0u8; len];
        let r = f(&mut buf);
        self.0.push_back(buf);
        r
    }
}

impl Device for QueueDevice {
    type RxToken<'a> = QRx where Self: 'a;
    type TxToken<'a> = QTx<'a> where Self: 'a;

    fn receive(&mut self, _ts: SmolInstant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let frame = self.rx.pop_front()?;
        Some((QRx(frame), QTx(&mut self.tx)))
    }

    fn transmit(&mut self, _ts: SmolInstant) -> Option<Self::TxToken<'_>> {
        Some(QTx(&mut self.tx))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ethernet;
        caps.max_transmission_unit = 1514;
        caps
    }
}

// ------------------------------------------------------------ connexions relayées

type Key = (u16, Ipv4Addr, u16);

struct Conn {
    key: Key,
    handle: SocketHandle,
    to_host: Option<mpsc::Sender<Vec<u8>>>,
    from_host: mpsc::Receiver<Vec<u8>>,
    pending: Vec<u8>,
    pending_off: usize,
    host_eof: bool,
    close_sent: bool,
    created: std::time::Instant,
    task: JoinHandle<()>,
}

enum Ev {
    Wake,
    Failed(u64),
}

async fn host_conn(
    id: u64,
    dst: SocketAddrV4,
    mut to_host: mpsc::Receiver<Vec<u8>>,
    from_host: mpsc::Sender<Vec<u8>>,
    ev: mpsc::UnboundedSender<Ev>,
) {
    let target = policy::connect_target(dst);
    let stream = match tokio::time::timeout(Duration::from_secs(15), TcpStream::connect(target)).await {
        Ok(Ok(s)) => s,
        _ => {
            let _ = ev.send(Ev::Failed(id));
            return;
        }
    };
    stream.set_nodelay(true).ok();
    let (mut r, mut w) = stream.into_split();
    let ev_r = ev.clone();
    let reader = async move {
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match r.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if from_host.send(buf[..n].to_vec()).await.is_err() {
                        break;
                    }
                    let _ = ev_r.send(Ev::Wake);
                }
            }
        }
        drop(from_host); // signale la fin (EOF) à la pile
        let _ = ev_r.send(Ev::Wake);
    };
    let writer = async move {
        while let Some(d) = to_host.recv().await {
            if w.write_all(&d).await.is_err() {
                break;
            }
        }
        let _ = w.shutdown().await;
    };
    tokio::join!(reader, writer);
}

struct Stack {
    iface: Interface,
    device: QueueDevice,
    sockets: SocketSet<'static>,
    conns: HashMap<u64, Conn>,
    by_key: HashMap<Key, u64>,
    next_id: u64,
    ev_tx: mpsc::UnboundedSender<Ev>,
    out_tx: mpsc::UnboundedSender<Vec<u8>>,
    host_ips: Vec<Ipv4Addr>,
    enabled: bool,
}

impl Stack {
    fn handle_frame(&mut self, f: Vec<u8>) {
        let push = match packet::classify(&f) {
            Frame::Udp { src_mac, src_ip, dst_ip, src_port, dst_port, payload } => {
                if dst_port == 67 {
                    if let Some(reply) = packet::dhcp_reply(payload) {
                        let frame = packet::udp_frame([0xff; 6], GATEWAY_IP, Ipv4Addr::BROADCAST, 67, 68, &reply);
                        let _ = self.out_tx.send(frame);
                    }
                } else if dst_ip == DNS_IP && dst_port == 53 {
                    self.dns(src_mac, src_ip, src_port, payload);
                }
                false // autre UDP : abandonné
            }
            Frame::TcpSyn { src_port, dst_ip, dst_port } => {
                let key = (src_port, dst_ip, dst_port);
                if !self.by_key.contains_key(&key)
                    && self.enabled
                    && self.conns.len() < MAX_CONNS
                    && policy::allowed(dst_ip, &self.host_ips)
                {
                    self.open(key);
                }
                // Sans socket en écoute, smoltcp répond RST : connexion refusée.
                true
            }
            Frame::Other => true,
            Frame::Drop => false,
        };
        if push {
            self.device.rx.push_back(f);
        }
    }

    fn open(&mut self, key: Key) {
        let mut sock = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0u8; SOCKET_BUF]),
            tcp::SocketBuffer::new(vec![0u8; SOCKET_BUF]),
        );
        sock.set_nagle_enabled(false);
        let endpoint = IpEndpoint::new(IpAddress::from(key.1), key.2);
        if sock.listen(endpoint).is_err() {
            return;
        }
        let handle = self.sockets.add(sock);
        let id = self.next_id;
        self.next_id += 1;
        let (to_host_tx, to_host_rx) = mpsc::channel(64);
        let (from_host_tx, from_host_rx) = mpsc::channel(64);
        let task = tokio::spawn(host_conn(
            id,
            SocketAddrV4::new(key.1, key.2),
            to_host_rx,
            from_host_tx,
            self.ev_tx.clone(),
        ));
        self.conns.insert(
            id,
            Conn {
                key,
                handle,
                to_host: Some(to_host_tx),
                from_host: from_host_rx,
                pending: Vec::new(),
                pending_off: 0,
                host_eof: false,
                close_sent: false,
                created: std::time::Instant::now(),
                task,
            },
        );
        self.by_key.insert(key, id);
    }

    fn dns(&mut self, guest_mac: [u8; 6], guest_ip: Ipv4Addr, guest_port: u16, payload: &[u8]) {
        let Some(q) = packet::parse_dns_query(payload) else { return };
        let out = self.out_tx.clone();
        let enabled = self.enabled;
        let host_ips = self.host_ips.clone();
        tokio::spawn(async move {
            let resp = if !enabled {
                packet::dns_response(&q, 5, &[])
            } else if q.qtype == 1 {
                let lookup = tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host((q.name.as_str(), 0)));
                match lookup.await {
                    Ok(Ok(addrs)) => {
                        let mut ips: Vec<Ipv4Addr> = Vec::new();
                        for a in addrs {
                            if let IpAddr::V4(v4) = a.ip() {
                                if policy::allowed(v4, &host_ips) && !ips.contains(&v4) {
                                    ips.push(v4);
                                }
                            }
                        }
                        ips.truncate(8);
                        if ips.is_empty() {
                            packet::dns_response(&q, 3, &[])
                        } else {
                            packet::dns_response(&q, 0, &ips)
                        }
                    }
                    Ok(Err(_)) => packet::dns_response(&q, 3, &[]),
                    Err(_) => packet::dns_response(&q, 2, &[]),
                }
            } else {
                // AAAA et autres types : réponse vide (l'invité se rabat sur IPv4).
                packet::dns_response(&q, 0, &[])
            };
            let frame = packet::udp_frame(guest_mac, DNS_IP, guest_ip, 53, guest_port, &resp);
            let _ = out.send(frame);
        });
    }

    fn abort_all(&mut self) {
        for c in self.conns.values_mut() {
            self.sockets.get_mut::<tcp::Socket>(c.handle).abort();
            c.task.abort();
        }
    }

    fn pump(&mut self) {
        use tcp::State;
        let mut finished = Vec::new();
        for (id, c) in self.conns.iter_mut() {
            let s = self.sockets.get_mut::<tcp::Socket>(c.handle);
            let state = s.state();
            let handshaking = matches!(state, State::Listen | State::SynReceived);

            // invité -> hôte
            if let Some(tx) = &c.to_host {
                while s.can_recv() && tx.capacity() > 0 {
                    match s.recv(|b| (b.len(), b.to_vec())) {
                        Ok(d) if !d.is_empty() => {
                            if tx.try_send(d).is_err() {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                if !handshaking && !s.may_recv() && !s.can_recv() {
                    c.to_host = None; // FIN de l'invité -> fermeture en écriture côté hôte
                }
            }

            // hôte -> invité
            loop {
                if c.pending_off < c.pending.len() {
                    if !s.can_send() {
                        break;
                    }
                    match s.send_slice(&c.pending[c.pending_off..]) {
                        Ok(n) if n > 0 => c.pending_off += n,
                        _ => break,
                    }
                    if c.pending_off < c.pending.len() {
                        break;
                    }
                }
                match c.from_host.try_recv() {
                    Ok(d) => {
                        c.pending = d;
                        c.pending_off = 0;
                    }
                    Err(mpsc::error::TryRecvError::Empty) => break,
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        c.host_eof = true;
                        break;
                    }
                }
            }
            if c.host_eof && !handshaking && c.pending_off >= c.pending.len() && !c.close_sent {
                s.close();
                c.close_sent = true;
            }

            let stale_listen = state == State::Listen && c.created.elapsed() > Duration::from_secs(10);
            if matches!(state, State::Closed | State::TimeWait) || stale_listen {
                finished.push(*id);
            }
        }
        for id in finished {
            if let Some(c) = self.conns.remove(&id) {
                c.task.abort();
                self.by_key.remove(&c.key);
                self.sockets.remove(c.handle);
            }
        }
    }

    fn poll(&mut self) {
        self.iface.poll(SmolInstant::now(), &mut self.device, &mut self.sockets);
    }

    fn flush(&mut self) {
        while let Some(f) = self.device.tx.pop_front() {
            let _ = self.out_tx.send(f);
        }
    }
}

async fn run(stream: TcpStream, mut en_rx: watch::Receiver<bool>, mut sd_rx: watch::Receiver<bool>) {
    stream.set_nodelay(true).ok();
    let (mut rd, mut wr) = stream.into_split();

    // Écriture vers QEMU : [longueur u32 BE][trame]
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let writer = tokio::spawn(async move {
        while let Some(f) = out_rx.recv().await {
            if wr.write_all(&(f.len() as u32).to_be_bytes()).await.is_err() || wr.write_all(&f).await.is_err() {
                break;
            }
        }
    });

    // Lecture depuis QEMU
    let (in_tx, mut in_rx) = mpsc::channel::<Vec<u8>>(1024);
    let reader = tokio::spawn(async move {
        loop {
            let mut len = [0u8; 4];
            if rd.read_exact(&mut len).await.is_err() {
                break;
            }
            let n = u32::from_be_bytes(len) as usize;
            if n == 0 || n > 65_536 {
                break;
            }
            let mut buf = vec![0u8; n];
            if rd.read_exact(&mut buf).await.is_err() || in_tx.send(buf).await.is_err() {
                break;
            }
        }
    });

    let mut device = QueueDevice::default();
    let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(GATEWAY_MAC)));
    config.random_seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x5eed);
    let mut iface = Interface::new(config, &mut device, SmolInstant::now());
    iface.update_ip_addrs(|addrs| {
        let _ = addrs.push(IpCidr::new(IpAddress::from(GATEWAY_IP), 24));
        let _ = addrs.push(IpCidr::new(IpAddress::from(DNS_IP), 24));
    });
    iface.set_any_ip(true);
    let _ = iface.routes_mut().add_default_ipv4_route(GATEWAY_IP);

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<Ev>();
    let mut st = Stack {
        iface,
        device,
        sockets: SocketSet::new(vec![]),
        conns: HashMap::new(),
        by_key: HashMap::new(),
        next_id: 1,
        ev_tx,
        out_tx,
        host_ips: policy::host_addresses(),
        enabled: *en_rx.borrow(),
    };
    let mut refresh = tokio::time::interval(Duration::from_secs(30));

    loop {
        let delay = st
            .iface
            .poll_delay(SmolInstant::now(), &st.sockets)
            .map(|d| Duration::from_micros(d.total_micros()))
            .unwrap_or(Duration::from_millis(100))
            .min(Duration::from_millis(100));

        tokio::select! {
            f = in_rx.recv() => match f {
                Some(f) => {
                    st.handle_frame(f);
                    while let Ok(f) = in_rx.try_recv() {
                        st.handle_frame(f);
                    }
                }
                None => break, // QEMU s'est arrêté
            },
            Some(ev) = ev_rx.recv() => {
                let mut evs = vec![ev];
                while let Ok(e) = ev_rx.try_recv() {
                    evs.push(e);
                }
                for e in evs {
                    if let Ev::Failed(id) = e {
                        if let Some(c) = st.conns.get(&id) {
                            st.sockets.get_mut::<tcp::Socket>(c.handle).abort();
                        }
                    }
                }
            }
            r = en_rx.changed() => {
                if r.is_err() {
                    break;
                }
                st.enabled = *en_rx.borrow();
                if !st.enabled {
                    st.abort_all();
                }
            }
            r = sd_rx.changed() => {
                if r.is_err() || *sd_rx.borrow() {
                    break;
                }
            }
            _ = refresh.tick() => {
                st.host_ips = policy::host_addresses();
            }
            _ = tokio::time::sleep(delay) => {}
        }

        st.poll();
        st.pump();
        st.poll();
        st.flush();
    }

    st.abort_all();
    reader.abort();
    writer.abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simule un invité (smoltcp) branché sur la pile comme le ferait QEMU.
    #[tokio::test(flavor = "multi_thread")]
    async fn relays_public_and_refuses_host() {
        // Serveur écho local, exposé à l'invité sous une IP publique fictive.
        let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_port = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = echo.accept().await {
                tokio::spawn(async move {
                    let (mut r, mut w) = s.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        let public = Ipv4Addr::new(93, 184, 215, 14);
        *policy::TEST_REDIRECT.lock().unwrap() = Some((public, SocketAddrV4::new(Ipv4Addr::LOCALHOST, echo_port)));

        let handle = start(true).await.unwrap();
        let qemu = TcpStream::connect(("127.0.0.1", handle.port)).await.unwrap();
        let (mut rd, mut wr) = qemu.into_split();
        let (in_tx, mut in_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            loop {
                let mut len = [0u8; 4];
                if rd.read_exact(&mut len).await.is_err() {
                    break;
                }
                let mut b = vec![0u8; u32::from_be_bytes(len) as usize];
                if rd.read_exact(&mut b).await.is_err() || in_tx.send(b).is_err() {
                    break;
                }
            }
        });

        let mut dev = QueueDevice::default();
        let cfg = Config::new(HardwareAddress::Ethernet(EthernetAddress([0x52, 0x54, 0, 0x12, 0x34, 0x56])));
        let mut iface = Interface::new(cfg, &mut dev, SmolInstant::now());
        iface.update_ip_addrs(|a| {
            a.push(IpCidr::new(IpAddress::from(packet::GUEST_IP), 24)).unwrap();
        });
        iface.routes_mut().add_default_ipv4_route(GATEWAY_IP).unwrap();
        let mut sockets = SocketSet::new(vec![]);
        let mk = || tcp::Socket::new(tcp::SocketBuffer::new(vec![0; 8192]), tcp::SocketBuffer::new(vec![0; 8192]));

        let mut ok_sock = mk();
        ok_sock.connect(iface.context(), (IpAddress::from(public), 7), 49152).unwrap();
        let ok_h = sockets.add(ok_sock);
        let mut lan_sock = mk();
        lan_sock.connect(iface.context(), (IpAddress::from(GATEWAY_IP), 80), 49153).unwrap();
        let lan_h = sockets.add(lan_sock);

        let mut sent = false;
        let mut echoed = Vec::new();
        let mut lan_refused = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            while let Ok(f) = in_rx.try_recv() {
                dev.rx.push_back(f);
            }
            iface.poll(SmolInstant::now(), &mut dev, &mut sockets);
            while let Some(f) = dev.tx.pop_front() {
                wr.write_all(&(f.len() as u32).to_be_bytes()).await.unwrap();
                wr.write_all(&f).await.unwrap();
            }
            let s = sockets.get_mut::<tcp::Socket>(ok_h);
            if s.may_send() && !sent {
                s.send_slice(b"bonjour").unwrap();
                sent = true;
            }
            if s.can_recv() {
                s.recv(|b| {
                    echoed.extend_from_slice(b);
                    (b.len(), ())
                })
                .unwrap();
            }
            if sockets.get::<tcp::Socket>(lan_h).state() == tcp::State::Closed {
                lan_refused = true;
            }
            if echoed == b"bonjour" && lan_refused {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(echoed, b"bonjour", "le relais TCP vers une IP publique doit fonctionner");
        assert!(lan_refused, "la passerelle/hôte (10.0.2.2) doit être refusée");

        // Coupe-circuit : la connexion établie doit être coupée immédiatement.
        handle.set_enabled(false);
        let mut cut = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            while let Ok(f) = in_rx.try_recv() {
                dev.rx.push_back(f);
            }
            iface.poll(SmolInstant::now(), &mut dev, &mut sockets);
            while let Some(f) = dev.tx.pop_front() {
                wr.write_all(&(f.len() as u32).to_be_bytes()).await.unwrap();
                wr.write_all(&f).await.unwrap();
            }
            if sockets.get::<tcp::Socket>(ok_h).state() == tcp::State::Closed {
                cut = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        *policy::TEST_REDIRECT.lock().unwrap() = None;
        assert!(cut, "le coupe-circuit doit couper les connexions ouvertes");
    }
}
