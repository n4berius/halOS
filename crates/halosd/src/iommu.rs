//! The IOMMU keeps devices out of memory that isn't theirs. The NPU needs it, and the GPU reads
//! prompts faster without it. A change takes a restart of the machine.

use std::sync::Mutex;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::iommu::{self, Status};
use halos::update::{self, Job};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, bad, blocking, lock, now, refuse};
use crate::auth::Admin;
use crate::updates;

/// While developing: off now, off after the restart, and when that is.
#[derive(Default)]
pub struct Pretend(Mutex<(bool, bool, Option<u64>)>);

impl Pretend {
    pub fn restarted(&self) {
        let mut p = lock(&self.0);
        *p = (p.1, p.1, None);
    }
}

fn status(app: &App) -> Answer<Status> {
    if !app.env.dev() {
        return Ok(iommu::status()?);
    }
    if lock(&app.iommu.0).2.is_some_and(|at| at <= now()) {
        app.iommu.restarted();
    }
    let p = lock(&app.iommu.0);
    Ok(Status {
        off: p.0,
        off_next: p.1,
        can_change: !crate::live::is_live(app),
    })
}

fn restart_at(app: &App) -> Option<u64> {
    if app.env.dev() {
        return lock(&app.iommu.0).2;
    }
    updates::time_of(Job::Restart)
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let s = status(&app)?;
        Ok(Json(json!({
            "off": s.off, "off_next": s.off_next, "can_change": s.can_change, "restart_at": restart_at(&app),
        })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Wanted {
    off: bool,
    /// Unix seconds, to restart then. None: the machine isn't restarted here.
    at: Option<u64>,
}

/// For the next start. What the machine has now takes back a change that waits.
pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    crate::Body(w): crate::Body<Wanted>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let s = status(&app)?;
        if !s.can_change {
            return refuse(
                StatusCode::BAD_REQUEST,
                "This machine can't change its IOMMU from here.",
            );
        }
        if w.at.is_some_and(|at| at <= now()) {
            return refuse(StatusCode::BAD_REQUEST, "That time is in the past.");
        }
        let at = w.at.filter(|_| w.off != s.off);
        if app.env.dev() {
            *lock(&app.iommu.0) = (s.off, w.off, at);
        } else {
            iommu::set(w.off).map_err(bad)?;
            match at {
                Some(at) => update::schedule(Job::Restart, &updates::to_machine_time(at)?)?,
                None => update::cancel(Job::Restart)?,
            }
        }
        if w.off && !s.off {
            // There is no NPU after the restart, and an engine that asks for it wouldn't start.
            app.change_config(|c| {
                for choice in c.engines.values_mut() {
                    choice.npu_models.clear();
                }
            })?;
        }
        Ok(Json(json!({})))
    })
    .await
}
