//! Where a request comes from: the local network or farther away.

use std::io;
use std::net::{IpAddr, SocketAddr};

use axum::extract::connect_info::Connected;
use axum::serve::IncomingStream;
use tokio::net::TcpListener;

#[derive(Debug, Clone, Copy)]
pub struct Visitor {
    /// In the local network, or this machine itself. Behind a listed proxy this and `from` are about
    /// its visitor, see proxy.rs. Behind any other that says so, nobody is near.
    pub near: bool,
    /// Its address. One home shares the first half of an IPv6 address, so that half stands for it.
    pub from: IpAddr,
    /// The whole address, as it is.
    pub address: IpAddr,
    /// The address of this machine that was asked.
    pub at: Option<IpAddr>,
}

impl Visitor {
    pub fn new(from: SocketAddr, to: io::Result<SocketAddr>) -> Visitor {
        Visitor::of(from.ip(), to.ok().map(|a| a.ip()))
    }

    pub fn of(from: IpAddr, at: Option<IpAddr>) -> Visitor {
        Visitor {
            near: is_near(from, at),
            from: network(from),
            address: from.to_canonical(),
            at,
        }
    }
}

impl Connected<IncomingStream<'_, TcpListener>> for Visitor {
    fn connect_info(s: IncomingStream<'_, TcpListener>) -> Visitor {
        Visitor::new(*s.remote_addr(), s.io().local_addr())
    }
}

fn network(from: IpAddr) -> IpAddr {
    match from.to_canonical() {
        IpAddr::V6(a) => {
            let s = a.segments();
            IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
        }
        a => a,
    }
}

/// `to` is the address of this machine that was asked.
fn is_near(from: IpAddr, to: Option<IpAddr>) -> bool {
    // The service listens for both kinds at once, and gets IPv4 as ::ffff:192.168.1.20.
    match (from.to_canonical(), to.map(|a| a.to_canonical())) {
        (IpAddr::V4(a), _) => a.is_private() || a.is_loopback() || a.is_link_local(),
        (IpAddr::V6(a), to) => {
            let local = a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local();
            // At home IPv6 addresses are public too. One network shares the first half.
            let same = matches!(to, Some(IpAddr::V6(b)) if a.segments()[..4] == b.segments()[..4]);
            local || same
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_home_is_one_address() {
        let of = |a: &str| network(a.parse().unwrap()).to_string();
        assert_eq!(of("::ffff:192.168.1.5"), "192.168.1.5");
        assert_eq!(of("203.0.113.9"), "203.0.113.9");
        assert_eq!(of("2001:db8:1:2:aaaa::1"), of("2001:db8:1:2::5"));
        assert_ne!(of("2001:db8:1:3::5"), of("2001:db8:1:2::5"));
    }

    #[test]
    fn the_local_network_is_near_and_the_internet_is_not() {
        let near = |from: &str, to: &str| is_near(from.parse().unwrap(), to.parse().ok());
        for from in [
            "192.168.1.5",
            "::ffff:10.0.0.7",
            "172.16.3.4",
            "127.0.0.1",
            "::1",
            "fe80::1",
            "fd00::1",
        ] {
            assert!(near(from, "::ffff:192.168.1.20"), "{from}");
        }
        assert!(near("2001:db8:1:2::5", "2001:db8:1:2:aaaa::1"));
        assert!(!near("2001:db8:1:3::5", "2001:db8:1:2:aaaa::1"));
        assert!(!near("2001:db8:1:2::5", ""));
        // A public IPv4 network can have strangers in it, and so can a provider's shared one.
        for from in ["203.0.113.9", "::ffff:203.0.113.9", "100.64.0.9"] {
            assert!(!near(from, "::ffff:203.0.113.10"), "{from}");
        }
    }
}
