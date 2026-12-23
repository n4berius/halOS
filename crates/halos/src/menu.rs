//! The small menu on the machine's own display: only what can't be done from a browser.

use std::io::{self, BufRead, Write};
use std::net::Ipv4Addr;
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

use crate::live;
use crate::system::{ADMIN, run, run_with_input};
use crate::vault::{self, State};

/// One line from the keyboard. None when the terminal went away.
fn ask(question: &str) -> Result<Option<String>> {
    print!("{question}");
    io::stdout().flush()?;
    let mut line = String::new();
    if io::stdin().lock().read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_owned()))
}

/// Turns off showing what is typed, and always turns it back on.
struct Hidden(libc::termios);

impl Hidden {
    fn new() -> Option<Hidden> {
        // SAFETY: plain calls on standard input with a termios the first call fills in.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut t) != 0 {
                return None;
            }
            let old = t;
            t.c_lflag &= !libc::ECHO;
            libc::tcsetattr(0, libc::TCSAFLUSH, &t);
            Some(Hidden(old))
        }
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        // SAFETY: restores the settings read in new().
        unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &self.0) };
        println!();
    }
}

fn ask_hidden(question: &str) -> Result<Option<String>> {
    let _hidden = Hidden::new();
    ask(question)
}

/// The addresses other machines can reach this one on.
pub fn addresses() -> Vec<String> {
    #[derive(serde::Deserialize)]
    struct Link {
        ifname: String,
        addr_info: Vec<Addr>,
    }
    #[derive(serde::Deserialize)]
    struct Addr {
        local: String,
    }
    let out = run(Command::new("ip").args(["-j", "-4", "addr", "show", "scope", "global"]));
    let links: Vec<Link> = out
        .ok()
        .and_then(|o| serde_json::from_str(&o).ok())
        .unwrap_or_default();
    links
        .into_iter()
        .filter(|l| !l.ifname.starts_with("podman") && !l.ifname.starts_with("veth"))
        .flat_map(|l| l.addr_info)
        .map(|a| a.local)
        .collect()
}

pub fn show() -> Result<()> {
    if live::wants_install() {
        print!("\x1b[2J\x1b[H");
        if let Err(e) = install() {
            println!("\n  {e:#}");
        }
        ask("  Press Enter to go to the menu. ")?;
    }
    loop {
        let net = live::is_live().then(live::status);
        let locked = matches!(vault::state(), State::Locked);
        print!("\x1b[2J\x1b[H");
        println!("\n  halOS\n");
        match addresses().as_slice() {
            [] => println!("  Not connected to a network. Plug in a cable, or choose 1."),
            a => println!("  Address: {}", a.join(", ")),
        }
        if let Some(s) = &net {
            println!("  halOS runs from the network. It isn't installed on this machine.");
            match &s.disk {
                None => println!("  Models and settings are in memory. A restart loses them."),
                Some(d) => println!("  Models and settings are on the disk {d}."),
            }
            if let Some(p) = live::first_password() {
                println!("  Sign in as {ADMIN} with the password {p}");
            }
        }
        if locked {
            println!("  The encrypted settings are locked. Choose 4 to unlock them.");
        }
        println!("\n  1  Network");
        println!("  2  Reset the {ADMIN} password");
        println!("  3  Restart or shut down");
        if locked {
            println!("  4  Unlock with the recovery key");
        }
        let in_memory = net.as_ref().is_some_and(|s| s.in_memory);
        if in_memory {
            println!("  5  Keep models and settings on a disk");
        }
        if net.is_some() {
            println!("  6  Install halOS on this machine");
        }
        let Some(choice) = ask("\n  Type a number and press Enter: ")? else {
            return Ok(());
        };
        let done = match choice.as_str() {
            "1" => network(),
            "2" => password(),
            "3" => power(),
            "4" if locked => unlock(),
            "5" if in_memory => live::keep(None).map(|()| "Done.".into()),
            "6" if net.is_some() => install(),
            _ => continue,
        };
        match done {
            Ok(message) => println!("\n  {message}"),
            Err(e) => println!("\n  That didn't work: {e:#}"),
        }
        if ask("  Press Enter to go back. ")?.is_none() {
            return Ok(());
        }
    }
}

const NOTHING: &str = "Nothing was changed.";

