//! The encrypted area. It holds what must stay private: settings, keys, later the users.
//!
//! The machine's TPM chip opens it at every start, so nobody types anything. A recovery key opens
//! it when the TPM can't, for example after the disk moved to another machine.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};

use crate::parts;
use crate::system::{self, RUN, SECURE, run, run_with_input};

/// The partition's name, and the one it has once opened.
const MAPPED: &str = "halos-secure";
/// There when any drive has a part of that name.
const BY_NAME: &str = "/dev/disk/by-partlabel/halos-secure";

pub enum State {
    Open,
    Locked,
    Missing,
}

pub fn state() -> State {
    if system::is_mounted(SECURE) {
        State::Open
    } else {
        match parts::find(MAPPED) {
            Ok(Some(_)) => State::Locked,
            Ok(None) => State::Missing,
            // There is such a part, or halOS can't even look: nobody is asked for a first
            // password then.
            Err(_) if Path::new(BY_NAME).exists() => State::Locked,
            Err(_) => State::Missing,
        }
    }
}

fn device() -> Result<PathBuf> {
    parts::find(MAPPED)?.context("this disk has no encrypted area. Was it installed by halOS?")
}

fn mapped() -> String {
    format!("/dev/mapper/{MAPPED}")
}

fn mount() -> Result<()> {
    std::fs::create_dir_all(SECURE)?;
    run(Command::new("mount").args(["-o", "nodev,nosuid,noexec", &mapped(), SECURE]))?;
    run(Command::new("chmod").args(["0700", SECURE]))?;
    // A new disk has no SELinux labels yet.
    let _ = run(Command::new("restorecon").args(["-R", SECURE]));
    // After a reinstall that kept this area, the password comes from here.
    if let Err(e) = crate::admin::sync() {
        eprintln!("the password of halos_admin couldn't be brought back: {e:#}");
    }
    Ok(())
}

/// Opens it with the TPM. Used at every start.
pub fn open_with_tpm() -> Result<()> {
    match state() {
        State::Open => return Ok(()),
        State::Missing => bail!("this disk has no encrypted area. Was it installed by halOS?"),
        State::Locked => {}
    }
    if !Path::new(&mapped()).exists() {
        run(Command::new("cryptsetup")
            .args(["open", "--token-only", "--token-type", "systemd-tpm2"])
            .arg(device()?)
            .arg(MAPPED))
        .context("this machine's TPM can't open the encrypted settings. Use the recovery key")?;
    }
    mount()
}

/// Opens it with the recovery key, then lets this machine's TPM open it from now on.
pub fn open_with_key(typed: &str) -> Result<()> {
    ensure!(
        !matches!(state(), State::Missing),
        "this disk has no encrypted area"
    );
    let key = tidy_key(typed)?;
    if matches!(state(), State::Locked) {
        if !Path::new(&mapped()).exists() {
            run_with_input(
                Command::new("cryptsetup")
                    .args(["open", "--key-file=-"])
                    .arg(device()?)
                    .arg(MAPPED),
                Some(key.as_bytes()),
            )
            .context("that recovery key doesn't open the encrypted settings")?;
        }
        mount()?;
        crate::live::unlocked()?;
    }
    if !has_tpm() {
        println!("This machine has no TPM, so the recovery key is needed after every restart.");
        return Ok(());
    }
    let device = device()?;
    let file = Path::new(RUN).join("recovery-key");
    system::write_file(&file, key.as_bytes(), 0o600)?;
    let enrolled = run(Command::new("systemd-cryptenroll")
        .arg(format!("--unlock-key-file={}", file.display()))
        .args(["--tpm2-device=auto", "--tpm2-pcrs=", "--wipe-slot=tpm2"])
        .arg(device));
    std::fs::remove_file(&file)?;
    enrolled.context("it's open now, but the TPM couldn't be set up to open it by itself")?;
    Ok(())
}

/// A new recovery key. The old one stops working. halOS never stores it.
pub fn new_recovery_key() -> Result<String> {
    ensure!(
        Path::new(&mapped()).exists(),
        "the settings are in memory now, so there is nothing to recover. Keep them on a disk first"
    );
    let out = run(Command::new("systemd-cryptenroll")
        .args([
            "--unlock-tpm2-device=auto",
            "--recovery-key",
            "--wipe-slot=recovery",
        ])
        .arg(device()?))?;
    tidy_key(&out)
}

pub fn has_recovery_key() -> Result<bool> {
    let slots = run(Command::new("systemd-cryptenroll").arg(device()?))?;
    Ok(slots
        .lines()
        .any(|l| l.split_whitespace().nth(1) == Some("recovery")))
}

pub fn has_tpm() -> bool {
    Path::new("/dev/tpmrm0").exists()
}

/// Recovery keys are 64 letters in 8 groups. People type them with spaces, capitals or no dashes.
/// Whether what was typed can be a recovery key at all.
pub fn check_key(typed: &str) -> Result<()> {
    tidy_key(typed).map(drop)
}

fn tidy_key(typed: &str) -> Result<String> {
    let letters: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_lowercase())
        .collect();
    ensure!(
        letters.len() == 64 && letters.chars().all(|c| "cbdefghijklnrtuv".contains(c)),
        "that isn't a recovery key. It has 8 groups of 8 letters"
    );
    Ok((0..8)
        .map(|i| &letters[i * 8..i * 8 + 8])
        .collect::<Vec<_>>()
        .join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_keys_are_read_however_they_are_typed() {
        let key = ["cbdefghi"; 8].join("-");
        assert_eq!(tidy_key(&key).unwrap(), key);
        assert_eq!(
            tidy_key(&key.to_uppercase().replace('-', " ")).unwrap(),
            key
        );
        assert_eq!(tidy_key(&(key.replace('-', "") + "\n")).unwrap(), key);
        assert!(tidy_key("cbdefghi").is_err());
        assert!(tidy_key(&["abcdefgh"; 8].join("-")).is_err());
        assert!(tidy_key(&"é".repeat(32)).is_err());
    }
}
