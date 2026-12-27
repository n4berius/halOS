//! The password of halos_admin: one for the web UI, SSH and sudo.
//!
//! A new system has none. SSH refuses the account then, and the first visit to the web UI sets it.
//! Its hash is also kept in the encrypted area, so a reinstall that keeps the data keeps it too.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};

use crate::live;
use crate::system::{self, ADMIN, SECURE, run_with_input};
use crate::vault::{self, State};

const SHADOW: &str = "/etc/shadow";

/// The account's hash, unless it has no password or is locked.
fn hash_in(shadow: &str) -> Option<&str> {
    shadow
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(name, _)| *name == ADMIN)
        .and_then(|(_, rest)| rest.split(':').next())
        .filter(|hash| hash.starts_with('$'))
}

/// The password as it is kept, if that is one hash and nothing else: what follows it would set
/// other accounts' passwords.
fn one_hash(kept: &str) -> Option<&str> {
    let hash = kept.strip_suffix('\n').unwrap_or(kept);
    let plain = !hash.contains(|c: char| c == ':' || c.is_control());
    (hash.starts_with('$') && plain).then_some(hash)
}

fn hash() -> Result<Option<String>> {
    let shadow = fs::read_to_string(SHADOW).with_context(|| format!("couldn't read {SHADOW}"))?;
    Ok(hash_in(&shadow).map(str::to_owned))
}

pub fn has_password() -> Result<bool> {
    Ok(hash()?.is_some())
}

/// Tells one password from the next without giving its hash away. It also changes when the password is
/// set outside the web UI. None: there is no password.
pub fn fingerprint() -> Result<Option<String>> {
    Ok(hash()?.map(|h| system::hex(&Sha256::digest(h.as_bytes()))))
}

fn kept() -> PathBuf {
    Path::new(SECURE).join("admin-hash")
}

/// Whoever opens the web UI now may choose the password. Never while the encrypted area is locked:
/// it may hold the password already. Nor when it does and only bringing it back failed: that would
/// open the settings of one person to the first visitor.
pub fn needs_setup() -> Result<bool> {
    Ok(!matches!(vault::state(), State::Locked) && hash()?.is_none() && !kept().exists())
}

pub fn set_password(new: &str) -> Result<()> {
    ensure!(new.chars().count() >= 8, "use at least 8 characters");
    ensure!(
        !new.chars().any(char::is_control),
        "the password can't have control characters"
    );
    run_with_input(
        &mut Command::new("chpasswd"),
        Some(format!("{ADMIN}:{new}\n").as_bytes()),
    )
    .context("the password couldn't be changed")?;
    match hash()? {
        Some(now) if system::is_mounted(SECURE) => keep(&now),
        _ => Ok(()),
    }
}

fn keep(hash: &str) -> Result<()> {
    system::write_file(&kept(), hash.as_bytes(), 0o600)
}

/// The passkeys and the authenticator app of halos_admin. Those of everybody else are with their
/// account in the web service's own file, which nothing else may change while that runs.
pub fn factors_file(secure: &Path) -> PathBuf {
    secure.join("admin-factors.json")
}

pub fn has_factors() -> bool {
    system::is_mounted(SECURE) && factors_file(Path::new(SECURE)).exists()
}

/// The way back in at the display. The password alone opens the web UI again, and sign-ins that were
/// made with a passkey end.
pub fn drop_factors() -> Result<()> {
    fs::remove_file(factors_file(Path::new(SECURE))).context("they couldn't be removed")
}

/// Brings the account and the encrypted area together once that is open. On an installed system the
/// account's own password wins. A live start has one that any visitor may have chosen, so there the
/// kept one does: it belongs to the owner of the settings.
pub fn sync() -> Result<()> {
    if !system::is_mounted(SECURE) {
        return Ok(());
    }
    let saved = fs::read_to_string(kept()).ok();
    let saved = saved.as_deref().and_then(one_hash).map(str::to_owned);
    match (hash()?, saved) {
        (now, Some(saved)) if now.is_none() || live::is_live() => {
            run_with_input(
                Command::new("chpasswd").arg("--encrypted"),
                Some(format!("{ADMIN}:{saved}\n").as_bytes()),
            )?;
            Ok(())
        }
        (Some(now), saved) if saved.as_ref() != Some(&now) => keep(&now),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_password_is_brought_back() {
        assert_eq!(one_hash("$y$j9T$abc"), Some("$y$j9T$abc"));
        assert_eq!(one_hash("$y$j9T$abc\n"), Some("$y$j9T$abc"));
        assert_eq!(one_hash("$y$j9T$abc\nroot:$y$j9T$def"), None);
        assert_eq!(one_hash("secret"), None);
    }

    #[test]
    fn only_a_real_password_counts() {
        let shadow =
            |field: &str| format!("root:!*::0:::::\nhalos_admin:{field}:20000:0:99999:7:::\n");
        assert_eq!(hash_in(&shadow("$y$j9T$a$b")), Some("$y$j9T$a$b"));
        for none in ["", "!", "!!", "*", "!$y$j9T$a$b"] {
            assert_eq!(hash_in(&shadow(none)), None);
        }
        assert_eq!(hash_in("halos_admin2:$6$x:1:\n"), None);
    }
}