fn network() -> Result<String> {
    let out = run(Command::new("nmcli").args(["-t", "-f", "DEVICE,TYPE", "device"]))?;
    let ports = wired_ports(&out);
    ensure!(!ports.is_empty(), "no wired network port was found");
    println!();
    for (i, p) in ports.iter().enumerate() {
        println!("  {}  {p}", i + 1);
    }
    let Some(port) = ask("  Which port? ")?
        .and_then(|n| n.parse::<usize>().ok())
        .and_then(|n| ports.get(n.wrapping_sub(1)))
    else {
        return Ok(NOTHING.into());
    };
    println!("\n  1  Automatic, from your router");
    println!("  2  A fixed address");
    let settings = match ask("  Which one? ")?.as_deref() {
        Some("1") => automatic(),
        Some("2") => {
            let address = ask("  Address, such as 192.168.1.20/24: ")?.unwrap_or_default();
            let gateway = ask("  Router, such as 192.168.1.1: ")?.unwrap_or_default();
            let dns = ask("  DNS server (Enter: same as the router): ")?.unwrap_or_default();
            fixed(&address, &gateway, &dns)?
        }
        _ => return Ok(NOTHING.into()),
    };
    apply(port, &settings)?;
    Ok(format!("{port} is set up."))
}

fn wired_ports(nmcli: &str) -> Vec<String> {
    nmcli
        .lines()
        .filter_map(|l| l.strip_suffix(":ethernet"))
        .map(str::to_owned)
        .collect()
}

fn automatic() -> Vec<String> {
    [
        "ipv4.method",
        "auto",
        "ipv4.addresses",
        "",
        "ipv4.gateway",
        "",
        "ipv4.dns",
        "",
    ]
    .map(str::to_owned)
    .to_vec()
}

fn fixed(address: &str, gateway: &str, dns: &str) -> Result<Vec<String>> {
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
    Ok([
        "ipv4.method",
        "manual",
        "ipv4.addresses",
        &format!("{ip}/{bits}"),
        "ipv4.gateway",
        &router.to_string(),
        "ipv4.dns",
        &dns.to_string(),
    ]
    .map(str::to_owned)
    .to_vec())
}

fn apply(port: &str, settings: &[String]) -> Result<()> {
    let name = format!("halos-{port}");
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
    run(Command::new("nmcli")
        .args(["connection", "modify", &name])
        .args(settings))?;
    run(Command::new("nmcli").args(["--wait", "30", "connection", "up", &name]))?;
    Ok(())
}

fn password() -> Result<String> {
    let new = ask_hidden("\n  New password: ")?.unwrap_or_default();
    if new.is_empty() {
        return Ok(NOTHING.into());
    }
    ensure!(new.chars().count() >= 8, "use at least 8 characters");
    if ask_hidden("  Again: ")?.as_deref() != Some(new.as_str()) {
        bail!("the two didn't match");
    }
    run_with_input(
        &mut Command::new("chpasswd"),
        Some(format!("{ADMIN}:{new}\n").as_bytes()),
    )?;
    live::forget_first_password();
    Ok(format!("The {ADMIN} password is changed."))
}

fn install() -> Result<String> {
    live::install(None)?;
    if ask("  Restart now? Type yes: ")?.as_deref() == Some("yes") {
        run(Command::new("systemctl").arg("reboot"))?;
    }
    Ok("Restart when you are ready.".into())
}

fn power() -> Result<String> {
    let verb = match ask("\n  1  Restart\n  2  Shut down\n  Which one? ")?.as_deref() {
        Some("1") => "reboot",
        Some("2") => "poweroff",
        _ => return Ok(NOTHING.into()),
    };
    run(Command::new("systemctl").arg(verb))?;
    Ok("One moment.".into())
}

fn unlock() -> Result<String> {
    let key = ask("\n  Recovery key: ")?.unwrap_or_default();
    if key.is_empty() {
        return Ok(NOTHING.into());
    }
    vault::open_with_key(&key)?;
    let _ = run(Command::new("systemctl").args(["--no-block", "restart", "halos-engine.service"]));
    Ok("Unlocked.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixed_address_is_checked() {
        let s = fixed("192.168.1.20/24", "192.168.1.1", "").unwrap();
        assert_eq!(s[3], "192.168.1.20/24");
        assert_eq!(s[7], "192.168.1.1");
        assert_eq!(
            fixed("10.0.0.2/8", "10.9.9.9", "1.1.1.1").unwrap()[7],
            "1.1.1.1"
        );
        for (a, g) in [
            ("192.168.1.20", "192.168.1.1"),
            ("192.168.1.20/24", "192.168.2.1"),
            ("192.168.1.20/24", "192.168.1.20"),
            ("192.168.1.20/0", "192.168.1.1"),
            ("192.168.1.300/24", "192.168.1.1"),
        ] {
            assert!(fixed(a, g, "").is_err(), "{a} {g}");
        }
    }

    #[test]
    fn only_wired_ports_are_offered() {
        let out = "enp1s0:ethernet\nwlp2s0:wifi\nlo:loopback\nenp3s0:ethernet\n";
        assert_eq!(wired_ports(out), ["enp1s0", "enp3s0"]);
    }
}
