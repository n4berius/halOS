//! Updates of halOS itself, and restarts at a time the user picks.
//!
//! A new version is downloaded beside the running one and changes nothing until the machine
//! restarts into it. The version before stays on the disk to go back to.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

use crate::system::{run, write_file};
use crate::{iommu, live};

/// Where the notes of each version are, for people and for the web UI.
pub const NOTES: &str = "https://github.com/n4berius/halOS/releases/tag/v";

#[derive(Debug, Default, PartialEq, serde::Serialize)]
pub struct Status {
    pub version: String,
    /// A newer version that can be downloaded.
    pub available: Option<String>,
    /// A newer version that is on the disk and waits for a restart.
    pub downloaded: Option<String>,
    /// On the disk, but older than this one or as old. It never starts.
    #[serde(skip)]
    pub refused: Option<String>,
    /// The version before this one, to go back to.
    pub previous: Option<String>,
}

impl Status {
    pub fn describe(&self) -> String {
        let mut s = format!("halOS {}\n", self.version);
        if let Some(v) = &self.downloaded {
            s += &format!("{v} is downloaded and waits for a restart. What's new: {NOTES}{v}\n");
        } else if let Some(v) = &self.available {
            s += &format!("{v} can be downloaded. What's new: {NOTES}{v}\n");
        } else {
            s += "This is the newest version\n";
        }
        s
    }
}

/// Whether version `a` comes after `b`. A security patch of 0.0.7 is 0.0.7.1.
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parts(a) > parts(b)
}

/// A version that halOS's maker didn't approve, or one that was changed after that.
#[derive(Debug)]
pub struct NotApproved;

impl std::fmt::Display for NotApproved {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(
            "the newest version isn't approved with halOS's key, so this machine didn't take it. \
             It stays on the version it has and keeps working. Try again later",
        )
    }
}

impl std::error::Error for NotApproved {}

/// Runs bootc where it fetches something. It checks the signature as /etc/containers/policy.json says.
fn fetch(cmd: &mut Command) -> Result<()> {
    match run(cmd) {
        Ok(_) => Ok(()),
        Err(e) if refused(&format!("{e:#}")) => {
            eprintln!("{e:#}");
            Err(NotApproved.into())
        }
        Err(e) => Err(e),
    }
}

fn refused(message: &str) -> bool {
    let m = message.to_lowercase();
    m.contains("signature was required")
        || m.contains("signature verification failed")
        || m.contains("image rejected")
        || m.contains("rejected by policy")
}

/// With `ask`, asks the release server first, which needs the internet.
pub fn status(ask: bool) -> Result<Status> {
    if live::is_live() {
        return Ok(Status {
            version: crate::version().into(),
            ..Status::default()
        });
    }
    if ask {
        fetch(Command::new("bootc").args(["upgrade", "--check"]))
            .context("couldn't look for updates")?;
    }
    parse(&run(
        Command::new("bootc").args(["status", "--format=json"])
    )?)
}

fn parse(json: &str) -> Result<Status> {
    let v: Value = serde_json::from_str(json)?;
    let s = &v["status"];
    let version = |image: &Value| {
        let v = image["version"].as_str().or(image["imageDigest"].as_str());
        v.map(str::to_owned)
    };
    let digest = |image: &Value| image["imageDigest"].as_str().map(str::to_owned);
    let booted = &s["booted"]["image"];
    let staged = &s["staged"]["image"];
    let rollback = &s["rollback"]["image"];
    let running = version(booted).unwrap_or_else(|| crate::version().into());
    // Never an older one: it is signed too, but may have holes that are fixed by now. Nor another
    // build with the same number, which would only confuse: the notes of both are the same.
    let after_this = |v: &String| newer(v, &running);
    // bootc notes what it found at the version it downloaded last. That can be the one that waits for
    // a restart, or the one that somebody went back from. What the others say can be out of date.
    let waits = version(staged).filter(after_this);
    let available = ["booted", "staged", "rollback"]
        .iter()
        .map(|which| &s[*which]["cachedUpdate"])
        .filter(|c| digest(c) != digest(booted))
        .filter_map(version)
        .filter(after_this)
        .filter(|v| waits.as_ref().is_none_or(|w| newer(v, w)))
        .reduce(|a, b| if newer(&b, &a) { b } else { a });
    Ok(Status {
        available,
        // The same version with other kernel arguments is no update.
        downloaded: version(staged)
            .filter(after_this)
            .filter(|_| digest(staged) != digest(booted)),
        refused: version(staged)
            .filter(|v| !after_this(v))
            .filter(|_| digest(staged) != digest(booted)),
        previous: version(rollback).filter(|_| digest(rollback) != digest(booted)),
        version: running,
    })
}

/// Accepts every image. Only for one download, in a view of the files that nothing else has.
const NO_CHECK: &str = r#"{"default":[{"type":"insecureAcceptAnything"}]}"#;

