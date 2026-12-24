//! The machine's wired network ports and the bonds that combine them, through NetworkManager.
//!
//! A change never edits what is there. It adds new connections that NetworkManager keeps in memory
//! only, and brings them up. Keeping the change saves them and deletes the old ones. Going back
//! deletes them and brings the old ones up. A restart of the machine forgets them by itself, so a
//! change that nobody kept can't outlast it.

use std::fs;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::system::{self, run};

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

/// The machine's name, such as halos.
pub fn hostname() -> String {
    let at = path("HALOS_HOSTNAME_FILE", "/proc/sys/kernel/hostname");
    fs::read_to_string(at).unwrap_or_default().trim().to_owned()
}

/// A name that can be asked for on a network: letters, digits and hyphens. Without a dot, so that
/// NAME.local works.
pub fn check_name(name: &str) -> Result<()> {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    ensure!(
        (1..=63).contains(&name.len())
            && name.chars().all(plain)
            && !name.starts_with('-')
            && !name.ends_with('-')
            && name != "localhost",
        "a name has up to 63 small letters, digits and hyphens, and doesn't start or end with a hyphen"
    );
    Ok(())
}

/// Renames the machine. Its name on the network, NAME.local, follows at once.
pub fn set_name(name: &str) -> Result<()> {
    check_name(name)?;
    run(Command::new("hostnamectl").args(["set-hostname", name]))?;
    Ok(())
}

/// What nmcli is told about an address: pairs of a property and its value.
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

    /// An address with its size, such as 192.168.1.20/24. Without a router, the port reaches only
    /// its own network, as with a cable straight to another machine. Without a DNS server the
    /// router is it.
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
        let mut router = String::new();
        if !gateway.is_empty() {
            let at: Ipv4Addr = gateway.parse().context("the router isn't an address")?;
            let mask = u32::MAX << (32 - bits);
            ensure!(
                u32::from(ip) & mask == u32::from(at) & mask && ip != at,
                "the address and the router must be different and in the same network"
            );
            router = at.to_string();
        }
        let dns = if dns.is_empty() {
            router.clone()
        } else {
            let dns: Ipv4Addr = dns.parse().context("the DNS server isn't an address")?;
            dns.to_string()
        };
        Ok(Settings::from([
            "manual",
            &format!("{ip}/{bits}"),
            &router,
            &dns,
        ]))
    }

    fn arguments(&self) -> impl Iterator<Item = &str> {
        // NetworkManager's defaults say the same as an empty value.
        self.0
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .flat_map(|(k, v)| [*k, v.as_str()])
    }
}

/// What a bond is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// One port works and the others wait. Any switch or router does.
    Failover,
    /// All ports work at once, which the switch must be set up for (LACP, 802.3ad).
    Speed,
}

impl Mode {
    fn options(self) -> &'static str {
        match self {
            Mode::Failover => "mode=active-backup,miimon=100",
            Mode::Speed => "mode=802.3ad,miimon=100,xmit_hash_policy=layer3+4",
        }
    }

    fn of(options: &str) -> Mode {
        if options.split(',').any(|o| o.trim() == "mode=802.3ad") {
            Mode::Speed
        } else {
            Mode::Failover
        }
    }
}

fn path(variable: &str, default: &str) -> PathBuf {
    std::env::var_os(variable).map_or_else(|| default.into(), Into::into)
}

/// What the kernel says about a network device.
fn sys(device: &str, file: &str) -> String {
    let at = path("HALOS_SYS_NET", "/sys/class/net")
        .join(device)
        .join(file);
    fs::read_to_string(at).unwrap_or_default().trim().to_owned()
}

/// The name of what a link in the kernel's folder of a device points at.
fn sys_link(device: &str, file: &str) -> Option<String> {
    let at = path("HALOS_SYS_NET", "/sys/class/net")
        .join(device)
        .join(file);
    let to = fs::read_link(at).ok()?;
    Some(to.file_name()?.to_string_lossy().into_owned())
}

/// In Mbit/s. None without a link.
fn speed(device: &str) -> Option<u32> {
    sys(device, "speed").parse().ok().filter(|s| *s > 0)
}

/// NetworkManager's devices of one kind.
fn devices(kind: &str) -> Result<Vec<String>> {
    let out = run(Command::new("nmcli").args(["-t", "-f", "DEVICE,TYPE", "device"]))?;
    Ok(of_kind(&out, kind))
}

