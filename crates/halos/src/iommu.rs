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

/// Whether the machine has an IOMMU at work. Without one, the firmware settings or a kernel
/// argument turned it off.
fn active() -> bool {
    fs::read_dir("/sys/class/iommu").is_ok_and(|mut d| d.next().is_some())
}

/// Why this machine has no NPU to use, in words for its owner. None if it has one.
pub fn npu_problem(npu: bool) -> Option<&'static str> {
    if npu {
        return None;
    }
    Some(why_no_npu(status().is_ok_and(|s| s.off), active()))
}

fn why_no_npu(off_by_halos: bool, active: bool) -> &'static str {
    if off_by_halos {
        "The NPU is off because the IOMMU was turned off in halOS. To turn it on again, open Engines, then Halogen, then GPU and NPU, and choose Graphics chip and NPU."
    } else if !active {
        "The NPU can't start because the IOMMU is off. Turn IOMMU on in the machine's firmware (BIOS) settings, then start the machine again."
    } else {
        "halOS found no NPU. Check that it is on in the machine's firmware (BIOS) settings."
    }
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
        update::restart()?;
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
    fn a_missing_npu_says_what_to_do() {
        assert_eq!(npu_problem(true), None);
        // Off by choice in halOS, which the web UI takes back.
        assert!(why_no_npu(true, false).contains("turned off in halOS"));
        // Off in the firmware: only the machine's own settings help.
        assert!(why_no_npu(false, false).contains("Turn IOMMU on in the machine's firmware"));
        assert!(!why_no_npu(false, true).contains("IOMMU"));
    }

    #[test]
    fn a_change_waits_until_the_restart() {
        assert!(!next(false, None));
        assert!(next(true, None));
        assert!(next(false, Some("off")));
        assert!(!next(true, Some("on")));
    }
}
