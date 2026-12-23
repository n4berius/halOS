//! The password of halos_admin: one for the web UI, SSH and sudo.
//!
//! A new system has none. SSH refuses the account then, and the first visit to the web UI sets it.
//! Its hash is also kept in the encrypted area, so a reinstall that keeps the data keeps it too.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};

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

fn hash() -> Result<Option<String>> {
    let shadow = fs::read_to_string(SHADOW).with_context(|| format!("couldn't read {SHADOW}"))?;
    Ok(hash_in(&shadow).map(str::to_owned))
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
    sync()
}

/// Brings the account and the encrypted area together. The account's own password wins.
pub fn sync() -> Result<()> {
    if !system::is_mounted(SECURE) {
        return Ok(());
    }
    let saved = fs::read_to_string(kept()).ok();
    match (hash()?, saved) {
        (Some(now), saved) if saved.as_ref() != Some(&now) => {
            system::write_file(&kept(), now.as_bytes(), 0o600)
        }
        (None, Some(saved)) => {
            run_with_input(
                Command::new("chpasswd").arg("--encrypted"),
                Some(format!("{ADMIN}:{saved}\n").as_bytes()),
            )?;
            Ok(())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
