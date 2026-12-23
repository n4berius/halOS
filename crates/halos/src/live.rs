//! Running from the network, with nothing installed.
//!
//! Settings, models and engines are in memory then, and gone at the next start. No disk is touched
//! until the user picks one, either to keep models and settings on or to install halOS. A disk
//! picked once is used again at the next network start: it carries a folder that says so.

use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::system::{self, ADMIN, ENGINE_ID, ENGINE_USER, MODELS, RUN, SECURE, run};
use crate::{config, run as engines, vault};

const ENGINE_HOME: &str = "/var/lib/halos-engine";
const MODELS_DEVICE: &str = "/dev/disk/by-partlabel/halos-models";
/// On the models disk. It says that a network start may use the disk, and holds the engines there.
const ALLOWED: &str = ".halos-live";
const SCRIPT: &str = "/usr/libexec/halos/live-disk";
const JOB: &str = "halos-live-job";

fn has_word(cmdline: &str, word: &str) -> bool {
    cmdline.split_whitespace().any(|w| w == word)
}

fn asked_for(word: &str) -> bool {
    has_word(
        &fs::read_to_string("/proc/cmdline").unwrap_or_default(),
        word,
    )
}

pub fn is_live() -> bool {
    asked_for("halos.live")
}

/// The user picked "Install halOS" in the network menu.
pub fn wants_install() -> bool {
    is_live() && asked_for("halos.install")
}

#[derive(Debug, Serialize)]
pub struct Status {
    /// halOS runs from the network and isn't installed.
    pub live: bool,
    /// Settings and models are in memory, so a restart loses them.
    pub in_memory: bool,
    /// The disk they are on otherwise, such as "nvme0n1".
    pub disk: Option<String>,
}