fn of_kind(nmcli: &str, kind: &str) -> Vec<String> {
    nmcli
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(_, k)| *k == kind)
        .map(|(d, _)| d.to_owned())
        .collect()
}

/// The names of the wired ports.
pub fn ports() -> Result<Vec<String>> {
    let mut ports = devices("ethernet")?;
    ports.sort();
    Ok(ports)
}

/// A connection as NetworkManager lists it.
#[derive(Debug)]
struct Connection {
    uuid: String,
    bond: bool,
    /// Empty when it isn't in use.
    device: String,
    name: String,
}

fn connections() -> Result<Vec<Connection>> {
    let out = run(Command::new("nmcli").args([
        "-t",
        "-f",
        "UUID,TYPE,DEVICE,NAME",
        "connection",
        "show",
    ]))?;
    Ok(read_connections(&out))
}

fn read_connections(nmcli: &str) -> Vec<Connection> {
    nmcli
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, ':');
            Some(Connection {
                uuid: f.next()?.to_owned(),
                bond: f.next()? == "bond",
                device: f.next()?.to_owned(),
                name: f.next()?.replace("\\:", ":"),
            })
        })
        .collect()
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Address {
    pub connected: bool,
    /// The router gives the address.
    pub automatic: bool,
    pub address: String,
    pub gateway: String,
    pub dns: String,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Port {
    pub name: String,
    /// A cable leads to something that answers.
    pub cable: bool,
    /// In Mbit/s.
    pub speed: Option<u32>,
    /// Its own hardware address, also while a bond makes it use another.
    pub mac: String,
    pub driver: String,
    /// The bond it is part of. The address is then the bond's.
    pub bond: Option<String>,
    #[serde(flatten)]
    pub ip: Address,
}

#[derive(Debug, Clone, Serialize)]
pub struct Bond {
    pub name: String,
    pub mode: Mode,
    pub ports: Vec<String>,
    pub speed: Option<u32>,
    /// The hardware address the router sees, taken from one of the ports.
    pub mac: String,
    /// The switch doesn't take part, so only one port carries traffic.
    pub no_lacp: bool,
    #[serde(flatten)]
    pub ip: Address,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct Overview {
    pub ports: Vec<Port>,
    pub bonds: Vec<Bond>,
}

/// What a device uses now.
fn address_of(device: &str, all: &[Connection]) -> Result<Address> {
    let fields = "GENERAL.STATE,IP4.ADDRESS,IP4.GATEWAY,IP4.DNS";
    let out = run(Command::new("nmcli").args(["-t", "-f", fields, "device", "show", device]))?;
    let mut a = read_address(&out);
    if let Some(c) = all.iter().find(|c| c.device == device) {
        let method =
            run(Command::new("nmcli").args(["-g", METHOD, "connection", "show", &c.uuid]))?;
        a.automatic = method.trim() == "auto";
    }
    Ok(a)
}

fn read_address(nmcli: &str) -> Address {
    let get = |key: &str| {
        nmcli
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.split('[').next() == Some(key))
            .map_or(String::new(), |(_, v)| v.trim().replace("\\:", ":"))
    };
    let gateway = get("IP4.GATEWAY");
    Address {
        connected: get("GENERAL.STATE").starts_with("100"),
        automatic: true,
        address: get("IP4.ADDRESS"),
        gateway: if gateway == "--" {
            String::new()
        } else {
            gateway
        },
        dns: get("IP4.DNS"),
    }
}

/// The ports of a bond: those the kernel has in it, and those halOS set up for it that wait for a
/// cable.
fn members(bond: &str, ports: &[String], all: &[Connection]) -> Vec<String> {
    ports
        .iter()
        .filter(|p| {
            sys_link(p, "master").as_deref() == Some(bond)
                || (all.iter().any(|c| c.name == format!("halos-{bond}-{p}"))
                    && !all.iter().any(|c| c.device == **p))
        })
        .cloned()
        .collect()
}

fn mode_of(bond: &str, all: &[Connection]) -> Result<Mode> {
    let c = all
        .iter()
        .find(|c| c.bond && c.device == bond)
        .with_context(|| format!("{bond} isn't set up"))?;
    let options =
        run(Command::new("nmcli").args(["-g", "bond.options", "connection", "show", &c.uuid]))?;
    Ok(Mode::of(options.trim()))
}

/// Whether the switch didn't answer to LACP, from the kernel's words about a bond. Without an
/// answer it names a partner of zeros, or no partner at all.
fn no_partner(kernel: &str) -> bool {
    !kernel
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Partner Mac Address:"))
        .any(|mac| mac.trim() != "00:00:00:00:00:00")
}

/// The ports' own hardware addresses, from the kernel's words about a bond: (port, address).
fn own_macs(kernel: &str) -> Vec<(String, String)> {
    let mut all = Vec::new();
    let mut port = "";
    for line in kernel.lines() {
        if let Some(p) = line.strip_prefix("Slave Interface:") {
            port = p.trim();
        } else if let Some(mac) = line.strip_prefix("Permanent HW addr:") {
            all.push((port.to_owned(), mac.trim().to_owned()));
        }
    }
    all
}

pub fn overview() -> Result<Overview> {
    let names = ports()?;
    let all = connections()?;
    let mut bonds = Vec::new();
    let mut macs = Vec::new();
    for name in devices("bond")? {
        // A bond that someone else made has no profile to read, and is left alone.
        let Ok(mode) = mode_of(&name, &all) else {
            continue;
        };
        let kernel =
            fs::read_to_string(path("HALOS_PROC_BONDING", "/proc/net/bonding").join(&name));
        if let Ok(k) = &kernel {
            macs.extend(own_macs(k));
        }
        bonds.push(Bond {
            mac: sys(&name, "address"),
            mode,
            ports: members(&name, &names, &all),
            speed: speed(&name),
            no_lacp: mode == Mode::Speed && kernel.is_ok_and(|k| no_partner(&k)),
            ip: address_of(&name, &all)?,
            name,
        });
    }
    let mut ports = Vec::new();
    for name in names {
        let bond = bonds
            .iter()
            .find(|b| b.ports.contains(&name))
            .map(|b| b.name.clone());
        ports.push(Port {
            cable: sys(&name, "carrier") == "1",
            speed: speed(&name),
            mac: macs
                .iter()
                .find(|(p, _)| *p == name)
                .map_or_else(|| sys(&name, "address"), |(_, m)| m.clone()),
            driver: sys_link(&name, "device/driver").unwrap_or_default(),
            ip: match bond {
                Some(_) => Address::default(),
                None => address_of(&name, &all)?,
            },
            bond,
            name,
        });
    }
    Ok(Overview { ports, bonds })
}

#[derive(Debug, Clone)]
pub enum Change {
    /// The address of a port or of a bond.
    Address { device: String, settings: Settings },
    Combine {
        ports: Vec<String>,
        mode: Mode,
        settings: Settings,
        /// The port whose hardware address the bond takes, so that the router knows it again.
        like: Option<String>,
    },
    /// Every port of the bond gets its address from the router again.
    Split { bond: String },
}

/// A change that nobody kept yet. It is in a file, so that the display's menu sees it, and the web
/// service too after it was restarted. The file is gone after a restart of the machine, as the
/// change is.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Pending {
    pub code: String,
    /// It is in use, so it can be kept.
    pub ready: bool,
    /// Connections this change made, in memory only.
    new: Vec<String>,
    /// Connections that keeping it deletes.
    replaced: Vec<String>,
    /// Connections that going back brings up again: ports first, then bonds.
    restore: Vec<String>,
}

