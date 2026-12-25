//! Drives that wear out and a machine that runs hot, to warn before something is lost.

use std::fs;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::Mutex;

use serde::Serialize;
use serde_json::{Value, json};

use crate::app::{App, lock, now};
use crate::machine;

/// Strix Halo slows itself down at 100 °C.
const HOT_C: f64 = 95.0;
/// Percent of the writes that the maker planned for.
const WORN: u8 = 90;

#[derive(Default)]
pub struct Health {
    drives: Mutex<Vec<Drive>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Drive {
    /// "nvme0"
    id: String,
    pub name: String,
    pub temp_c: i64,
    /// Percent of the writes that the maker planned for. It can go past 100.
    pub worn: u8,
    hours: u64,
    /// Times that data couldn't be read back.
    lost: u64,
    /// The drive's own warnings, one bit each.
    #[serde(skip)]
    warnings: u8,
    /// What is wrong, for the user. Empty: nothing.
    pub problem: String,
}

impl Drive {
    /// Reads the drive's health page, as the NVMe specification lays it out.
    fn new(id: &str, name: &str, page: &[u8; 512]) -> Drive {
        let count = |at: usize| u64::from_le_bytes(page[at..at + 8].try_into().unwrap());
        let mut d = Drive {
            id: id.into(),
            name: name.into(),
            temp_c: i64::from(u16::from_le_bytes([page[1], page[2]])) - 273,
            worn: page[5],
            hours: count(128),
            lost: count(160),
            warnings: page[0],
            problem: String::new(),
        };
        let has = |bit: u8| d.warnings & (1 << bit) != 0;
        d.problem = if has(3) {
            "It can only be read now, not written. Save a settings backup and replace it."
        } else if has(2) {
            "It reports that it is failing. Save a settings backup and replace it soon."
        } else if has(0) {
            "It has almost no spare room left for worn-out parts. Save a settings backup and replace it soon."
        } else if d.worn >= WORN {
            "It is close to the end of the life its maker planned for. Save a settings backup and plan to replace it."
        } else if d.lost > 0 {
            "It couldn't read back some data. Save a settings backup, and replace it if this number grows."
        } else {
            ""
        }
        .into();
        d
    }

