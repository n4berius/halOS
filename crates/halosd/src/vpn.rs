//! A VPN for downloads from Pirate Face and OpenFace, from the WireGuard file of a provider.
//!
//! The tunnel lives in a network namespace of its own that has nothing else in it. The downloader
//! runs there, so when the tunnel is down it has no way out at all. The rest of halOS, the web page
//! and the engines never see it.

use std::fs;
use std::io::Write;
use std::net::IpAddr;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use anyhow::{Context, Result, bail, ensure};

pub const NAMESPACE: &str = "halos-dl";
const LINK: &str = "halos-wg";

/// What halOS takes from a WireGuard file. Lines that run commands are never looked at.
#[derive(Debug, Default, PartialEq)]
pub struct Profile {
    private_key: String,
    public_key: String,
    preshared_key: String,
    pub endpoint: String,
    addresses: Vec<String>,
    dns: Vec<IpAddr>,
    mtu: Option<u16>,
}

fn is_key(k: &str) -> bool {
    k.len() == 44
        && k.ends_with('=')
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
}

fn is_address(a: &str) -> bool {
    let (ip, bits) = a.split_once('/').unwrap_or((a, "32"));
    ip.parse::<IpAddr>().is_ok() && bits.parse::<u8>().is_ok_and(|b| b <= 128)
}

pub fn read(text: &str) -> Result<Profile> {
    ensure!(
        text.len() < 16 << 10,
        "that file is too large for a WireGuard file"
    );
    let mut p = Profile::default();
    let (mut section, mut peers) = (String::new(), 0);
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            section = line.to_lowercase();
            peers += u8::from(section == "[peer]");
            ensure!(peers <= 1, "halOS takes a file with one server in it");
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let list = || value.split(',').map(str::trim).filter(|v| !v.is_empty());
        match (section.as_str(), key.trim().to_lowercase().as_str()) {
            ("[interface]", "privatekey") => p.private_key = value.into(),
            ("[interface]", "address") => p.addresses.extend(list().map(String::from)),
            // Names among them are places to search, not servers.
            ("[interface]", "dns") => p
                .dns
                .extend(list().filter_map(|d| d.parse::<IpAddr>().ok())),
            ("[interface]", "mtu") => {
                p.mtu = value.parse().ok().filter(|m| (576..=9000).contains(m))
            }
            ("[peer]", "publickey") => p.public_key = value.into(),
            ("[peer]", "presharedkey") => p.preshared_key = value.into(),
            ("[peer]", "endpoint") => p.endpoint = value.into(),
            _ => {}
        }
    }
    let what = "that doesn't look like a WireGuard file from a VPN provider";
    ensure!(
        is_key(&p.private_key) && is_key(&p.public_key),
        "{what}: a key is missing"
    );
    ensure!(
        p.preshared_key.is_empty() || is_key(&p.preshared_key),
        "{what}: a key is damaged"
    );
    let endpoint = p.endpoint.rsplit_once(':');
    ensure!(
        endpoint.is_some_and(|(host, port)| port.parse::<u16>().is_ok()
            && !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))),
        "{what}: it names no server"
    );
    ensure!(
        !p.addresses.is_empty() && p.addresses.iter().all(|a| is_address(a)),
        "{what}: it gives this machine no address"
    );
    ensure!(!p.dns.is_empty(), "{what}: it has no DNS line");
    Ok(p)
}

fn run(program: &str, args: &[&str], input: &str) -> Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("{program} didn't start"))?;
    child
        .stdin
        .take()
        .context("no input")?
        .write_all(input.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("{program}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

/// The profile the namespace was last made from.
static UP: Mutex<String> = Mutex::new(String::new());

/// Makes the namespace and its tunnel, unless they are there already.
pub fn up(text: &str) -> Result<()> {
    let p = read(text)?;
    let mut last = crate::app::lock(&UP);
    let there = std::path::Path::new("/run/netns").join(NAMESPACE).exists();
    if there && *last == text {
        return Ok(());
    }
    down_locked(&mut last);
    build(&p).context("the VPN couldn't be started")?;
    *last = text.to_owned();
    Ok(())
}

fn build(p: &Profile) -> Result<()> {
    let etc = format!("/etc/netns/{NAMESPACE}");
    fs::create_dir_all(&etc)?;
    let servers: String = p.dns.iter().map(|d| format!("nameserver {d}\n")).collect();
    fs::write(format!("{etc}/resolv.conf"), servers)?;
    // Names are asked through the tunnel, not from the machine's own resolver, which is outside it.
    fs::write(
        format!("{etc}/nsswitch.conf"),
        "passwd: files\ngroup: files\nhosts: files dns\n",
    )?;
    run("ip", &["netns", "add", NAMESPACE], "")?;
    // Made outside and moved in: its own connection to the server stays outside.
    run("ip", &["link", "add", LINK, "type", "wireguard"], "")?;
    let mut conf = format!(
        "[Interface]\nPrivateKey = {}\n[Peer]\nPublicKey = {}\nEndpoint = {}\n\
         AllowedIPs = 0.0.0.0/0, ::/0\nPersistentKeepalive = 25\n",
        p.private_key, p.public_key, p.endpoint
    );
    if !p.preshared_key.is_empty() {
        conf += &format!("PresharedKey = {}\n", p.preshared_key);
    }
    // The keys go in through a pipe, where no other program can read them.
    run("wg", &["setconf", LINK, "/dev/stdin"], &conf)?;
    run("ip", &["link", "set", LINK, "netns", NAMESPACE], "")?;
    let inside = |args: &[&str]| run("ip", &[&["-n", NAMESPACE], args].concat(), "");
    for a in &p.addresses {
        inside(&["address", "add", a, "dev", LINK])?;
    }
    let mtu = p.mtu.unwrap_or(1420).to_string();
    inside(&["link", "set", "lo", "up"])?;
    inside(&["link", "set", LINK, "mtu", &mtu, "up"])?;
    if p.addresses.iter().any(|a| !a.contains(':')) {
        inside(&["route", "add", "default", "dev", LINK])?;
    }
    if p.addresses.iter().any(|a| a.contains(':')) {
        inside(&["-6", "route", "add", "default", "dev", LINK])?;
    }
    Ok(())
}

fn down_locked(last: &mut String) {
    last.clear();
    let _ = run("ip", &["link", "delete", LINK], "");
    let _ = run("ip", &["netns", "delete", NAMESPACE], "");
}

pub fn down() {
    down_locked(&mut crate::app::lock(&UP));
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

    fn file(extra: &str) -> String {
        format!(
            "[Interface]\nPrivateKey = {KEY}\nAddress = 10.2.0.2/32, fd00::2/128\nDNS = 10.2.0.1\n\
             {extra}\n[Peer]\nPublicKey = {KEY}\nAllowedIPs = 0.0.0.0/0\nEndpoint = vpn.example:51820\n"
        )
    }

    #[test]
    fn a_provider_file_is_read_and_its_commands_are_not() {
        let p = read(&file("PostUp = rm -rf /")).unwrap();
        assert_eq!(p.endpoint, "vpn.example:51820");
        assert_eq!(p.addresses.len(), 2);
    }

    #[test]
    fn files_that_would_not_work_are_refused() {
        assert!(read("hello").is_err());
        assert!(read(&file("").replace("DNS = 10.2.0.1", "")).is_err());
        assert!(read(&file("").replace("vpn.example:51820", "x y:1")).is_err());
        assert!(read(&(file("") + "[Peer]\n")).is_err());
    }
}