fn run_dir() -> PathBuf {
    path("HALOS_NET_DIR", system::RUN)
}

fn pending_file() -> PathBuf {
    run_dir().join("network-change.json")
}

pub fn pending() -> Option<Pending> {
    serde_json::from_slice(&fs::read(pending_file()).ok()?).ok()
}

fn note(p: &Pending) -> Result<()> {
    system::write_file(&pending_file(), &serde_json::to_vec(p)?, 0o600)
}

/// One change at a time, between the web service and the display's menu. Held until dropped.
fn lock() -> Result<fs::File> {
    fs::create_dir_all(run_dir())?;
    let f = fs::File::create(run_dir().join("network.lock"))?;
    f.lock()?;
    Ok(f)
}

/// Is `name` one of halOS's connections for this port or bond?
fn is_for(name: &str, device: &str) -> bool {
    let Some(rest) = name.strip_prefix("halos-") else {
        return false;
    };
    rest == device
        // A member of the bond, or the port as a member of some bond.
        || rest.strip_prefix(device).is_some_and(|r| r.starts_with('-'))
        || rest
            .strip_suffix(device)
            .and_then(|r| r.strip_suffix('-'))
            .is_some_and(|r| r.starts_with("bond"))
}

/// The first bond name that nothing uses.
fn free_bond(bonds: &[String], all: &[Connection]) -> String {
    (0..)
        .map(|n| format!("bond{n}"))
        .find(|b| !bonds.contains(b) && !all.iter().any(|c| is_for(&c.name, b)))
        .unwrap_or_default()
}

