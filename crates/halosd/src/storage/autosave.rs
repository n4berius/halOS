//! Settings backups that halOS writes to a share by itself, every day or every week.

use std::process::Command;
use std::sync::Mutex;

use anyhow::{Context, Result, anyhow};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::system::{random_hex, run};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, now, refuse, sentence};
use crate::auth::Admin;
use crate::{Body, Shared, backup, machine, shares};

const DAY_S: u64 = 86400;
/// After one that failed.
const AGAIN_S: u64 = 3600;

#[derive(Clone, Serialize, Deserialize)]
pub struct Plan {
    share: String,
    /// Inside the share. Empty: its top.
    #[serde(default)]
    folder: String,
    weekly: bool,
    /// How many files stay there.
    keep: usize,
    #[serde(default)]
    password: String,
    /// Tells this machine's files from those of another halOS in the same folder.
    #[serde(default)]
    mark: String,
    #[serde(default)]
    last: u64,
}

#[derive(Default)]
pub struct Autosave {
    /// Why the last one failed, and when to try again.
    failed: Mutex<Option<(String, u64)>>,
    /// One at a time.
    one: Mutex<()>,
}

impl Plan {
    /// Also for a plan out of a backup. False: it isn't one to keep.
    pub(crate) fn tidy(&mut self) -> bool {
        self.folder = self
            .folder
            .trim()
            .replace('\\', "/")
            .trim_matches('/')
            .to_owned();
        self.keep = self.keep.clamp(1, 365);
        self.password.chars().count() >= 8
    }

    fn start(&self) -> String {
        format!("{}-{}-settings-", machine::hostname(), self.mark)
    }

    fn file(&self, name: &str) -> String {
        match self.folder.as_str() {
            "" => name.to_owned(),
            f => format!("{f}/{name}"),
        }
    }

    fn due(&self, at: u64) -> bool {
        let every = if self.weekly { 7 * DAY_S } else { DAY_S };
        // A clock that was wrong must not hold it up.
        self.last > at || at - self.last >= every
    }
}

/// The files that are too many, oldest first. Only this machine's own, under any name it had:
/// NAME-MARK-settings-2026-12-31.json
fn too_many(names: &[String], mark: &str, keep: usize) -> Vec<String> {
    let own = format!("-{mark}-settings-");
    let day = |n: &str| -> Option<String> {
        let rest = n.strip_suffix(".json")?;
        let (start, day) = rest.split_at_checked(rest.len().checked_sub(10)?)?;
        let is_day = day.bytes().all(|c| c.is_ascii_digit() || c == b'-');
        (is_day && start.ends_with(&own)).then(|| day.to_owned())
    };
    let mut mine: Vec<String> = names.iter().filter(|n| day(n).is_some()).cloned().collect();
    mine.sort_by_key(|n| day(n));
    mine.truncate(mine.len().saturating_sub(keep));
    mine
}

fn save(app: &App, p: &Plan) -> Result<()> {
    let _one = lock(&app.autosave.one);
    let share = shares::find(app, &p.share).map_err(|f| anyhow!(f.1))?;
    let file = backup::sealed(app, &p.password).map_err(|f| anyhow!(f.1))?;
    let day = run(Command::new("date").arg("+%Y-%m-%d"))?;
    let name = p.file(&format!("{}{}.json", p.start(), day.trim()));
    let there = shares::mount(&share, true)?;
    there.write(&name, &file).with_context(|| {
        format!("the backup can't be written to {}. Check that this user may write there and that the folder exists", share.name())
    })?;
    // What can't be tidied up is no reason to call the backup failed.
    let names: Vec<String> = there
        .list(&p.folder)
        .unwrap_or_default()
        .into_iter()
        .map(|i| i.name)
        .collect();
    for old in too_many(&names, &p.mark, p.keep) {
        if let Err(e) = there.remove(&p.file(&old)) {
            eprintln!("halosd: {old}: {e:#}");
        }
    }
    Ok(())
}

/// Saves one when it is time. Called every five minutes.
pub fn look(app: &Shared) {
    let Ok(Some(p)) = app.web(|w| w.autosave.clone()) else {
        return;
    };
    let wait = lock(&app.autosave.failed).as_ref().map_or(0, |f| f.1);
    if p.due(now()) && now() >= wait {
        let _ = save_now(app, &p);
    }
}

