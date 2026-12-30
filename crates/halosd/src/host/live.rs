//! halOS started without being installed, from the network or a USB drive: whether settings survive
//! a restart, and moving them or halOS itself onto a drive.

use std::sync::Mutex;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::live::{self, Content, Disk, Job, JobState, Request, Status};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, bad, blocking, lock, now, refuse};
use crate::auth::Admin;

/// While developing: what is pretended to run and since when, and the drive in use.
#[derive(Default)]
pub struct Pretend {
    /// Not pretended: wrong codes since the start or the last right one.
    wrong_codes: Mutex<u32>,
    job: Mutex<Option<(String, u64)>>,
    disk: Mutex<Option<String>>,
}

pub fn is_live(app: &App) -> bool {
    app.env.fake_live || (!app.env.dev() && live::is_live())
}

pub fn in_memory(app: &App) -> bool {
    is_live(app) && status(app).in_memory
}

fn status(app: &App) -> Status {
    if !app.env.dev() {
        return live::status();
    }
    let disk = lock(&app.live.disk).clone();
    Status {
        live: true,
        in_memory: disk.is_none(),
        disk,
    }
}

fn job(app: &App) -> Job {
    if !app.env.dev() {
        return live::job();
    }
    let Some((what, since)) = lock(&app.live.job).clone() else {
        return Job {
            state: JobState::None,
            what: None,
            log: vec![],
        };
    };
    let done = now() >= since + 3;
    Job {
        state: if done {
            JobState::Done
        } else {
            JobState::Running
        },
        what: Some(what),
        log: vec!["Preparing the drive.".into()],
    }
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        if !is_live(&app) {
            return Ok(Json(json!({ "live": false })));
        }
        let s = status(&app);
        let install = app.env.fake_install || (!app.env.dev() && live::wants_install());
        Ok(Json(json!({
            "live": true, "install": install, "in_memory": s.in_memory, "disk": s.disk, "job": job(&app),
        })))
    })
    .await
}

pub async fn disks(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        only_live(&app)?;
        let disks = if app.env.dev() {
            let disk = |name: &str, model: &str, bytes, has| Disk {
                name: name.into(),
                model: model.into(),
                bytes,
                has,
            };
            vec![
                disk("nvme0n1", "Pretend SSD", 2_000_398_934_016, Content::Data),
                disk("nvme1n1", "Older SSD", 1_000_204_886_016, Content::Halos),
            ]
        } else {
            live::disks()?
        };
        Ok(Json(json!({ "disks": disks })))
    })
    .await
}

fn only_live(app: &App) -> Answer<()> {
    if is_live(app) {
        return Ok(());
    }
    refuse(
        StatusCode::BAD_REQUEST,
        "halOS is installed on this machine already.",
    )
}

/// Six digits, as a restart starts this count and the code anew.
const MOST_WRONG: u32 = 10;

fn check_code(app: &App, typed: &str) -> Answer<()> {
    let right = if app.env.dev() {
        Some("123456".to_owned())
    } else {
        live::erase_code()
    };
    let mut wrong = lock(&app.live.wrong_codes);
    if *wrong >= MOST_WRONG {
        return refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many wrong codes. Use the menu on the machine's display, or restart the machine.",
        );
    }
    if right.is_some_and(|r| r == typed.trim()) {
        *wrong = 0;
        return Ok(());
    }
    *wrong += 1;
    refuse(
        StatusCode::FORBIDDEN,
        "That isn't the code on the machine's display.",
    )
}

#[derive(Deserialize)]
pub struct Begin {
    /// "keep": models and settings on a drive. "install": halOS too.
    what: String,
    /// From the machine's display. For every install, and for erasing.
    #[serde(default)]
    code: String,
    #[serde(flatten)]
    request: Request,
}

pub async fn begin(
    State(app): State<Shared>,
    _: Admin,
    crate::Body(b): crate::Body<Begin>,
) -> Answer<Json<Value>> {
    blocking(move || {
        only_live(&app)?;
        let install = match b.what.as_str() {
            "install" => true,
            "keep" => false,
            _ => {
                return refuse(
                    StatusCode::BAD_REQUEST,
                    "Choose to keep the settings or to install halOS.",
                );
            }
        };
        if b.request.keep == b.request.erase {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Say whether to keep or to erase what is on the drive.",
            );
        }
        // An install writes halOS's own partitions anew, also when the models and settings stay.
        if install || b.request.erase {
            check_code(&app, &b.code)?;
        }
        if app.env.dev() {
            if job(&app).state == JobState::Running {
                return refuse(StatusCode::BAD_REQUEST, "One is running already.");
            }
            *lock(&app.live.job) = Some((b.what, now()));
            if !install {
                *lock(&app.live.disk) = Some(b.request.disk);
            }
        } else if install {
            live::begin_install(&b.request).map_err(bad)?;
        } else {
            live::begin_keep(&b.request).map_err(bad)?;
        }
        Ok(Json(json!({})))
    })
    .await
}
