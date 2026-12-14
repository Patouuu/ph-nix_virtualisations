//! Analyse minimale des trames Ethernet/IPv4 et construction des réponses
//! DHCP et DNS (UDP) envoyées directement à l'invité.

use std::net::Ipv4Addr;

pub const GATEWAY_IP: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
pub const DNS_IP: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 3);
pub const GUEST_IP: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 15);
pub const NETMASK: Ipv4Addr = Ipv4Addr::new(255, 255, 255, 0);
pub const GATEWAY_MAC: [u8; 6] = [0x52, 0x55, 0x0a, 0x00, 0x02, 0x02];

#[derive(Debug, PartialEq, Eq)]
pub enum Frame<'a> {
    Udp { src_mac: [u8; 6], src_ip: Ipv4Addr, dst_ip: Ipv4Addr, src_port: u16, dst_port: u16, payload: &'a [u8] },
    TcpSyn { src_port: u16, dst_ip: Ipv4Addr, dst_port: u16 },
    /// Autre trame (ARP, TCP établi, ICMP…) : confiée à smoltcp.
    Other,
    /// Trame à ignorer (IPv6, UDP non géré…).
    Drop,
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

pub fn classify(f: &[u8]) -> Frame<'_> {
    if f.len() < 14 {
        return Frame::Drop;
    }
    match be16(&f[12..14]) {
        0x0806 => Frame::Other, // ARP
        0x0800 => {
            let ip = &f[14..];
            if ip.len() < 20 || ip[0] >> 4 != 4 {
                return Frame::Drop;
            }
            let ihl = ((ip[0] & 0x0f) as usize) * 4;
            let total = (be16(&ip[2..4]) as usize).min(ip.len());
            if ihl < 20 || total < ihl {
                return Frame::Drop;
            }
            let src_ip = Ipv4Addr::new(ip[12], ip[13], ip[14], ip[15]);
            let dst_ip = Ipv4Addr::new(ip[16], ip[17], ip[18], ip[19]);
            let l4 = &ip[ihl..total];
            match ip[9] {
                17 if l4.len() >= 8 => {
                    let ulen = (be16(&l4[4..6]) as usize).clamp(8, l4.len());
                    let mut src_mac = [0u8; 6];
                    src_mac.copy_from_slice(&f[6..12]);
                    Frame::Udp {
                        src_mac,
                        src_ip,
                        dst_ip,
                        src_port: be16(&l4[0..2]),
                        dst_port: be16(&l4[2..4]),
                        payload: &l4[8..ulen],
                    }
                }
                6 if l4.len() >= 20 => {
                    let flags = l4[13];
                    let syn = flags & 0x02 != 0;
                    let ack = flags & 0x10 != 0;
                    if syn && !ack {
                        Frame::TcpSyn { src_port: be16(&l4[0..2]), dst_ip, dst_port: be16(&l4[2..4]) }
                    } else {
                        Frame::Other
                    }
                }
                1 => Frame::Other,
                _ => Frame::Drop,
            }
        }
        _ => Frame::Drop,
    }
}