pub fn status() -> Status {
    let live = is_live();
    let source = run(Command::new("findmnt").args(["-nvo", "SOURCE", MODELS]))
        .unwrap_or_default()
        .trim()
        .to_owned();
    let on_disk = source.starts_with("/dev/");
    Status {
        live,
        in_memory: live && !on_disk,
        disk: on_disk
            .then(|| run(Command::new("lsblk").args(["-ndo", "PKNAME", &source])).ok())
            .flatten()
            .map(|s| s.trim().to_owned()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Content {
    Nothing,
    Data,
    /// halOS is on it, so its models and settings can be kept.
    Halos,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Disk {
    pub name: String,
    pub model: String,
    pub bytes: u64,
    pub has: Content,
}

/// The internal disks that are large enough. The installer's own rules pick them.
pub fn disks() -> Result<Vec<Disk>> {
    let out = Path::new(RUN).join("disks.json");
    run(Command::new("/usr/libexec/halos/plan")
        .arg(&out)
        .env("HALOS_LIVE", "list"))?;
    Ok(serde_json::from_str(&fs::read_to_string(&out)?)?)
}

/// Early at every network start.
pub fn boot() -> Result<()> {
    let account = make_admin();
    let disk = if disk_is_allowed() {
        use_disk()
    } else {
        use_memory()
    };
    account.and(disk)
}

fn mount_memory(path: &str, mode: &str, owner: u32) -> Result<()> {
    fs::create_dir_all(path)?;
    let options = format!("nodev,nosuid,mode={mode},uid={owner},gid={owner}");
    run(Command::new("mount").args(["-t", "tmpfs", "-o", &options, "halos", path]))?;
    let _ = run(Command::new("restorecon").arg(path));
    Ok(())
}

fn use_memory() -> Result<()> {
    mount_memory(SECURE, "0700", 0)?;
    mount_memory(MODELS, "0755", ENGINE_ID)?;
    // Podman can't keep containers on "/" itself, which is already a layer over another.
    mount_memory(ENGINE_HOME, "0750", ENGINE_ID)
}

/// Looks without changing anything, not even the file system's own notes.
fn disk_is_allowed() -> bool {
    let look = Path::new(RUN).join("look");
    if !Path::new(MODELS_DEVICE).exists() || fs::create_dir_all(&look).is_err() {
        return false;
    }
    let mounted = run(Command::new("mount")
        .args(["-o", "ro,norecovery,nodev,nosuid,noexec", MODELS_DEVICE])
        .arg(&look));
    let found = look.join(ALLOWED).is_dir();
    if mounted.is_ok() {
        let _ = run(Command::new("umount").arg(&look));
    }
    found
}

fn use_disk() -> Result<()> {
    engines::mount_models()?;
    let allowed = Path::new(MODELS).join(ALLOWED);
    let engine_home = allowed.join("engine");
    // The engine account can write here, so a link could lead root to any other folder.
    ensure!(
        !allowed.is_symlink() && !engine_home.is_symlink(),
        "the models disk has a link where the engines should be"
    );
    fs::create_dir_all(&engine_home)?;
    fs::create_dir_all(ENGINE_HOME)?;
    // The models can't hold programs, but the engines' containers have to.
    run(Command::new("mount")
        .arg("--bind")
        .args([engine_home.as_path(), Path::new(ENGINE_HOME)]))?;
    run(Command::new("mount").args(["-o", "remount,bind,nodev,nosuid,exec", ENGINE_HOME]))?;
    run(Command::new("chown").args([&format!("{ENGINE_USER}:"), ENGINE_HOME]))?;
    run(Command::new("chmod").args(["0750", ENGINE_HOME]))?;
    let _ = run(Command::new("restorecon").arg(ENGINE_HOME));
    // Locked settings are no failure here: the display and the web UI offer to unlock them.
    if let Err(e) = vault::open_with_tpm() {
        eprintln!("{e:#}");
    }
    Ok(())
}

/// On an installed system: removes what a network start left on the models disk.
pub fn tidy() {
    let _ = fs::remove_dir_all(Path::new(MODELS).join(ALLOWED));
}

/// An installed system gets this account from the installer. Here it gets a password of its own at
/// every start, which only someone at the display can read.
fn make_admin() -> Result<()> {
    if run(Command::new("id").arg(ADMIN)).is_ok() {
        return Ok(());
    }
    run(Command::new("useradd").args(["--create-home", "--groups", "wheel", ADMIN]))?;
    let given = std::env::var("CREDENTIALS_DIRECTORY")
        .ok()
        .and_then(|d| fs::read_to_string(Path::new(&d).join("halos.admin-password")).ok());
    let password = match &given {
        Some(p) => p.trim_end().to_owned(),
        None => easy_password()?,
    };
    system::run_with_input(
        &mut Command::new("chpasswd"),
        Some(format!("{ADMIN}:{password}\n").as_bytes()),
    )?;
    if given.is_none() {
        system::write_file(&password_file(), password.as_bytes(), 0o600)?;
    }
    Ok(())
}

fn password_file() -> std::path::PathBuf {
    Path::new(RUN).join("first-password")
}

/// For the display. None once the user chose another one.
pub fn first_password() -> Option<String> {
    fs::read_to_string(password_file()).ok()
}

pub fn forget_first_password() {
    let _ = fs::remove_file(password_file());
}

/// 60 random bits, in letters and digits that can't be mistaken for each other.
fn easy_password() -> Result<String> {
    const LETTERS: &[u8; 32] = b"abcdefghjkmnpqrstuvwxyz023456789";
    let hex = system::random_hex(12)?;
    let letters: Vec<char> = (0..12)
        .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0))
        .map(|b| LETTERS[usize::from(b) % 32] as char)
        .collect();
    Ok(letters
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("-"))
}

fn run_script(what: &str, answers: Option<&str>) -> Result<()> {
    ensure!(is_live(), "halOS is installed here already");
    let done = Command::new(SCRIPT).arg(what).args(answers).status()?;
    if let Some(file) = answers {
        fs::remove_file(file)?; // it can hold a password
    }
    ensure!(done.success(), "nothing more was done");
    Ok(())
}

/// Installs halOS. Without answers it asks on the terminal.
pub fn install(answers: Option<&str>) -> Result<()> {
    run_script("install", answers)?;
    println!("halOS is installed. Restart the machine, and let it start from its own disk.");
    Ok(())
}

/// Keeps models and settings on a disk from now on. Without answers it asks on the terminal.
pub fn keep(answers: Option<&str>) -> Result<()> {
    ensure!(
        !is_live() || status().in_memory,
        "a disk is in use for this already"
    );
    run_script("data", answers)?;
    let ready = fs::read_to_string(Path::new(RUN).join("disk-ready"))?;
    let kept = ready.lines().nth(1) == Some("yes");

    // Everything that uses the two places stops, then finds them again on the disk.
    let web = run(Command::new("systemctl").args(["is-active", "halosd.service"])).is_ok();
    if web {
        run(Command::new("systemctl").args(["stop", "halosd.service"]))?;
    }
    let moved = move_to_disk(kept);
    if web {
        run(Command::new("systemctl").args(["start", "halosd.service"]))?;
    }
    moved?;
    println!("Models and settings are on the disk now, also after a restart.");
    if config::load().is_ok_and(|c| c.active.is_some()) {
        run(Command::new("systemctl").args(["--no-block", "restart", "halos-engine.service"]))?;
    }
    Ok(())
}

fn move_to_disk(kept: bool) -> Result<()> {
    let user = format!("user@{ENGINE_ID}.service");
    engines::stop_running()?;
    run(Command::new("systemctl").args(["stop", &user]))?;
    // Still reachable under another name after the disk takes their place.
    let old = [SECURE, MODELS].map(|p| {
        let name = Path::new(p).file_name().unwrap_or_default().to_owned();
        (Path::new(RUN).join("old").join(name), p)
    });
    for (aside, place) in &old {
        fs::create_dir_all(aside)?;
        run(Command::new("mount").arg("--bind").arg(place).arg(aside))?;
        run(Command::new("umount").arg(place)).context("the old place is still in use")?;
    }
    run(Command::new("umount").arg(ENGINE_HOME))?;
    engines::mount_models()?;
    fs::create_dir_all(Path::new(MODELS).join(ALLOWED))?;
    use_disk()?;
    for (aside, place) in &old {
        // A disk that had halOS already has its own.
        if !kept {
            run(Command::new("cp").arg("-a").arg(aside.join(".")).arg(place))?;
        }
        run(Command::new("umount").arg(aside))?;
    }
    run(Command::new("systemctl").args(["start", &user]))?;
    Ok(())
}

/// What the web UI asks for. Erasing a disk needs `erase`, which the user must have agreed to.
#[derive(Debug, Default, Deserialize)]
pub struct Request {
    pub disk: String,
    /// The disk has halOS on it: keep its models and settings.
    #[serde(default)]
    pub keep: bool,
    #[serde(default)]
    pub erase: bool,
    /// For halos_admin on the installed system.
    #[serde(default)]
    pub password: String,
}

fn answers(r: &Request) -> Result<String> {
    ensure!(
        r.disk.chars().all(|c| c.is_ascii_alphanumeric()) && !r.disk.is_empty(),
        "that isn't a disk's name"
    );
    ensure!(
        !r.password.chars().any(char::is_control),
        "the password can't have control characters"
    );
    ensure!(
        r.keep != r.erase,
        "say either that the disk is kept or that it is erased"
    );
    let word = |b| if b { "yes" } else { "no" };
    Ok(format!(
        "disk={}\nkeep={}\nerase={}\npassword={}\n",
        r.disk,
        word(r.keep),
        word(r.erase),
        r.password
    ))
}

/// Starts keep() in the background. It restarts the web service on the way.
pub fn begin_keep(r: &Request) -> Result<()> {
    begin("keep", r)
}

pub fn begin_install(r: &Request) -> Result<()> {
    begin("install", r)
}

fn begin(what: &str, r: &Request) -> Result<()> {
    ensure!(is_live(), "halOS is installed here already");
    ensure!(job().state != JobState::Running, "one is running already");
    let _ = run(Command::new("systemctl").args(["stop", JOB]));
    let _ = run(Command::new("systemctl").args(["reset-failed", JOB]));
    system::write_file(&Path::new(RUN).join(JOB), what.as_bytes(), 0o600)?;
    let file = Path::new(RUN).join("answers");
    system::write_file(&file, answers(r)?.as_bytes(), 0o600)?;
    run(Command::new("systemd-run")
        .args(["--no-block", "--unit", JOB])
        .args(["--property=Type=oneshot", "--property=RemainAfterExit=yes"])
        .args(["/usr/bin/halos", "live", what])
        .arg(&file))?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    None,
    Running,
    Done,
    Failed,
}

#[derive(Debug, Serialize)]
pub struct Job {
    pub state: JobState,
    /// "keep" or "install".
    pub what: Option<String>,
    /// What it said last.
    pub log: Vec<String>,
}

/// How the last begin_keep or begin_install is going.
pub fn job() -> Job {
    let shown = run(Command::new("systemctl").args(["show", "-P", "ActiveState", JOB]));
    let state = match shown.unwrap_or_default().trim() {
        "activating" => JobState::Running,
        "active" => JobState::Done,
        "failed" => JobState::Failed,
        _ => JobState::None,
    };
    // Only what the job itself said, not systemd's lines about it: the reason of a failure is there.
    let unit = format!("_SYSTEMD_UNIT={JOB}.service");
    let log = run(Command::new("journalctl").args(["-b", "-o", "cat", "-n", "40", &unit]))
        .unwrap_or_default();
    Job {
        state,
        what: fs::read_to_string(Path::new(RUN).join(JOB)).ok(),
        log: log.lines().map(str::to_owned).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_whole_word_means_live() {
        assert!(has_word("root=live:x halos.live quiet\n", "halos.live"));
        assert!(!has_word(
            "root=x halos.live=0 nohalos.live\n",
            "halos.live"
        ));
    }

    #[test]
    fn a_first_password_is_easy_to_type() {
        let p = easy_password().unwrap();
        assert_eq!(p.len(), 14);
        assert!(!p.contains(['l', 'i', 'o', '1']), "{p}");
        assert_ne!(p, easy_password().unwrap());
    }

    #[test]
    fn a_disk_is_erased_only_when_that_is_said() {
        let r = |keep, erase| Request {
            disk: "nvme0n1".into(),
            keep,
            erase,
            password: "a password".into(),
        };
        assert!(answers(&r(false, true)).unwrap().contains("erase=yes\n"));
        assert!(answers(&r(true, false)).unwrap().contains("erase=no\n"));
        assert!(answers(&r(false, false)).is_err());
        assert!(answers(&r(true, true)).is_err());
        let mut bad = r(false, true);
        bad.password = "x\nerase=yes".into();
        assert!(answers(&bad).is_err());
        bad.password.clear();
        bad.disk = "../sda".into();
        assert!(answers(&bad).is_err());
    }
}
