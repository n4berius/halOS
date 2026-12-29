//! Which addresses a page may be read from: only those of the public internet. Everything near
//! this machine is refused: itself, its networks, linked machines and VPNs. The unit file closes
//! the usual private ranges a second time, in the kernel.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use anyhow::{Result, bail, ensure};
use reqwest::Url;

/// What an address is part of, as long as it is one of this machine's networks.
#[derive(Debug, Clone, Copy)]
pub struct Near(pub IpAddr, pub u8);

fn v4(a: Ipv4Addr) -> u32 {
    u32::from(a)
}

fn in_v4(a: Ipv4Addr, net: [u8; 4], bits: u8) -> bool {
    let mask = u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0);
    v4(a) & mask == v4(Ipv4Addr::from(net)) & mask
}

fn in_v6(a: Ipv6Addr, net: Ipv6Addr, bits: u8) -> bool {
    let mask = u128::MAX.checked_shl(128 - u32::from(bits)).unwrap_or(0);
    u128::from(a) & mask == u128::from(net) & mask
}

const NOT_PUBLIC_V4: [([u8; 4], u8); 14] = [
    ([0, 0, 0, 0], 8),
    ([10, 0, 0, 0], 8),
    ([100, 64, 0, 0], 10),
    ([127, 0, 0, 0], 8),
    ([169, 254, 0, 0], 16),
    ([172, 16, 0, 0], 12),
    ([192, 0, 0, 0], 24),
    ([192, 0, 2, 0], 24),
    ([192, 168, 0, 0], 16),
    ([198, 18, 0, 0], 15),
    ([198, 51, 100, 0], 24),
    ([203, 0, 113, 0], 24),
    ([224, 0, 0, 0], 4),
    ([240, 0, 0, 0], 4),
];

/// Whether the address is one of the public internet. For IPv6 only the range that is given out
/// for that counts, so local, mapped and translated addresses are all left out.
pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => !NOT_PUBLIC_V4.iter().any(|(n, bits)| in_v4(a, *n, *bits)),
        IpAddr::V6(a) => {
            let part = |first: u16, second: u16, bits| {
                in_v6(a, Ipv6Addr::new(first, second, 0, 0, 0, 0, 0, 0), bits)
            };
            part(0x2000, 0, 3)
                // Tunnels and documentation. A tunnel can carry an IPv4 address of any kind.
                && !part(0x2001, 0, 23)
                && !part(0x2001, 0xdb8, 32)
                && !part(0x2002, 0, 16)
                && !part(0x3fff, 0, 20)
        }
    }
}

/// Whether the address is in one of this machine's own networks. A home network with IPv6 has
/// addresses that look public, and its router often gives out more than one /64.
pub fn near(ip: IpAddr, own: &[Near]) -> bool {
    own.iter().any(|Near(o, bits)| match (ip, o) {
        (IpAddr::V4(a), IpAddr::V4(o)) => in_v4(a, o.octets(), (*bits).min(32)),
        (IpAddr::V6(a), IpAddr::V6(o)) => in_v6(a, *o, (*bits).min(56)),
        _ => false,
    })
}

/// The addresses of this machine's network ports, with the size of their networks.
pub fn own_networks() -> Vec<Near> {
    let mut out = Vec::new();
    let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
    // Safety: getifaddrs fills a list that is read here and then freed once.
    unsafe {
        if libc::getifaddrs(&mut first) != 0 {
            return out;
        }
        let mut at = first;
        while let Some(i) = at.as_ref() {
            at = i.ifa_next;
            let (Some(address), Some(mask)) = (read(i.ifa_addr), read(i.ifa_netmask)) else {
                continue;
            };
            let bits = match mask {
                IpAddr::V4(m) => u32::from(m).count_ones(),
                IpAddr::V6(m) => u128::from(m).count_ones(),
            };
            // A tunnel that carries everything says nothing about what is near.
            if bits > 0 {
                out.push(Near(address, bits as u8));
            }
        }
        libc::freeifaddrs(first);
    }
    out
}

