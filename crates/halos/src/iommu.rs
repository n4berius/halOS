//! Turns the IOMMU off, for an engine that uses only the GPU.
//!
//! The IOMMU decides which memory a device may reach. Halogen measured 13 to 16% faster reading of
//! prompts without it, on one Strix Halo. The NPU needs it, and it keeps a device in a USB4 port out
//! of the machine's memory. (With iommu=pt, built-in devices and PCIe cards reach all of it anyway.)
//! So it is on unless the user chooses otherwise.
//!
//! bootc keeps the choice as a kernel argument of its own source, which later versions inherit. A
//! change makes a second copy of the system with other arguments. The copy before it stays in the
//! start menu, for a machine that doesn't start well.

use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::system::{run, write_file};
use crate::{live, update};

const ARGUMENT: &str = "amd_iommu=off";
/// What the next start will use, if it differs. In memory, because a restart settles it.
const NEXT: &str = "/run/halos/iommu-next";

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    /// How the machine runs now.
    pub off: bool,
    /// How it starts next time. A difference waits for a restart.
    pub off_next: bool,
    /// Not on other processors, nor while halOS isn't installed.
    pub can_change: bool,
}

pub fn status() -> Result<Status> {
    let words = fs::read_to_string("/proc/cmdline")?;
    let off = words
        .split_whitespace()
        .any(|w| w == ARGUMENT || w == "iommu=off");
    let amd = fs::read_to_string("/proc/cpuinfo")?.contains("AuthenticAMD");
    Ok(Status {
        off,
        off_next: next(off, fs::read_to_string(NEXT).ok().as_deref()),
        can_change: amd && !live::is_live(),
    })
}

fn next(now: bool, waiting: Option<&str>) -> bool {
    waiting.map_or(now, |w| w == "off")
}

/// Whether a change waits for a restart.
pub fn waits() -> bool {
    Path::new(NEXT).exists()
}

/// Changes how the machine starts next time, and doesn't restart it. An update that is downloaded
/// comes with the same restart.
pub fn set(off: bool) -> Result<()> {
    let s = status()?;
    ensure!(
        s.can_change,
        "the IOMMU can only be changed on an installed halOS with an AMD processor"
    );
    if s.off_next == off {
        return Ok(());
    }
    if s.off == off && !update::status(false)?.downloaded.is_some() {
        // Only the change itself waits, so there is nothing else to restart into.
        run(Command::new("ostree").args(["admin", "undeploy", "0"]))
            .context("the change couldn't be taken back")?;
    } else {
        write_arguments(off)?;
    }
    if s.off == off {
        fs::remove_file(NEXT)?;
    } else {
        write_file(Path::new(NEXT), if off { b"off" } else { b"on" }, 0o644)?;
    }
    Ok(())
}

fn write_arguments(off: bool) -> Result<()> {
    let mut c = Command::new("bootc");
    c.args(["loader-entries", "set-options-for-source"])
        .args(["--source", "halos-iommu"]);
    if off {
        c.args(["--options", ARGUMENT]);
    }
    run(&mut c).context("the start of the machine couldn't be changed")?;
    Ok(())
}

/// Restarts the machine if a change still waits for it. It may have restarted for something else.
pub fn restart() -> Result<()> {
    update::cancel(update::Job::Restart)?;
    if waits() {
        run(Command::new("systemctl").arg("reboot"))?;
    }
    Ok(())
}

/// A download replaces what waits for the restart, so the change is made again on top of it.
pub fn after_download() -> Result<()> {
    if waits() {
        write_arguments(status()?.off_next)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_waits_until_the_restart() {
        assert!(!next(false, None));
        assert!(next(true, None));
        assert!(next(false, Some("off")));
        assert!(!next(true, Some("on")));
    }
}
