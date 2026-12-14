//! Politique de destination du mode `internet_only` :
//! seules les adresses IPv4 publiques sont joignables ; le LAN, la boucle locale,
//! les plages réservées et les adresses propres à l'hôte sont refusés.

use std::net::{IpAddr, Ipv4Addr};

pub fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_unspecified()
        || ip.is_documentation()
        || o[0] == 0                                   // 0.0.0.0/8
        || (o[0] == 100 && (o[1] & 0xC0) == 64)       // 100.64.0.0/10 (CGNAT)
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)    // 192.0.0.0/24
        || (o[0] == 198 && (o[1] & 0xFE) == 18)       // 198.18.0.0/15
        || o[0] >= 240) // 240.0.0.0/4 réservé
}

/// Adresses IPv4 de l'hôte (toutes interfaces), refusées même si publiques.
pub fn host_addresses() -> Vec<Ipv4Addr> {
    if_addrs::get_if_addrs()
        .map(|list| {
            list.into_iter()
                .filter_map(|i| match i.ip() {
                    IpAddr::V4(v4) => Some(v4),
                    IpAddr::V6(_) => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn allowed(ip: Ipv4Addr, host_ips: &[Ipv4Addr]) -> bool {
    is_public_ipv4(ip) && !host_ips.contains(&ip)
}

/// Tests uniquement : redirige une IP publique fictive vers un serveur local.
#[cfg(test)]
pub static TEST_REDIRECT: std::sync::Mutex<Option<(Ipv4Addr, std::net::SocketAddrV4)>> = std::sync::Mutex::new(None);

/// Adresse réellement contactée par l'hôte pour une destination autorisée.
pub fn connect_target(dst: std::net::SocketAddrV4) -> std::net::SocketAddrV4 {
    #[cfg(test)]
    if let Some((ip, target)) = *TEST_REDIRECT.lock().unwrap() {
        if ip == *dst.ip() {
            return target;
        }
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_lan_and_reserved() {
        for ip in [
            "10.0.2.2", "192.168.1.1", "172.16.5.4", "127.0.0.1", "169.254.1.1", "100.64.0.1", "0.1.2.3",
            "224.0.0.1", "255.255.255.255", "198.18.0.1", "240.0.0.1",
        ] {
            assert!(!is_public_ipv4(ip.parse().unwrap()), "{ip} devrait être bloquée");
        }
    }

    #[test]
    fn allows_public() {
        for ip in ["1.1.1.1", "8.8.8.8", "151.101.1.69", "172.32.0.1"] {
            assert!(is_public_ipv4(ip.parse().unwrap()), "{ip} devrait être autorisée");
        }
    }

    #[test]
    fn blocks_host_own_ip() {
        let host = vec!["203.0.113.7".parse().unwrap(), "88.12.4.2".parse().unwrap()];
        assert!(!allowed("88.12.4.2".parse().unwrap(), &host));
        assert!(allowed("88.12.4.3".parse().unwrap(), &host));
    }
}