    fn hot(&self) -> bool {
        self.warnings & 2 != 0
    }
}

/// `struct nvme_passthru_cmd` in linux/nvme_ioctl.h.
#[repr(C)]
#[derive(Default)]
struct Command {
    opcode: u8,
    flags: u8,
    reserved: u16,
    namespace: u32,
    cdw2: u32,
    cdw3: u32,
    metadata: u64,
    address: u64,
    metadata_len: u32,
    data_len: u32,
    cdw10: u32,
    cdw11: u32,
    cdw12: u32,
    cdw13: u32,
    cdw14: u32,
    cdw15: u32,
    timeout_ms: u32,
    result: u32,
}

/// _IOWR('N', 0x41, struct nvme_admin_cmd)
const ADMIN_COMMAND: u64 = 0xC048_4E41;

fn health_page(device: &Path) -> std::io::Result<[u8; 512]> {
    let file = File::open(device)?;
    let mut page = [0u8; 512];
    let mut c = Command {
        opcode: 0x02, // get a log page
        namespace: u32::MAX,
        address: page.as_mut_ptr() as u64,
        data_len: 512,
        // Page 2 is the health of the drive. Its length is in words of 4 bytes, less one.
        cdw10: 127 << 16 | 0x02,
        timeout_ms: 5000,
        ..Default::default()
    };
    // SAFETY: the command only reads, and the drive writes data_len bytes into page, which is
    // that long and outlives the call.
    match unsafe { libc::ioctl(file.as_raw_fd(), ADMIN_COMMAND as _, &mut c) } {
        0 => Ok(page),
        -1 => Err(std::io::Error::last_os_error()),
        n => Err(std::io::Error::other(format!("the drive answered {n:#x}"))),
    }
}

/// Asks every NVMe drive. Called every ten minutes.
pub fn look(app: &App) {
    let mut found = Vec::new();
    for e in fs::read_dir("/sys/class/nvme")
        .into_iter()
        .flatten()
        .flatten()
    {
        let id = e.file_name().to_string_lossy().into_owned();
        let name = fs::read_to_string(e.path().join("model")).unwrap_or_default();
        match health_page(&Path::new("/dev").join(&id)) {
            Ok(page) => found.push(Drive::new(&id, name.trim(), &page)),
            Err(e) => eprintln!("halosd: {id} doesn't tell its health: {e}"),
        }
    }
    if let Ok(worn) = std::env::var("HALOS_FAKE_WORN") {
        let mut page = [0u8; 512];
        (page[1], page[2]) = (0x3b, 0x01);
        page[5] = worn.parse().unwrap_or(0);
        page[129] = 9;
        found = vec![Drive::new("nvme0", "Pretend SSD 2TB", &page)];
    }
    found.sort_by(|a, b| a.id.cmp(&b.id));
    *lock(&app.health.drives) = found;
}

/// How many NVMe drives the kernel lists, whether they tell their health or not.
pub fn listed() -> usize {
    fs::read_dir("/sys/class/nvme").map_or(0, |d| d.count())
}

pub fn drives(app: &App) -> Vec<Drive> {
    lock(&app.health.drives).clone()
}

/// Id, level, title and text of what the user should know.
pub fn problems(app: &App) -> Vec<(String, &'static str, String, String)> {
    let mut all = Vec::new();
    // A dismissed warning comes back when the drive gets worse, and one about heat the next day.
    let today = now() / 86400;
    for d in drives(app) {
        if !d.problem.is_empty() {
            let level = if d.warnings & 0b1100 != 0 {
                "error"
            } else {
                "warning"
            };
            all.push((
                format!(
                    "drive-{}-{}-{}-{}",
                    d.id,
                    d.warnings & 0b1101,
                    d.worn / 10,
                    d.lost
                ),
                level,
                format!("The drive {} needs attention", d.name),
                d.problem.clone(),
            ));
        }
        if d.hot() {
            all.push((
                format!("drive-hot-{}-{today}", d.id),
                "warning",
                format!("The drive {} is too hot", d.name),
                format!(
                    "It is at {} °C and slows down. Check that air can flow around the machine.",
                    d.temp_c
                ),
            ));
        }
    }
    if let Some(t) = machine::heat(app).filter(|t| *t >= HOT_C) {
        all.push((
            format!("hot-{today}"),
            "warning",
            "The machine is very hot".into(),
            format!(
                "It has been at about {t:.0} °C for five minutes, so it slows down to protect itself. Check that air can flow around it and that its vents are clean, or choose a lower performance mode."
            ),
        ));
    }
    all
}

pub fn json(app: &App) -> Value {
    json!(drives(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(change: impl FnOnce(&mut [u8; 512])) -> Drive {
        let mut p = [0u8; 512];
        (p[1], p[2]) = (0x3b, 0x01); // 315 K
        change(&mut p);
        Drive::new("nvme0", "Test", &p)
    }

    #[test]
    fn the_command_has_the_size_the_kernel_expects() {
        assert_eq!(std::mem::size_of::<Command>(), 0x48);
    }

    #[test]
    fn a_healthy_drive_has_no_problem() {
        let d = page(|p| {
            p[5] = 3;
            p[128] = 200;
        });
        assert_eq!((d.temp_c, d.worn, d.hours, d.lost), (42, 3, 200, 0));
        assert_eq!(d.problem, "");
        assert!(!d.hot());
    }

    #[test]
    fn the_worst_problem_is_told() {
        assert!(page(|p| p[0] = 0b1101).problem.contains("only be read"));
        assert!(page(|p| p[0] = 0b0100).problem.contains("failing"));
        assert!(page(|p| p[5] = 130).problem.contains("end of the life"));
        assert!(page(|p| p[160] = 1).problem.contains("read back"));
    }

    #[test]
    fn heat_is_not_a_fault() {
        let d = page(|p| p[0] = 0b10);
        assert!(d.hot());
        assert_eq!(d.problem, "");
    }
}
