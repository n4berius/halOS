//! Whether SSH answers. New systems start with it off. Those from before 0.0.5 have no such file, and
//! keep it on.

use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::Result;

use crate::system::{run, write_file};

/// While it exists, systemd doesn't start sshd. See sshd.service.d/50-halos.conf.
const OFF: &str = "/etc/halos/ssh-off";

pub fn is_on() -> bool {
    !Path::new(OFF).exists()
}

/// Now and after a restart. Whoever is signed in with SSH stays so.
pub fn set(on: bool) -> Result<()> {
    if on {
        if !is_on() {
            fs::remove_file(OFF)?;
        }
        // Not waiting for it: at a start, systemd may be waiting for halOS.
        run(Command::new("systemctl").args(["--no-block", "start", "sshd.service"]))?;
    } else {
        write_file(Path::new(OFF), b"", 0o644)?;
        run(Command::new("systemctl").args(["stop", "sshd.service"]))?;
    }
    Ok(())
}