/// Safety: `a` is null or points to a socket address that is as long as its family says.
unsafe fn read(a: *const libc::sockaddr) -> Option<IpAddr> {
    unsafe {
        match i32::from(a.as_ref()?.sa_family) {
            libc::AF_INET => {
                let a = a.cast::<libc::sockaddr_in>().read_unaligned();
                Some(Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes()).into())
            }
            libc::AF_INET6 => {
                let a = a.cast::<libc::sockaddr_in6>().read_unaligned();
                Some(Ipv6Addr::from(a.sin6_addr.s6_addr).into())
            }
            _ => None,
        }
    }
}

/// What may be reached. `test`: one address and port that tests may use though it is local.
#[derive(Clone, Copy, Default)]
pub struct Rules {
    pub test: Option<SocketAddr>,
}

pub const REFUSED: &str = "halOS only reads pages of the public internet, not of this machine or \
                           its networks.";

impl Rules {
    pub fn address(&self, ip: IpAddr, own: &[Near]) -> bool {
        self.test.is_some_and(|t| t.ip() == ip) || (public(ip) && !near(ip, own))
    }

    /// Checks what can be told from the address as written. Names are checked when they are
    /// looked up.
    pub fn url(&self, url: &Url) -> Result<()> {
        ensure!(
            matches!(url.scheme(), "http" | "https"),
            "Only addresses that start with http or https can be read."
        );
        ensure!(
            url.username().is_empty() && url.password().is_none(),
            "halOS doesn't send names or passwords in an address."
        );
        let Some(host) = url.host_str() else {
            bail!("That address has no name in it.");
        };
        let port = url.port_or_known_default().unwrap_or(0);
        let tested = self.test.is_some_and(|t| t.port() == port);
        ensure!(
            matches!(port, 80 | 443) || tested,
            "Only the usual web ports can be read."
        );
        if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
            ensure!(self.address(ip, &own_networks()), REFUSED);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn nothing_local_counts_as_public() {
        for s in [
            "127.0.0.1",
            "0.0.0.0",
            "10.1.2.3",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fe80::1",
            "fd00::1",
            "ff02::1",
            "::ffff:192.168.1.1",
            "::ffff:8.8.8.8",
            "64:ff9b::c0a8:101",
            "2002:c0a8:101::1",
            "2001:0:53aa:64c::1",
            "2001:db8::1",
        ] {
            assert!(!public(ip(s)), "{s}");
        }
        for s in [
            "8.8.8.8",
            "1.1.1.1",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700::1111",
        ] {
            assert!(public(ip(s)), "{s}");
        }
    }

    #[test]
    fn the_home_network_stays_near_also_with_public_looking_addresses() {
        let own = [
            Near(ip("2a02:8071:100:1200::5"), 128),
            Near(ip("203.0.114.7"), 24),
        ];
        assert!(near(ip("2a02:8071:100:1200::1"), &own));
        // Another network of the same router.
        assert!(near(ip("2a02:8071:100:12ff::1"), &own));
        assert!(!near(ip("2a02:8071:100:1300::1"), &own));
        assert!(near(ip("203.0.114.1"), &own));
        assert!(!near(ip("203.0.115.1"), &own));
        assert!(!own_networks().is_empty());
    }

    #[test]
    fn addresses_are_checked_as_written() {
        let r = Rules::default();
        let ok = |s: &str| r.url(&Url::parse(s).unwrap()).is_ok();
        assert!(ok("https://example.com/a") && ok("http://example.com:80/"));
        for s in [
            "file:///etc/passwd",
            "ftp://example.com/",
            "http://example.com:8080/",
            "http://a:b@example.com/",
            "http://127.0.0.1/",
            // Other ways to write the same.
            "http://2130706433/",
            "http://0x7f.1/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://192.168.0.1/",
        ] {
            assert!(!ok(s), "{s}");
        }
    }
}
