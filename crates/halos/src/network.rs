//! The addresses of the machine's wired network ports, through NetworkManager.

use std::net::Ipv4Addr;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::system::run;

/// The name that opens halOS from other machines, such as halos.local. systemd-resolved answers to it,
/// and adds a number when another machine on the network has it already.
pub fn local_name() -> Option<String> {
    let out = run(Command::new("busctl").args([
        "get-property",
        "org.freedesktop.resolve1",
        "/org/freedesktop/resolve1",
        "org.freedesktop.resolve1.Manager",
        "LLMNRHostname",
    ]));
    local_name_in(&out.ok()?)
}

/// busctl prints the type and the value: s "halos"
fn local_name_in(out: &str) -> Option<String> {
    let name = out.trim().strip_prefix("s \"")?.strip_suffix('"')?;
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
    (!name.is_empty() && name.chars().all(plain)).then(|| format!("{name}.local"))
}

/// What nmcli is told about a port: pairs of a property and its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings(Vec<(&'static str, String)>);

const METHOD: &str = "ipv4.method";
const PROPERTIES: [&str; 4] = [METHOD, "ipv4.addresses", "ipv4.gateway", "ipv4.dns"];

impl Settings {
    /// The router gives the address.
    pub fn automatic() -> Settings {
        Settings::from(["auto", "", "", ""])
    }

    fn from(values: [&str; 4]) -> Settings {
        Settings(
            PROPERTIES
                .into_iter()
                .zip(values.map(str::to_owned))
                .collect(),
        )
    }

    /// An address with its size, such as 192.168.1.20/24. Without a DNS server the router is it.
    pub fn fixed(address: &str, gateway: &str, dns: &str) -> Result<Settings> {
        let (ip, bits) = address
            .split_once('/')
            .context("the address needs its size, such as /24")?;
        let ip: Ipv4Addr = ip.parse().context("that isn't an address")?;
        let bits: u32 = bits.parse().context("the size after / must be a number")?;
        ensure!(
            (1..=30).contains(&bits),
            "the size after / must be from 1 to 30"
        );
        let router: Ipv4Addr = gateway.parse().context("the router isn't an address")?;
        let mask = u32::MAX << (32 - bits);
        ensure!(
            u32::from(ip) & mask == u32::from(router) & mask && ip != router,
            "the address and the router must be different and in the same network"
        );
        let dns: Ipv4Addr = if dns.is_empty() {
            router
        } else {
            dns.parse().context("the DNS server isn't an address")?
        };
        Ok(Settings::from([
            "manual",
            &format!("{ip}/{bits}"),
            &router.to_string(),
            &dns.to_string(),
        ]))
    }
}

/// The names of the wired ports.
pub fn ports() -> Result<Vec<String>> {
    let out = run(Command::new("nmcli").args(["-t", "-f", "DEVICE,TYPE", "device"]))?;
    Ok(wired_ports(&out))
}

fn wired_ports(nmcli: &str) -> Vec<String> {
    nmcli
        .lines()
        .filter_map(|l| l.strip_suffix(":ethernet"))
        .map(str::to_owned)
        .collect()
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Port {
    pub name: String,
    pub connected: bool,
    /// The router gives the address.
    pub automatic: bool,
    pub address: String,
    pub gateway: String,
    pub dns: String,
    #[serde(skip)]
    connection: String,
}

/// What a port uses now.
pub fn look(name: &str) -> Result<Port> {
    let fields = "GENERAL.STATE,GENERAL.CONNECTION,IP4.ADDRESS,IP4.GATEWAY,IP4.DNS";
    let out = run(Command::new("nmcli").args(["-t", "-f", fields, "device", "show", name]))?;
    let mut p = read_port(name, &out);
    if !p.connection.is_empty() {
        let method =
            run(Command::new("nmcli").args(["-g", METHOD, "connection", "show", &p.connection]))?;
        p.automatic = method.trim() == "auto";
    }
    Ok(p)
}

fn read_port(name: &str, nmcli: &str) -> Port {
    let get = |key: &str| {
        nmcli
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.split('[').next() == Some(key))
            .map_or(String::new(), |(_, v)| v.trim().replace("\\:", ":"))
    };
    Port {
        name: name.into(),
        connected: get("GENERAL.STATE").starts_with("100"),
        automatic: true,
        address: get("IP4.ADDRESS"),
        gateway: get("IP4.GATEWAY"),
        dns: get("IP4.DNS"),
        connection: get("GENERAL.CONNECTION"),
    }
}