/// Adds a connection in memory and writes it down. Returns its UUID.
fn add(p: &mut Pending, name: &str, rest: &[&str]) -> Result<String> {
    let out = run(Command::new("nmcli")
        .args(["connection", "add", "save", "no", "con-name", name])
        .args(rest)
        .args(["connection.autoconnect-priority", "10"]))?;
    let uuid = out
        .split_once('(')
        .and_then(|(_, r)| r.split_once(')'))
        .map(|(u, _)| u.to_owned())
        .context("NetworkManager didn't say what it added")?;
    p.new.push(uuid.clone());
    note(p)?;
    Ok(uuid)
}

fn add_port(p: &mut Pending, port: &str, s: &Settings) -> Result<String> {
    let mut rest = vec!["type", "ethernet", "ifname", port];
    rest.extend(s.arguments());
    add(p, &format!("halos-{port}"), &rest)
}

fn up(connection: &str) -> Result<()> {
    run(Command::new("nmcli").args(["--wait", "45", "connection", "up", connection]))?;
    Ok(())
}

/// Makes the new connections and brings them up.
fn make(p: &mut Pending, change: &Change) -> Result<()> {
    let names = ports()?;
    let bonds = devices("bond")?;
    let all = connections()?;
    let known = |d: &str| names.iter().chain(&bonds).any(|n| n == d);
    let in_bond = |port: &str| {
        bonds
            .iter()
            .find(|b| members(b, &names, &all).iter().any(|m| m == port))
    };
    // The devices whose connections this replaces.
    let (touched, bond): (Vec<String>, _) = match change {
        Change::Address { device, settings } => {
            ensure!(known(device), "this machine has no {device}");
            if bonds.contains(device) {
                let ports = members(device, &names, &all);
                let mac = sys(device, "address");
                let mode = mode_of(device, &all)?;
                let mut touched = ports.clone();
                touched.push(device.clone());
                (touched, Some((device.clone(), ports, mode, settings, mac)))
            } else {
                if let Some(b) = in_bond(device) {
                    bail!("{device} is part of {b}, which has the address");
                }
                (vec![device.clone()], None)
            }
        }
        Change::Combine {
            ports,
            mode,
            settings,
            like,
        } => {
            let mut ports = ports.clone();
            ports.sort();
            ports.dedup();
            ensure!(ports.len() >= 2, "choose two ports or more");
            for port in &ports {
                ensure!(names.contains(port), "this machine has no port {port}");
                if let Some(b) = in_bond(port) {
                    bail!("{port} is already part of {b}");
                }
            }
            ensure!(
                ports.iter().any(|p| sys(p, "carrier") == "1"),
                "plug a cable into at least one of these ports first"
            );
            let like = like
                .iter()
                .find(|l| ports.contains(l))
                .or_else(|| ports.iter().find(|p| sys(p, "carrier") == "1"))
                .unwrap_or(&ports[0]);
            let name = free_bond(&bonds, &all);
            let mac = sys(like, "address");
            (ports.clone(), Some((name, ports, *mode, settings, mac)))
        }
        Change::Split { bond } => {
            ensure!(bonds.contains(bond), "this machine has no {bond}");
            let mut touched = members(bond, &names, &all);
            touched.push(bond.clone());
            (touched, None)
        }
    };
    let used = |c: &&Connection| touched.contains(&c.device);
    p.replaced = all
        .iter()
        .filter(|c| touched.iter().any(|d| is_for(&c.name, d)))
        .map(|c| c.uuid.clone())
        .collect();
    p.restore = all
        .iter()
        .filter(used)
        .filter(|c| !c.bond)
        .chain(all.iter().filter(used).filter(|c| c.bond))
        .map(|c| c.uuid.clone())
        .collect();
    note(p)?;

    if let Some((name, ports, mode, settings, mac)) = bond {
        let mut rest = vec![
            "type",
            "bond",
            "ifname",
            &name,
            "bond.options",
            mode.options(),
            "connection.autoconnect-slaves",
            "1",
        ];
        if !mac.is_empty() {
            rest.extend(["ethernet.cloned-mac-address", &mac]);
        }
        rest.extend(settings.arguments());
        let master = add(p, &format!("halos-{name}"), &rest)?;
        let mut added = Vec::new();
        for port in &ports {
            let rest = [
                "type",
                "ethernet",
                "ifname",
                port,
                "master",
                &master,
                "slave-type",
                "bond",
            ];
            added.push((port, add(p, &format!("halos-{name}-{port}"), &rest)?));
        }
        for (port, uuid) in added {
            // Without a cable it joins once one is plugged in.
            if let Err(e) = up(&uuid)
                && sys(port, "carrier") == "1"
            {
                return Err(e);
            }
        }
        up(&master)
    } else {
        match change {
            Change::Address { device, settings } => {
                let uuid = add_port(p, device, settings)?;
                up(&uuid)
            }
            Change::Split { bond } => {
                if let Some(c) = all.iter().find(|c| c.bond && &c.device == bond) {
                    run(Command::new("nmcli").args(["connection", "down", &c.uuid]))?;
                }
                let mut first = Ok(());
                let mut any = false;
                for port in touched.iter().filter(|d| *d != bond) {
                    let uuid = add_port(p, port, &Settings::automatic())?;
                    match up(&uuid) {
                        Ok(()) => any = true,
                        Err(e) if sys(port, "carrier") == "1" => first = first.and(Err(e)),
                        Err(_) => {}
                    }
                }
                // One port with an address is enough to reach halOS.
                if any { Ok(()) } else { first }
            }
            Change::Combine { .. } => bail!("no bond was planned"),
        }
    }
}

