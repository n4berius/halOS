//! More drives for models: what there is, what could be added, and where a new model goes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::drives;
use halos::model::{bytes_in, free_bytes};
use halos::system::{self, RUN, as_owner, random_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, refuse};
use crate::auth::{Admin, Someone, confirm_password};
use crate::{Body, Shared, models};

/// The drives for models that are mounted, by id.
fn mounted(app: &App) -> Vec<(String, PathBuf)> {
    if !app.env.dev() {
        return drives::mounted(&app.env.drives);
    }
    // Stand-ins: each folder is a drive.
    let mut all: Vec<(String, PathBuf)> = fs::read_dir(&app.env.drives)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .collect();
    all.sort();
    all
}

/// The most room a new model can have on one drive.
pub fn room(app: &App, first: u64) -> u64 {
    mounted(app)
        .iter()
        .filter_map(|(_, at)| free_bytes(at).ok())
        .fold(first, u64::max)
}

/// Where a model that isn't here yet goes: the drive with the most room. None: the first one.
pub fn roomiest(app: &App) -> Option<PathBuf> {
    let first = free_bytes(&app.env.models).unwrap_or(0);
    mounted(app)
        .into_iter()
        .filter_map(|(_, at)| Some((free_bytes(&at).ok()?, at)))
        .filter(|(free, _)| *free >= first)
        .max_by_key(|(free, _)| *free)
        .map(|(_, at)| at)
}

/// Deletes a model's folder, also one that is on another drive.
pub fn delete(app: &App, dir: &Path) -> std::io::Result<()> {
    as_owner(&app.env.models, || drives::delete(dir, &app.env.drives))
}

/// The models whose drive isn't here, by the names of their folders.
pub fn missing(app: &App) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(&app.env.models)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| drives::is_missing(&e.path()))
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    all.sort();
    all
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Spare {
    /// Such as "nvme1n1".
    name: String,
    model: String,
    bytes: u64,
    /// "nothing", "data", "halos" or "models".
    has: String,
}

fn spare(app: &App) -> Result<Vec<Spare>> {
    if app.env.dev() {
        return Ok(if mounted(app).is_empty() {
            vec![Spare {
                name: "nvme1n1".into(),
                model: "Pretend second SSD".into(),
                bytes: 2_000_398_934_016,
                has: "data".into(),
            }]
        } else {
            vec![]
        });
    }
    if crate::live::is_live(app) {
        return Ok(vec![]);
    }
    let out = Path::new(RUN).join("spare.json");
    system::run(
        Command::new("/usr/libexec/halos/plan")
            .arg("spare")
            .arg(&out),
    )?;
    Ok(serde_json::from_str(&fs::read_to_string(&out)?)?)
}

fn list(app: &App) -> Result<Value> {
    let drives: Vec<Value> = mounted(app)
        .into_iter()
        .map(|(id, at)| {
            let (total, free) = models::space(&at);
            let lsblk = |what: &str, device: &Path| {
                let mut cmd = Command::new("lsblk");
                let out = system::run(cmd.args(["-ndo", what]).arg(device)).ok()?;
                Some(out.trim().to_owned()).filter(|o| !o.is_empty())
            };
            let name = drives::device(&id)
                .and_then(|part| lsblk("PKNAME", &part))
                .and_then(|disk| lsblk("MODEL", &Path::new("/dev").join(disk)));
            json!({ "id": id, "name": name, "total": total, "free": free, "models": bytes_in(&at) })
        })
        .collect();
    Ok(json!({ "drives": drives, "spare": spare(app)? }))
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || list(&app).map(Json).map_err(bad)).await
}

/// Erases a drive that nothing uses, and makes it one for models.
fn add(app: &App, disk: &str) -> Result<()> {
    let offered = spare(app)?;
    ensure!(
        offered.iter().any(|d| d.name == disk),
        "that drive is gone, or is in use"
    );
    let id = random_hex(4)?;
    if app.env.dev() {
        fs::create_dir_all(app.env.drives.join(id))?;
        return Ok(());
    }
    let answers = Path::new(RUN).join("drive-answers");
    let text = format!("disk={disk}\nerase=yes\nid={id}\n");
    system::write_file(&answers, text.as_bytes(), 0o600)?;
    system::run(
        Command::new("/usr/libexec/halos/plan")
            .arg("extra")
            .arg(Path::new(RUN).join("drive-made"))
            .env("HALOS_ANSWERS", &answers),
    )?;
    drives::mount_all(&app.env.models)
        .context("the drive was prepared, but halOS can't use it yet. Restart the machine")
}

#[derive(Deserialize)]
pub struct Add {
    disk: String,
    /// Of whoever asks, since everything on the drive is erased.
    password: String,
}

pub async fn post(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Body(b): Body<Add>,
) -> Answer<Json<Value>> {
    if b.password.is_empty() {
        return refuse(
            StatusCode::BAD_REQUEST,
            "Type your password to erase the drive.",
        );
    }
    confirm_password(&app, &me.name, b.password).await?;
    blocking(move || {
        let _one = lock(&app.drives);
        add(&app, &b.disk).map_err(bad)?;
        list(&app).map(Json).map_err(bad)
    })
    .await
}
