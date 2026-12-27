//! The small menu on the machine's own display: only what can't be done from a browser.

use std::io::{self, BufRead, Write};
use std::process::Command;

use anyhow::{Result, bail, ensure};

use crate::admin;
use crate::live::{self, JobState};
use crate::network::{self, Change, Settings};
use crate::system::random_hex;
use crate::system::{ADMIN, run};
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

/// Waits for a line. None: `changed` said that the screen is out of date.
fn ask_unless(question: &str, changed: impl Fn() -> bool) -> Result<Option<Option<String>>> {
    print!("{question}");
    io::stdout().flush()?;
    loop {
        let mut input = libc::pollfd {
            fd: 0,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd. The display hands over whole lines, so none waits in stdin's buffer.
        let ready = unsafe { libc::poll(&mut input, 1, 2000) };
        if ready > 0 {
            return ask("").map(Some);
        }
        if changed() {
            return Ok(None);
        }
    }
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
    if live::wants_install() && welcome()?.is_none() {
        return Ok(());
    }
    loop {
        let net = live::is_live().then(live::status);
        let locked = matches!(vault::state(), State::Locked);
        print!("\x1b[2J\x1b[H");
        println!("\n  halOS\n");
        let shown = addresses();
        match shown.as_slice() {
            [] => println!("  Not connected to a network. Plug in a cable, or choose 1."),
            a => {
                println!("  Address: {}", a.join(", "));
                if let Some(name) = network::local_name() {
                    println!("  Or open http://{name} in a browser on the same network.");
                }
            }
        }
        if let Some(s) = &net {
            println!("  halOS runs here without being installed on this machine.");
            match &s.disk {
                None => println!("  Models and settings are in memory. A restart loses them."),
                Some(d) => println!("  Models and settings are on the disk {d}."),
            }
            show_code();
        }
        if let Ok(code) = std::fs::read_to_string("/run/halos/join-code") {
            println!("  To make this machine a worker, type this code on the lead: {code}");
        }
        let new = admin::needs_setup().unwrap_or(false);
        if new && !shown.is_empty() {
            println!("  Open it in a browser on another computer or a phone to set up halOS.");
        }
        if locked {
            println!("  The encrypted settings are locked. Choose 4 to unlock them.");
        }
        println!("\n  1  Network");
        let verb = if new { "Choose" } else { "Reset" };
        println!("  2  {verb} the {ADMIN} password");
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
        let factors = admin::has_factors();
        if factors {
            println!("  7  Remove the passkeys and authenticator codes of {ADMIN}");
        }
        let changed = || addresses() != shown || admin::needs_setup().unwrap_or(false) != new;
        let Some(typed) = ask_unless("\n  Type a number and press Enter: ", changed)? else {
            continue;
        };
        let Some(choice) = typed else {
            return Ok(());
        };
        let done = match choice.as_str() {
            "1" => network(),
            "2" => password(),
            "3" => power(),
            "4" if locked => unlock(),
            "5" if in_memory => live::keep(None).map(|()| "Done.".into()),
            "6" if net.is_some() => install(),
            "7" if factors => drop_factors(),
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

/// The first screens after someone chose to install. None: the display is gone.
fn welcome() -> Result<Option<()>> {
    loop {
        print!("\x1b[2J\x1b[H");
        println!("\n  Install halOS\n\n  How do you want to set it up?\n");
        println!("  1  In a browser, on another computer or a phone");
        println!("  2  Here, with this keyboard");
        println!("  3  Don't install, only try halOS");
        let Some(choice) = ask("\n  Type a number and press Enter: ")? else {
            return Ok(None);
        };
        let done = match choice.as_str() {
            "1" => {
                if in_browser()?.is_none() {
                    return Ok(None);
                }
                continue;
            }
            "2" => {
                print!("\x1b[2J\x1b[H");
                install()
            }
            "3" => return Ok(Some(())),
            _ => continue,
        };
        match done {
            Ok(message) => println!("\n  {message}"),
            Err(e) => println!("\n  halOS was not installed: {e:#}"),
        }
        if ask("  Press Enter to go back. ")?.is_none() {
            return Ok(None);
        }
    }
}

fn show_code() {
    if let Some(c) = live::erase_code() {
        println!("  To install halOS or erase a drive from the browser, type this code there: {c}");
    }
}

/// Says how to reach the web UI, and follows an install that was started there.
fn in_browser() -> Result<Option<()>> {
    loop {
        let look = || (addresses(), live::job().state);
        let shown = look();
        let (at, state) = &shown;
        print!("\x1b[2J\x1b[H");
        println!("\n  Set up halOS in a browser\n");
        match (state, at.as_slice()) {
            (JobState::Running, _) => {
                println!("  Working. This takes a few minutes. Leave the machine on.");
            }
            (JobState::Done, _) => {
                println!("  Done. Restart the machine from the browser or from the menu here.");
            }
            (_, []) => println!("  Waiting for the network. Is a cable plugged in?"),
            (_, at) => {
                if matches!(state, JobState::Failed) {
                    println!("  The last try didn't work. The browser says why.\n");
                }
                println!("  On a computer or phone in the same network, open:\n");
                for a in at {
                    println!("      http://{a}");
                }
                println!("\n  Nothing is erased until you confirm it there.");
                show_code();
            }
        }
        match ask_unless("\n  Press Enter to go back. ", || look() != shown)? {
            None => continue,
            Some(None) => return Ok(None),
            Some(Some(_)) => return Ok(Some(())),
        }
    }
}

const NOTHING: &str = "Nothing was changed.";

fn network() -> Result<String> {
    if let Some(p) = network::pending() {
        println!("\n  Someone is trying new network settings from the web page.");
        println!("\n  1  Keep them");
        println!("  2  Go back to the old ones");
        return Ok(match ask("  Which one? ")?.as_deref() {
            Some("1") if network::keep(&p.code)? => "The new settings are kept.".into(),
            Some("2") if network::undo(&p.code)? => "The old settings are back.".into(),
            _ => NOTHING.into(),
        });
    }
    let all = network::overview()?;
    ensure!(!all.ports.is_empty(), "no wired network port was found");
    println!();
    // What can have an address: the bonds, and the ports that aren't part of one.
    let mut devices = Vec::new();
    for p in &all.ports {
        let link = match (p.cable, p.speed) {
            (false, _) => "no cable".to_owned(),
            (true, Some(s)) => speed(s),
            (true, None) => "connected".to_owned(),
        };
        match &p.bond {
            Some(b) => println!("     {}: {link}, part of {b}", p.name),
            None => {
                devices.push(&p.name);
                println!("  {}  {}: {link} {}", devices.len(), p.name, p.ip.address);
            }
        }
    }
    for b in &all.bonds {
        devices.push(&b.name);
        let ports = b.ports.join(" and ");
        println!("  {}  {} ({ports}) {}", devices.len(), b.name, b.ip.address);
    }
    println!(
        "  n  Change this machine's name, now {}",
        network::hostname()
    );
    println!("  r  Reset: no combined ports, and every address from your router");
    let typed = ask("  Which one? ")?.unwrap_or_default();
    if typed == "n" {
        let name = ask("  New name (Enter: leave it): ")?.unwrap_or_default();
        let name = name.trim().to_lowercase();
        if name.is_empty() {
            return Ok(NOTHING.into());
        }
        network::set_name(&name)?;
        return Ok(format!(
            "This machine is now {name}, or {name}.local on your network."
        ));
    }
    if typed == "r" {
        network::reset()?;
        return Ok("The network is reset.".into());
    }
    let Some(device) = typed
        .parse::<usize>()
        .ok()
        .and_then(|n| devices.get(n.wrapping_sub(1)))
    else {
        return Ok(NOTHING.into());
    };
    println!("\n  1  Automatic, from your router");
    println!("  2  A fixed address");
    let settings = match ask("  Which one? ")?.as_deref() {
        Some("1") => Settings::automatic(),
        Some("2") => {
            let address = ask("  Address, such as 192.168.1.20/24: ")?.unwrap_or_default();
            let gateway = ask("  Router, such as 192.168.1.1 (Enter: none): ")?.unwrap_or_default();
            let dns = ask("  DNS server (Enter: same as the router): ")?.unwrap_or_default();
            Settings::fixed(&address, &gateway, &dns)?
        }
        _ => return Ok(NOTHING.into()),
    };
    // At the machine there is nobody to lock out, so it is kept at once.
    let code = random_hex(16)?;
    let change = Change::Address {
        device: (*device).clone(),
        settings,
    };
    network::begin(&change, &code)?;
    network::keep(&code)?;
    Ok(format!("{device} is set up."))
}

/// 2500 Mbit/s is 2.5 Gbit/s.
fn speed(mbit: u32) -> String {
    if mbit < 1000 {
        format!("{mbit} Mbit/s")
    } else {
        format!("{} Gbit/s", f64::from(mbit) / 1000.0)
    }
}

fn password() -> Result<String> {
    let new = ask_hidden("\n  New password: ")?.unwrap_or_default();
    if new.is_empty() {
        return Ok(NOTHING.into());
    }
    if ask_hidden("  Again: ")?.as_deref() != Some(new.as_str()) {
        bail!("the two didn't match");
    }
    admin::set_password(&new)?;
    let done = format!("The {ADMIN} password is changed. Browsers have to sign in again.");
    if admin::has_factors() {
        println!("\n  {done}");
        return drop_factors();
    }
    Ok(done)
}

fn drop_factors() -> Result<String> {
    println!("\n  {ADMIN} has passkeys or an authenticator app for the web page.");
    println!("  Without them, the password alone opens it.");
    if ask("  Remove them? Type yes: ")?.as_deref() != Some("yes") {
        return Ok("They stay.".into());
    }
    admin::drop_factors()?;
    Ok("Removed. The password opens the web page now.".into())
}

fn install() -> Result<String> {
    // Until there is a password, anyone on the network may choose it, and the installed system
    // would take it over.
    if admin::has_password()? {
        println!("\n  A password for {ADMIN} is chosen already, and a new system takes it over.");
        println!("  If you didn't choose it, someone else on your network did.");
        let answer = ask("\n  Type keep to use it, or press Enter to choose a new one: ")?;
        if answer.as_deref() != Some("keep") {
            let said = password()?;
            if said == NOTHING {
                return Ok(said);
            }
        }
    }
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