/// Puts a change in use. It goes back with `undo` unless `keep` is called, and it goes back by
/// itself if it can't be put in use.
pub fn begin(change: &Change, code: &str) -> Result<()> {
    let _lock = lock()?;
    ensure!(
        pending().is_none(),
        "another change of the network is waiting"
    );
    let mut p = Pending {
        code: code.to_owned(),
        ..Pending::default()
    };
    note(&p)?;
    let made = make(&mut p, change).and_then(|()| {
        p.ready = true;
        note(&p)
    });
    if let Err(e) = made {
        if let Err(also) = back(&p) {
            bail!("{e:#}. The old settings didn't come back either: {also:#}");
        }
        return Err(e);
    }
    Ok(())
}

/// Saves the change that waits under this code. False: there is none.
pub fn keep(code: &str) -> Result<bool> {
    let _lock = lock()?;
    let Some(p) = pending().filter(|p| p.code == code && p.ready) else {
        return Ok(false);
    };
    // The bond is first, so that its ports never point at nothing.
    for uuid in &p.new {
        // Any change that isn't marked temporary saves the connection.
        run(Command::new("nmcli").args([
            "connection",
            "modify",
            uuid,
            "connection.autoconnect-priority",
            "10",
        ]))?;
    }
    for uuid in &p.replaced {
        // One that was only in memory can be gone already.
        let _ = run(Command::new("nmcli").args(["connection", "delete", uuid]));
    }
    fs::remove_file(pending_file())?;
    Ok(true)
}

fn back(p: &Pending) -> Result<()> {
    for uuid in &p.new {
        let _ = run(Command::new("nmcli").args(["connection", "delete", uuid]));
    }
    let mut first = Ok(());
    for uuid in &p.restore {
        // A port without a cable can't come up, and needs none to be as before.
        if let Err(e) = up(uuid) {
            first = first.and(Err(e));
        }
    }
    fs::remove_file(pending_file())?;
    first
}

/// Goes back from the change that waits under this code. False: there is none.
pub fn undo(code: &str) -> Result<bool> {
    let _lock = lock()?;
    let Some(p) = pending().filter(|p| p.code == code) else {
        return Ok(false);
    };
    back(&p)?;
    Ok(true)
}