/// How a port was set up before a change.
pub struct Before {
    port: String,
    /// The connection it used.
    connection: String,
    /// What halOS's own connection for it said. None: there was none yet.
    own: Option<Settings>,
}

pub fn before(port: &str) -> Result<Before> {
    let out = run(Command::new("nmcli").args([
        "-g",
        &PROPERTIES.join(","),
        "connection",
        "show",
        &own_name(port),
    ]));
    let own = out.ok().map(|o| {
        let mut lines = o.lines().map(str::trim);
        Settings::from(std::array::from_fn(|_| lines.next().unwrap_or("")))
    });
    Ok(Before {
        port: port.into(),
        connection: look(port)?.connection,
        own,
    })
}

impl Before {
    pub fn put_back(&self) -> Result<()> {
        let own = own_name(&self.port);
        match &self.own {
            Some(s) => modify(&own, s)?,
            None => {
                run(Command::new("nmcli").args(["connection", "delete", &own]))?;
            }
        }
        if !self.connection.is_empty() {
            up(&self.connection)?;
        }
        Ok(())
    }
}

fn own_name(port: &str) -> String {
    format!("halos-{port}")
}

fn modify(connection: &str, s: &Settings) -> Result<()> {
    run(Command::new("nmcli")
        .args(["connection", "modify", connection])
        .args(s.0.iter().flat_map(|(k, v)| [*k, v.as_str()])))?;
    Ok(())
}

fn up(connection: &str) -> Result<()> {
    run(Command::new("nmcli").args(["--wait", "30", "connection", "up", connection]))?;
    Ok(())
}

pub fn apply(port: &str, settings: &Settings) -> Result<()> {
    let name = own_name(port);
    let known = run(Command::new("nmcli").args(["connection", "show", &name])).is_ok();
    if !known {
        run(Command::new("nmcli").args([
            "connection",
            "add",
            "type",
            "ethernet",
            "con-name",
            &name,
            "ifname",
            port,
            "connection.autoconnect-priority",
            "10",
        ]))?;
    }
    modify(&name, settings)?;
    up(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_on_the_network_is_read() {
        assert_eq!(
            local_name_in("s \"halos2\"\n").as_deref(),
            Some("halos2.local")
        );
        for bad in ["", "s \"\"", "s \"a b\"", "u 5"] {
            assert_eq!(local_name_in(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_fixed_address_is_checked() {
        let s = Settings::fixed("192.168.1.20/24", "192.168.1.1", "").unwrap();
        assert_eq!(s.0[1].1, "192.168.1.20/24");
        assert_eq!(s.0[3].1, "192.168.1.1");
        assert_eq!(
            Settings::fixed("10.0.0.2/8", "10.9.9.9", "1.1.1.1")
                .unwrap()
                .0[3]
                .1,
            "1.1.1.1"
        );
        for (a, g) in [
            ("192.168.1.20", "192.168.1.1"),
            ("192.168.1.20/24", "192.168.2.1"),
            ("192.168.1.20/24", "192.168.1.20"),
            ("192.168.1.20/0", "192.168.1.1"),
            ("192.168.1.300/24", "192.168.1.1"),
        ] {
            assert!(Settings::fixed(a, g, "").is_err(), "{a} {g}");
        }
    }

    #[test]
    fn only_wired_ports_are_offered() {
        let out = "enp1s0:ethernet\nwlp2s0:wifi\nlo:loopback\nenp3s0:ethernet\n";
        assert_eq!(wired_ports(out), ["enp1s0", "enp3s0"]);
    }

    #[test]
    fn a_port_is_read_as_nmcli_shows_it() {
        let out = "GENERAL.STATE:100 (connected)\nGENERAL.CONNECTION:Wired connection 1\nIP4.ADDRESS[1]:192.168.1.9/24\nIP4.GATEWAY:192.168.1.1\nIP4.DNS[1]:192.168.1.1\nIP4.DNS[2]:1.1.1.1\n";
        let p = read_port("enp1s0", out);
        assert!(p.connected);
        assert_eq!(p.address, "192.168.1.9/24");
        assert_eq!(p.dns, "192.168.1.1");
        assert_eq!(p.connection, "Wired connection 1");
        let p = read_port(
            "enp2s0",
            "GENERAL.STATE:20 (unavailable)\nGENERAL.CONNECTION:\n",
        );
        assert!(!p.connected && p.address.is_empty() && p.connection.is_empty());
    }
}
