//! Running from the network, with nothing installed.
//!
//! Settings, models and engines are in memory then, and gone at the next start. No disk is touched
//! until the user picks one, either to keep models and settings on or to install halOS. A disk
//! picked once is used again at the next network start: it carries a folder that says so.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::system::{self, ADMIN, ENGINE_ID, ENGINE_USER, MODELS, RUN, SECURE, run};
use crate::{admin, config, parts, run as engines, ssh, vault};

/// Where the engine account keeps the engines' containers.
pub const ENGINE_HOME: &str = "/var/lib/halos-engine";
/// On the models disk. It says that a network start may use the disk, and holds the engines there.
pub const ALLOWED: &str = ".halos-live";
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
    /// An installed halOS kept more models on it.
    Models,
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
        .arg("list")
        .arg(&out))?;
    Ok(serde_json::from_str(&fs::read_to_string(&out)?)?)
}

/// Early at every network start.
pub fn boot() -> Result<()> {
    let account = make_admin().and(make_code());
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
    // Only a disk that is built into the machine.
    let part = match parts::find("halos-models") {
        Ok(Some(part)) => part,
        Ok(None) => return false,
        Err(e) => {
            eprintln!("{e:#}");
            return false;
        }
    };
    if fs::create_dir_all(&look).is_err() {
        return false;
    }
    let mounted = run(Command::new("mount")
        .args(["-o", "ro,norecovery,nodev,nosuid,noexec"])
        .arg(part)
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

/// An installed system gets this account from the installer. Here it is made at every start, without
/// a password unless the start came with one.
fn make_admin() -> Result<()> {
    if run(Command::new("id").arg(ADMIN)).is_ok() {
        return Ok(());
    }
    run(Command::new("useradd").args(["--create-home", "--groups", "wheel", ADMIN]))?;
    match given("halos.admin-password") {
        // Who can give the machine a password this way controls it anyway. They get SSH too.
        Some(p) => {
            admin::set_password(&p)?;
            ssh::set(true)
        }
        None => Ok(()),
    }
}

/// What the machine's firmware or start menu handed over for this start.
fn given(name: &str) -> Option<String> {
    let dir = std::env::var("CREDENTIALS_DIRECTORY").ok()?;
    let text = fs::read_to_string(Path::new(&dir).join(name)).ok()?;
    Some(text.trim_end().to_owned())
}

fn code_file() -> PathBuf {
    Path::new(RUN).join("erase-code")
}

/// A halOS that runs live opens to its whole network without a password. The code shows that whoever
/// erases a drive from a browser can see this machine's display.
fn make_code() -> Result<()> {
    let code = match given("halos.erase-code") {
        Some(c) => c,
        None => {
            let n = u32::from_str_radix(&system::random_hex(4)?, 16)?;
            format!("{:06}", n % 1_000_000)
        }
    };
    system::write_file(&code_file(), code.as_bytes(), 0o600)
}

/// For the display.
pub fn erase_code() -> Option<String> {
    fs::read_to_string(code_file()).ok()
}

fn run_script(what: &str, answers: Option<&str>) -> Result<()> {
    ensure!(is_live(), "halOS is installed here already");
    // What is still held back here, such as clearing the display, would wipe what the script says.
    std::io::stdout().flush()?;
    let done = Command::new(SCRIPT).arg(what).args(answers).status()?;
    if let Some(file) = answers {
        fs::remove_file(file)?;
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
    // The models are there. The settings are only once the disk's encrypted area is open.
    ensure!(
        matches!(vault::state(), vault::State::Open),
        "{}",
        locked_text(kept, vault::has_tpm())
    );
    println!("Models and settings are on the disk now, also after a restart.");
    if config::load().is_ok_and(|c| c.active.is_some()) {
        run(Command::new("systemctl").args(["--no-block", "restart", "halos-engine.service"]))?;
    }
    Ok(())
}

/// What to do when the models are on the disk and its encrypted area didn't open by itself.
fn locked_text(kept: bool, tpm: bool) -> String {
    let models = "The models are on the disk now";
    let how = "Open halOS in the browser, or use the menu on the machine's display, and type";
    match (kept, tpm) {
        (true, _) => format!(
            "{models}. The settings on it are still locked: this machine can't open them by \
             itself. {how} the recovery key of that disk."
        ),
        (false, false) => format!(
            "{models}. The settings are not yet: the disk's encrypted area is locked. {how} the \
             recovery key that the display showed. Until then the settings are in memory only, \
             and a restart loses them."
        ),
        // No recovery key exists yet in this case, so nothing can be typed.
        (false, true) => format!(
            "{models}. The settings are not: this machine's TPM didn't open the disk's encrypted \
             area. They are in memory only, and a restart starts halOS without them."
        ),
    }
}

/// Where the settings from memory wait while the disk's encrypted area is locked.
fn waiting_settings() -> PathBuf {
    Path::new(RUN).join("old/secure")
}

/// After the encrypted area was opened with the recovery key on a network start: the settings
/// that waited in memory go there, and the move that stopped for the key isn't a failure any more.
pub fn unlocked() -> Result<()> {
    if !is_live() {
        return Ok(());
    }
    let aside = waiting_settings();
    if system::is_mounted(&aside.to_string_lossy()) {
        run(Command::new("cp")
            .arg("-a")
            .arg(aside.join("."))
            .arg(SECURE))?;
        run(Command::new("umount").arg(&aside))?;
    }
    let _ = run(Command::new("systemctl").args(["reset-failed", JOB]));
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
    let open = matches!(vault::state(), vault::State::Open);
    for (aside, place) in &old {
        // A disk that had halOS already has its own.
        if !kept {
            // Copied into a locked area's folder, the settings would be hidden once it opens.
            // They wait where they are until then. See unlocked().
            if !open && *place == SECURE {
                continue;
            }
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
}

fn answers(r: &Request) -> Result<String> {
    ensure!(
        r.disk.chars().all(|c| c.is_ascii_alphanumeric()) && !r.disk.is_empty(),
        "that isn't a disk's name"
    );
    ensure!(
        r.keep != r.erase,
        "say either that the disk is kept or that it is erased"
    );
    let word = |b| if b { "yes" } else { "no" };
    Ok(format!(
        "disk={}\nkeep={}\nerase={}\n",
        r.disk,
        word(r.keep),
        word(r.erase)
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
    fn a_locked_disk_is_not_called_done() {
        for (kept, tpm) in [(true, true), (true, false), (false, false), (false, true)] {
            let text = locked_text(kept, tpm);
            assert!(text.starts_with("The models are on the disk now. The settings"));
            assert!(!text.contains("settings are on the disk"));
            // Only where a recovery key exists is one asked for.
            assert_eq!(text.contains("recovery key"), kept || !tpm, "{text}");
        }
        assert!(locked_text(false, false).contains("a restart loses them"));
        assert!(!locked_text(true, false).contains("a restart"));
        assert!(waiting_settings().ends_with("old/secure"));
    }

    #[test]
    fn a_disk_is_erased_only_when_that_is_said() {
        let r = |keep, erase| Request {
            disk: "nvme0n1".into(),
            keep,
            erase,
        };
        assert!(answers(&r(false, true)).unwrap().contains("erase=yes\n"));
        assert!(answers(&r(true, false)).unwrap().contains("erase=no\n"));
        assert!(answers(&r(false, false)).is_err());
        assert!(answers(&r(true, true)).is_err());
        let mut bad = r(false, true);
        bad.disk = "../sda".into();
        assert!(answers(&bad).is_err());
    }
}