/// Takes every bond apart and lets the router give every port its address: the way back for someone
/// at the machine who doesn't know what is wrong.
pub fn reset() -> Result<()> {
    if let Some(p) = pending() {
        let _ = undo(&p.code);
    }
    let _lock = lock()?;
    let ours: Vec<_> = connections()?
        .into_iter()
        .filter(|c| c.name.starts_with("halos-"))
        .collect();
    for c in ours {
        run(Command::new("nmcli").args(["connection", "delete", &c.uuid]))?;
    }
    for port in ports()? {
        let uuid = add_port(&mut Pending::default(), &port, &Settings::automatic())?;
        run(Command::new("nmcli").args([
            "connection",
            "modify",
            &uuid,
            "connection.autoconnect-priority",
            "10",
        ]))?;
        // Without a cable it waits for one.
        let _ = up(&uuid);
    }
    // `add` wrote a note, and nothing here is waiting.
    let _ = fs::remove_file(pending_file());
    Ok(())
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
    fn a_name_is_checked() {
        for good in ["halos", "halos-2", "a", "9"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
        let long = "a".repeat(64);
        for bad in [
            "",
            "Halos",
            "my box",
            "a.local",
            "-a",
            "a-",
            "localhost",
            "a_b",
            &long,
        ] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_port_in_a_bond_keeps_its_own_address() {
        let kernel = "Slave Interface: enp1s0\nMII Status: up\nPermanent HW addr: 02:00:00:00:00:01\n\nSlave Interface: enp3s0\nPermanent HW addr: 02:00:00:00:00:03\n";
        assert_eq!(
            own_macs(kernel)[1],
            ("enp3s0".to_owned(), "02:00:00:00:00:03".to_owned())
        );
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
        // Without a router, as for a cable to another machine.
        let alone = Settings::fixed("10.9.0.1/24", "", "").unwrap();
        assert_eq!(
            alone.arguments().collect::<Vec<_>>(),
            ["ipv4.method", "manual", "ipv4.addresses", "10.9.0.1/24"]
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
    fn devices_and_connections_are_read_as_nmcli_shows_them() {
        let out = "enp1s0:ethernet\nwlp2s0:wifi\nlo:loopback\nbond0:bond\nenp3s0:ethernet\n";
        assert_eq!(of_kind(out, "ethernet"), ["enp1s0", "enp3s0"]);
        assert_eq!(of_kind(out, "bond"), ["bond0"]);
        let c = read_connections(
            "u-1:802-3-ethernet:enp1s0:Wired connection 1\nu-2:bond::halos-bond0\n",
        );
        assert_eq!(c[0].name, "Wired connection 1");
        assert_eq!(c[0].device, "enp1s0");
        assert!(!c[0].bond && c[1].bond && c[1].device.is_empty());
    }

    #[test]
    fn halos_connections_are_told_apart() {
        for (name, device) in [
            ("halos-enp1s0", "enp1s0"),
            ("halos-bond0-enp1s0", "enp1s0"),
            ("halos-bond0", "bond0"),
            ("halos-bond0-enp1s0", "bond0"),
        ] {
            assert!(is_for(name, device), "{name} {device}");
        }
        for (name, device) in [
            ("halos-enp1s0", "enp1s"),
            ("halos-enp1s0d1", "enp1s0"),
            ("halos-x-enp1s0", "enp1s0"),
            ("halos-bond10", "bond1"),
            ("Wired connection 1", "enp1s0"),
        ] {
            assert!(!is_for(name, device), "{name} {device}");
        }
    }

    #[test]
    fn an_address_is_read_as_nmcli_shows_it() {
        let a = read_address(
            "GENERAL.STATE:100 (connected)\nIP4.ADDRESS[1]:192.168.1.9/24\nIP4.GATEWAY:192.168.1.1\nIP4.DNS[1]:192.168.1.1\nIP4.DNS[2]:1.1.1.1\n",
        );
        assert!(a.connected);
        assert_eq!(a.address, "192.168.1.9/24");
        assert_eq!(a.dns, "192.168.1.1");
        let a = read_address("GENERAL.STATE:20 (unavailable)\nIP4.GATEWAY:--\n");
        assert!(!a.connected && a.address.is_empty() && a.gateway.is_empty());
    }

    #[test]
    fn a_switch_without_lacp_is_noticed() {
        assert!(no_partner("\tPartner Mac Address: 00:00:00:00:00:00\n"));
        assert!(!no_partner("\tPartner Mac Address: aa:bb:cc:00:11:22\n"));
        assert!(no_partner("bond bond0 has no active aggregator\n"));
        assert_eq!(Mode::of(Mode::Speed.options()), Mode::Speed);
        assert_eq!(Mode::of(Mode::Failover.options()), Mode::Failover);
    }
}