fn save_now(app: &App, p: &Plan) -> Result<()> {
    let done = save(app, p);
    match &done {
        Ok(()) => {
            *lock(&app.autosave.failed) = None;
            let kept = app.change_web(|w| {
                if let Some(x) = &mut w.autosave {
                    x.last = now();
                }
                Ok(())
            });
            if let Err(f) = kept {
                eprintln!("halosd: {}", f.1);
            }
        }
        Err(e) => {
            eprintln!("halosd: settings backup: {e:#}");
            *lock(&app.autosave.failed) = Some((sentence(e), now() + AGAIN_S));
        }
    }
    done
}

/// Why backups fail, for the bell and by email.
pub fn problem(app: &App) -> Option<String> {
    app.web(|w| w.autosave.is_some()).ok().filter(|on| *on)?;
    lock(&app.autosave.failed).as_ref().map(|f| f.0.clone())
}

pub fn uses(app: &App, share: &str) -> bool {
    app.web(|w| w.autosave.as_ref().is_some_and(|p| p.share == share))
        .unwrap_or(false)
}

fn json(app: &App) -> Answer<Json<Value>> {
    let Some(p) = app.web(|w| w.autosave.clone())? else {
        return Ok(Json(json!({ "share": "" })));
    };
    let name = shares::find(app, &p.share).map_or(String::new(), |s| s.name());
    Ok(Json(json!({
        "share": p.share, "share_name": name, "folder": p.folder, "weekly": p.weekly, "keep": p.keep,
        "last": (p.last > 0).then_some(p.last), "error": problem(app).unwrap_or_default(),
    })))
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || json(&app)).await
}

/// Kept only once a first backup worked.
pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(mut p): Body<Plan>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let old = app.web(|w| w.autosave.clone())?;
        if p.password.is_empty()
            && let Some(o) = &old
        {
            p.password = o.password.clone();
        }
        if !p.tidy() {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Use at least 8 characters for the password.",
            );
        }
        p.mark = match &old {
            Some(o) => o.mark.clone(),
            None => random_hex(3)?,
        };
        p.last = now();
        if shares::find(&app, &p.share)?.kind == shares::Kind::Usb {
            return crate::app::refuse(
                axum::http::StatusCode::BAD_REQUEST,
                "Backups go to a share on another computer, not to a USB drive.",
            );
        }
        let put = |x: Option<Plan>| {
            app.change_web(|w| {
                w.autosave = x;
                Ok(())
            })
        };
        // First, so that the backup holds the plan too: restoring it must not turn backups off.
        put(Some(p.clone()))?;
        if let Err(e) = save(&app, &p) {
            put(old)?;
            return Err(bad(e));
        }
        *lock(&app.autosave.failed) = None;
        json(&app)
    })
    .await
}

pub async fn run_now(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let Some(p) = app.web(|w| w.autosave.clone())? else {
            return refuse(StatusCode::NOT_FOUND, "Automatic backups are off.");
        };
        save_now(&app, &p).map_err(bad)?;
        json(&app)
    })
    .await
}

pub async fn off(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    app.change_web(|w| {
        w.autosave = None;
        Ok(())
    })?;
    *lock(&app.autosave.failed) = None;
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_machine_s_oldest_files_go() {
        let names: Vec<String> = [
            "halos-aa-settings-2026-12-03.json",
            "halos-aa-settings-2026-12-01.json",
            "halos-aa-settings-2026-12-02.json",
            "halos-bb-settings-2026-11-01.json",
            "halos-aa-settings-2026-12-01.json.bak",
            "halos-aa-settings-my-own.json",
            "photo.jpg",
        ]
        .map(String::from)
        .into();
        let old = |keep| too_many(&names, "aa", keep);
        assert_eq!(old(2), ["halos-aa-settings-2026-12-01.json"]);
        assert!(old(3).is_empty() && old(9).is_empty());
    }

    #[test]
    fn it_comes_every_day_or_week() {
        let mut p: Plan =
            serde_json::from_value(json!({ "share": "x", "weekly": false, "keep": 7 })).unwrap();
        p.last = 10 * DAY_S;
        assert!(!p.due(10 * DAY_S + 100) && p.due(11 * DAY_S) && p.due(DAY_S));
        p.weekly = true;
        assert!(!p.due(11 * DAY_S) && p.due(17 * DAY_S));
    }
}