/// With `unsigned`, takes a version that nobody approved. That is the way out if both keys of halOS
/// are lost: without it, no machine could ever update again. The web UI doesn't offer it.
pub fn download(unsigned: bool) -> Result<()> {
    ensure!(
        !live::is_live(),
        "halOS isn't installed here. Start it from the network again, or from a newer USB drive, to get the newest version"
    );
    let args = ["upgrade", "--download-only"];
    if unsigned {
        let policy = Path::new("/run/halos/no-check.json");
        write_file(policy, NO_CHECK.as_bytes(), 0o644)?;
        run(Command::new("unshare")
            .args(["--mount", "sh", "-c"])
            .arg("mount --bind \"$0\" /etc/containers/policy.json && exec bootc \"$@\"")
            .arg(policy)
            .args(args))?;
    } else {
        fetch(Command::new("bootc").args(args))?;
    }
    not_older()?;
    iommu::after_download()
}

/// What is offered can change between the look and the download.
fn not_older() -> Result<()> {
    if let Some(v) = status(false)?.refused {
        bail!(
            "{v} was offered as an update, but it isn't newer than this version. It won't be used"
        );
    }
    Ok(())
}

/// Restarts the machine into what waits for it: the downloaded version, a change of the IOMMU, or both.
pub fn apply() -> Result<()> {
    ensure!(
        iommu::waits() || status(false)?.downloaded.is_some(),
        "no update is downloaded"
    );
    not_older()?;
    cancel(Job::System)?;
    run(Command::new("bootc").args(["upgrade", "--from-downloaded"]))?;
    restart()
}

/// Gone after a restart, like everything in /run.
const RESTARTING: &str = "/run/halos/restarting";

/// Whether an update is restarting the machine. The web UI shows that on every page.
pub fn restarting() -> bool {
    Path::new(RESTARTING).exists()
}

/// Restarts the machine. Returns only if that didn't work.
pub(crate) fn restart() -> Result<()> {
    write_file(Path::new(RESTARTING), b"", 0o644)?;
    // Open pages ask every two seconds. A large engine then takes up to 90 seconds to stop, without
    // the web UI, and until now they still said "Downloading" all that time.
    sleep(Duration::from_secs(5));
    let done = run(Command::new("systemctl").arg("reboot"));
    if done.is_ok() {
        // This ends with the system.
        sleep(Duration::from_secs(180));
    }
    let _ = std::fs::remove_file(RESTARTING);
    done?;
    bail!("the machine didn't restart. Restart it yourself to finish")
}

/// Restarts the machine into the version before this one, which is still on the disk. What changed in
/// /etc since then, such as the halos_admin password, goes back with it.
pub fn back() -> Result<()> {
    ensure!(
        status(false)?.previous.is_some(),
        "there is no earlier version on this machine"
    );
    cancel(Job::System)?;
    run(Command::new("bootc").arg("rollback"))?;
    restart()
}

/// Something that can wait for a time the user picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    /// Restart the machine into the downloaded halOS.
    System,
    /// Restart the engine, into its newest version and settings.
    Engine,
    /// Restart the machine for a change of the IOMMU.
    Restart,
}

impl Job {
    fn parts(self) -> (&'static str, &'static str) {
        match self {
            Job::System => ("halos-update-later", "update apply"),
            Job::Engine => ("halos-engine-later", "engine restart"),
            Job::Restart => ("halos-restart-later", "iommu restart"),
        }
    }

    fn file(self, kind: &str) -> PathBuf {
        Path::new("/etc/systemd/system").join(format!("{}.{kind}", self.parts().0))
    }
}

/// Runs the job once, at a time such as "2026-12-24 03:00" in the machine's time zone.
pub fn schedule(job: Job, when: &str) -> Result<()> {
    ensure!(is_time(when), "write the time as 2026-12-24 03:00");
    let next = run(Command::new("systemd-analyze").args(["calendar", when]))?;
    ensure!(
        !next.contains("Next elapse: never"),
        "{when} is in the past"
    );
    let (name, command) = job.parts();
    write_file(
        &job.file("service"),
        format!(
            "[Unit]\nDescription=halOS {command}\n\n[Service]\nExecStart=/usr/bin/halos {command}\n"
        )
        .as_bytes(),
        0o644,
    )?;
    // Persistent: if the machine is off at that time, the job runs at the next start.
    write_file(
        &job.file("timer"),
        format!(
            "[Unit]\nDescription=halOS {command} later\n\n[Timer]\nOnCalendar={when}\n\
             AccuracySec=1s\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n"
        )
        .as_bytes(),
        0o644,
    )?;
    run(Command::new("systemctl").arg("daemon-reload"))?;
    let timer = format!("{name}.timer");
    run(Command::new("systemctl").args(["enable", &timer]))?;
    run(Command::new("systemctl").args(["restart", &timer]))?;
    Ok(())
}