fn ip_checksum(header: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    for chunk in header.chunks(2) {
        let word = if chunk.len() == 2 { u16::from_be_bytes([chunk[0], chunk[1]]) } else { (chunk[0] as u16) << 8 };
        sum += word as u32;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

#[allow(clippy::too_many_arguments)]
pub fn udp_frame(
    dst_mac: [u8; 6],
    src_ip: Ipv4Addr,
    dst_ip: Ipv4Addr,
    src_port: u16,
    dst_port: u16,
    payload: &[u8],
) -> Vec<u8> {
    let udp_len = 8 + payload.len();
    let ip_len = 20 + udp_len;
    let mut f = Vec::with_capacity(14 + ip_len);
    f.extend_from_slice(&dst_mac);
    f.extend_from_slice(&GATEWAY_MAC);
    f.extend_from_slice(&[0x08, 0x00]);
    let mut ip = [0u8; 20];
    ip[0] = 0x45;
    ip[2..4].copy_from_slice(&(ip_len as u16).to_be_bytes());
    ip[8] = 64;
    ip[9] = 17;
    ip[12..16].copy_from_slice(&src_ip.octets());
    ip[16..20].copy_from_slice(&dst_ip.octets());
    let c = ip_checksum(&ip);
    ip[10..12].copy_from_slice(&c.to_be_bytes());
    f.extend_from_slice(&ip);
    f.extend_from_slice(&src_port.to_be_bytes());
    f.extend_from_slice(&dst_port.to_be_bytes());
    f.extend_from_slice(&(udp_len as u16).to_be_bytes());
    f.extend_from_slice(&[0, 0]); // somme de contrôle UDP facultative en IPv4
    f.extend_from_slice(payload);
    f
}

// ---------------------------------------------------------------- DHCP

/// Répond à DHCPDISCOVER (offre) et DHCPREQUEST (accusé) : l'invité reçoit
/// toujours 10.0.2.15/24, passerelle 10.0.2.2, DNS 10.0.2.3.
pub fn dhcp_reply(req: &[u8]) -> Option<Vec<u8>> {
    if req.len() < 240 || req[0] != 1 || req[236..240] != [99, 130, 83, 99] {
        return None;
    }
    let mut msg_type = 0u8;
    let mut i = 240;
    while i < req.len() {
        let code = req[i];
        if code == 255 {
            break;
        }
        if code == 0 {
            i += 1;
            continue;
        }
        if i + 1 >= req.len() {
            break;
        }
        let len = req[i + 1] as usize;
        if code == 53 && len >= 1 && i + 2 < req.len() {
            msg_type = req[i + 2];
        }
        i += 2 + len;
    }
    let reply_type = match msg_type {
        1 => 2, // DISCOVER -> OFFER
        3 => 5, // REQUEST -> ACK
        _ => return None,
    };
    let mut r = vec![0u8; 240];
    r[0] = 2; // BOOTREPLY
    r[1] = 1;
    r[2] = 6;
    r[4..8].copy_from_slice(&req[4..8]); // xid
    r[10..12].copy_from_slice(&req[10..12]); // flags
    r[16..20].copy_from_slice(&GUEST_IP.octets()); // yiaddr
    r[20..24].copy_from_slice(&GATEWAY_IP.octets()); // siaddr
    r[28..44].copy_from_slice(&req[28..44]); // chaddr
    r[236..240].copy_from_slice(&[99, 130, 83, 99]);
    let mut opt = |code: u8, data: &[u8]| {
        r.push(code);
        r.push(data.len() as u8);
        r.extend_from_slice(data);
    };
    opt(53, &[reply_type]);
    opt(54, &GATEWAY_IP.octets());
    opt(51, &86_400u32.to_be_bytes());
    opt(1, &NETMASK.octets());
    opt(3, &GATEWAY_IP.octets());
    opt(6, &DNS_IP.octets());
    r.push(255);
    if r.len() < 300 {
        r.resize(300, 0);
    }
    Some(r)
}

// ---------------------------------------------------------------- DNS

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsQuery {
    pub id: u16,
    pub rd: bool,
    pub name: String,
    pub qtype: u16,
    /// Section question brute (nom + type + classe) recopiée dans la réponse.
    pub question: Vec<u8>,
}

pub fn parse_dns_query(p: &[u8]) -> Option<DnsQuery> {
    if p.len() < 12 {
        return None;
    }
    let id = be16(&p[0..2]);
    let flags = be16(&p[2..4]);
    if flags & 0x8000 != 0 || be16(&p[4..6]) != 1 {
        return None; // réponse ou plusieurs questions : ignoré
    }
    let mut i = 12;
    let mut labels = Vec::new();
    loop {
        let len = *p.get(i)? as usize;
        if len == 0 {
            i += 1;
            break;
        }
        if len & 0xC0 != 0 || len > 63 {
            return None;
        }
        let label = p.get(i + 1..i + 1 + len)?;
        labels.push(String::from_utf8_lossy(label).to_string());
        i += 1 + len;
    }
    let qtype = be16(p.get(i..i + 2)?);
    p.get(i + 2..i + 4)?;
    Some(DnsQuery { id, rd: flags & 0x0100 != 0, name: labels.join("."), qtype, question: p[12..i + 4].to_vec() })
}

/// `rcode` : 0 = NOERROR, 3 = NXDOMAIN, 5 = REFUSED.
pub fn dns_response(q: &DnsQuery, rcode: u8, answers: &[Ipv4Addr]) -> Vec<u8> {
    let mut r = Vec::with_capacity(64 + answers.len() * 16);
    r.extend_from_slice(&q.id.to_be_bytes());
    let mut flags: u16 = 0x8000 | 0x0080 | (rcode as u16 & 0x0f); // QR + RA
    if q.rd {
        flags |= 0x0100;
    }
    r.extend_from_slice(&flags.to_be_bytes());
    r.extend_from_slice(&1u16.to_be_bytes());
    r.extend_from_slice(&(answers.len() as u16).to_be_bytes());
    r.extend_from_slice(&[0, 0, 0, 0]);
    r.extend_from_slice(&q.question);
    for ip in answers {
        r.extend_from_slice(&[0xC0, 0x0C]); // pointeur vers le nom de la question
        r.extend_from_slice(&1u16.to_be_bytes()); // A
        r.extend_from_slice(&1u16.to_be_bytes()); // IN
        r.extend_from_slice(&60u32.to_be_bytes()); // TTL
        r.extend_from_slice(&4u16.to_be_bytes());
        r.extend_from_slice(&ip.octets());
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(name: &str, qtype: u16) -> Vec<u8> {
        let mut p = vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for l in name.split('.') {
            p.push(l.len() as u8);
            p.extend_from_slice(l.as_bytes());
        }
        p.push(0);
        p.extend_from_slice(&qtype.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p
    }

    #[test]
    fn dns_roundtrip() {
        let q = parse_dns_query(&query("example.org", 1)).unwrap();
        assert_eq!(q.name, "example.org");
        assert_eq!(q.qtype, 1);
        let r = dns_response(&q, 0, &[Ipv4Addr::new(93, 184, 215, 14)]);
        assert_eq!(&r[0..2], &[0x12, 0x34]);
        assert_eq!(be16(&r[6..8]), 1);
        assert_eq!(&r[r.len() - 4..], &[93, 184, 215, 14]);
    }

    #[test]
    fn dhcp_discover_gets_offer() {
        let mut req = vec![0u8; 240];
        req[0] = 1;
        req[4..8].copy_from_slice(&[1, 2, 3, 4]);
        req[28..34].copy_from_slice(&[0x52, 0x54, 0, 0x12, 0x34, 0x56]);
        req[236..240].copy_from_slice(&[99, 130, 83, 99]);
        req.extend_from_slice(&[53, 1, 1, 255]);
        let r = dhcp_reply(&req).unwrap();
        assert_eq!(r[0], 2);
        assert_eq!(&r[16..20], &GUEST_IP.octets());
        assert_eq!(&r[240..243], &[53, 1, 2]);
    }

    #[test]
    fn classify_udp_frame() {
        let f = udp_frame([0xff; 6], GUEST_IP, DNS_IP, 5353, 53, b"abc");
        match classify(&f) {
            Frame::Udp { dst_port, payload, .. } => {
                assert_eq!(dst_port, 53);
                assert_eq!(payload, b"abc");
            }
            other => panic!("{other:?}"),
        }
    }
}
