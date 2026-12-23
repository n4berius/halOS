//! Performance modes: how much power the machine may use.
//!
//! The machine's firmware holds the limits and offers up to three modes. halOS picks one. It can't
//! set a number of watts: on Strix Halo that needs access Secure Boot blocks. So the watts shown
//! are what the machine reports.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

const PROFILE: &str = "firmware/acpi/platform_profile";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    LowPower,
    #[default]
    Balanced,
    Performance,
}

impl Mode {
    /// The kernel's name for it.
    pub fn name(self) -> &'static str {
        match self {
            Mode::LowPower => "low-power",
            Mode::Balanced => "balanced",
            Mode::Performance => "performance",
        }
    }

    pub fn parse(name: &str) -> Result<Mode> {
        Ok(match name {
            "low-power" => Mode::LowPower,
            "balanced" => Mode::Balanced,
            "performance" => Mode::Performance,
            _ => bail!("the modes are low-power, balanced and performance"),
        })
    }
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Status {
    /// The modes this machine's firmware offers. Empty: it has none, and nothing can be set.
    pub modes: Vec<Mode>,
    /// The one in use. None too when the firmware is in a mode of its own.
    pub mode: Option<Mode>,
    /// What the processor, GPU and NPU use together now.
    pub watts: Option<f64>,
    /// The most they may use in this mode, if the machine tells.
    pub limit_watts: Option<f64>,
}

pub fn status() -> Status {
    status_in(Path::new("/sys"))
}

fn status_in(sys: &Path) -> Status {
    let read = |p: PathBuf| fs::read_to_string(p).unwrap_or_default();
    let modes = read(sys.join("firmware/acpi/platform_profile_choices"));
    let sensor = sensor(sys);
    let watts = |names: &[&str]| {
        names.iter().find_map(|n| {
            let microwatts: f64 = read(sensor.as_ref()?.join(n)).trim().parse().ok()?;
            (microwatts > 0.0).then_some(microwatts / 1e6)
        })
    };
    Status {
        modes: modes
            .split_whitespace()
            .filter_map(|m| Mode::parse(m).ok())
            .collect(),
        mode: Mode::parse(read(sys.join(PROFILE)).trim()).ok(),
        watts: watts(&["power1_average", "power1_input"]),
        limit_watts: watts(&["power1_cap"]),
    }
}

/// The GPU driver's sensor. On these chips it measures the whole package.
fn sensor(sys: &Path) -> Option<PathBuf> {
    fs::read_dir(sys.join("class/hwmon"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| fs::read_to_string(p.join("name")).is_ok_and(|n| n.trim() == "amdgpu"))
}

/// Sets the mode now. It lasts until the machine restarts; `config.power_mode` keeps it.
pub fn set(mode: Mode) -> Result<()> {
    set_in(Path::new("/sys"), mode)
}

fn set_in(sys: &Path, mode: Mode) -> Result<()> {
    let modes = status_in(sys).modes;
    ensure!(
        !modes.is_empty(),
        "this machine's firmware offers no performance modes"
    );
    ensure!(
        modes.contains(&mode),
        "this machine's firmware has no {} mode",
        mode.name()
    );
    fs::write(sys.join(PROFILE), mode.name())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_and_watts_are_what_the_machine_reports() {
        let sys =
            std::env::temp_dir().join(format!("halos-p-{}", crate::system::random_hex(6).unwrap()));
        assert_eq!(status_in(&sys), Status::default());
        assert!(set_in(&sys, Mode::Balanced).is_err());

        let (acpi, gpu) = (sys.join("firmware/acpi"), sys.join("class/hwmon/hwmon3"));
        fs::create_dir_all(&acpi).unwrap();
        fs::create_dir_all(&gpu).unwrap();
        fs::write(
            acpi.join("platform_profile_choices"),
            "balanced performance\n",
        )
        .unwrap();
        fs::write(acpi.join("platform_profile"), "performance\n").unwrap();
        fs::write(gpu.join("name"), "amdgpu\n").unwrap();
        fs::write(gpu.join("power1_average"), "88500000\n").unwrap();
        let s = status_in(&sys);
        assert_eq!(s.modes, [Mode::Balanced, Mode::Performance]);
        assert_eq!(
            (s.mode, s.watts, s.limit_watts),
            (Some(Mode::Performance), Some(88.5), None)
        );

        set_in(&sys, Mode::Balanced).unwrap();
        assert_eq!(status_in(&sys).mode, Some(Mode::Balanced));
        assert!(set_in(&sys, Mode::LowPower).is_err());
        fs::remove_dir_all(sys).unwrap();
    }
}