/// When the job is set to run, if it is.
pub fn scheduled(job: Job) -> Option<String> {
    let text = std::fs::read_to_string(job.file("timer")).ok()?;
    let when = text.lines().find_map(|l| l.strip_prefix("OnCalendar="))?;
    Some(when.to_owned())
}

pub fn cancel(job: Job) -> Result<()> {
    if scheduled(job).is_some() {
        let timer = format!("{}.timer", job.parts().0);
        run(Command::new("systemctl").args(["disable", "--now", &timer]))?;
        // The service file stays: it may be what is running this.
        std::fs::remove_file(job.file("timer"))?;
    }
    Ok(())
}

fn is_time(s: &str) -> bool {
    let shape: String = s
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    shape == "0000-00-00 00:00"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_of_an_update_is_read_from_bootc() {
        let image = |v: &str, d: &str| format!(r#"{{"version":"{v}","imageDigest":"{d}"}}"#);
        let status = |cached: &str, staged: &str| {
            let old = image("0.0.1", "sha256:1");
            parse(&format!(
                r#"{{"status":{{"booted":{{"image":{old},"cachedUpdate":{cached}}},
                "staged":{staged},"rollback":null}}}}"#
            ))
            .unwrap()
        };
        let new = image("0.0.2", "sha256:2");
        assert_eq!(status("null", "null").available, None);
        assert_eq!(status(&image("0.0.1", "sha256:1"), "null").available, None);
        assert_eq!(status(&new, "null").available.as_deref(), Some("0.0.2"));
        let rebuilt = image("0.0.1", "sha256:3");
        assert_eq!(status(&rebuilt, "null").available, None);
        let patch = image("0.0.1.1", "sha256:5");
        assert_eq!(status(&patch, "null").available.as_deref(), Some("0.0.1.1"));
        // An older one that was approved once, put back by someone else.
        let older = image("0.0.0.9", "sha256:6");
        assert_eq!(status(&older, "null").available, None);
        let staged = status("null", &format!(r#"{{"image":{older}}}"#));
        assert_eq!(staged.downloaded, None);
        assert_eq!(staged.refused.as_deref(), Some("0.0.0.9"));
        // Something older was downloaded before this one came out.
        let newest = image("0.0.3", "sha256:4");
        let behind = status(&newest, &format!(r#"{{"image":{new}}}"#));
        assert_eq!(behind.available.as_deref(), Some("0.0.3"));
        assert_eq!(behind.downloaded.as_deref(), Some("0.0.2"));
        // As bootc has it then: the newest at the one that waits, and an old finding at the running one.
        let noted = status(
            &new,
            &format!(r#"{{"image":{new},"cachedUpdate":{newest}}}"#),
        );
        assert_eq!(noted.available.as_deref(), Some("0.0.3"));
        let old_finding = status(
            &new,
            &format!(r#"{{"image":{newest},"cachedUpdate":null}}"#),
        );
        assert_eq!(old_finding.available, None);
        assert_eq!(old_finding.downloaded.as_deref(), Some("0.0.3"));
        // Somebody went back from 0.0.2, and then 0.0.3 came out.
        let went_back = parse(&format!(
            r#"{{"status":{{"booted":{{"image":{},"cachedUpdate":{new}}},"staged":null,
            "rollback":{{"image":{new},"cachedUpdate":{newest}}}}}}}"#,
            image("0.0.1", "sha256:1")
        ))
        .unwrap();
        assert_eq!(went_back.available.as_deref(), Some("0.0.3"));
        let waiting = status(&new, &format!(r#"{{"image":{new}}}"#));
        assert_eq!(waiting.downloaded.as_deref(), Some("0.0.2"));
        assert_eq!(waiting.available, None);
        assert_eq!(waiting.version, "0.0.1");
        let same = image("0.0.1", "sha256:1");
        let other_arguments = status("null", &format!(r#"{{"image":{same}}}"#));
        assert_eq!(other_arguments.downloaded, None);
    }

    #[test]
    fn versions_are_compared_by_number() {
        assert!(
            newer("0.24.10", "0.24.9") && newer("0.25.0", "0.24.9") && newer("0.0.7.1", "0.0.7")
        );
        assert!(
            !newer("0.24.1", "0.24.1") && !newer("0.9.0", "0.10.0") && !newer("sha256:1", "0.0.7")
        );
    }

    #[test]
    fn a_missing_approval_is_told_from_other_trouble() {
        assert!(refused(
            "Source image rejected: A signature was required, but no signature exists"
        ));
        assert!(refused(
            "cryptographic signature verification failed: invalid signature"
        ));
        assert!(!refused(
            "pinging container registry ghcr.io: no route to host"
        ));
    }

    #[test]
    fn only_a_plain_time_is_taken() {
        assert!(is_time("2026-12-24 03:00"));
        for bad in ["", "daily", "2026-12-24", "2026-12-24 03:00\nUnit=x"] {
            assert!(!is_time(bad));
        }
    }
}
