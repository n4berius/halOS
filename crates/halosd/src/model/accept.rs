//! The warning before a model whose refusals were removed: somebody has to accept it, once for each
//! repository. A start by itself, such as after a restart of the machine, never waits for it.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::engine::Model;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, now, refuse};
use crate::auth::{Admin, Someone};
use crate::{Body, Shared};

#[derive(Clone, Serialize, Deserialize)]
pub struct Accepted {
    pub by: String,
    pub at: u64,
}

pub fn accepted(app: &App, repo: &str) -> Answer<Option<Accepted>> {
    app.web(|w| w.accepted.get(&repo.to_lowercase()).cloned())
}

pub fn needed(app: &App, repo: &str) -> Answer<()> {
    if accepted(app, repo)?.is_some() {
        return Ok(());
    }
    refuse(
        StatusCode::PRECONDITION_REQUIRED,
        "This model has had its refusals removed. Accept the warning about it first.",
    )
}

/// The same model under another name, such as one from a share that couldn't be traced back.
pub fn carry(app: &App, from: &str, to: &str) -> Answer<()> {
    if let Some(a) = accepted(app, from)? {
        app.change_web(|w| {
            w.accepted.entry(to.to_lowercase()).or_insert(a);
            Ok(())
        })?;
    }
    Ok(())
}

/// What the terms of a repository are accepted under.
pub fn terms_key(repo: &str) -> String {
    format!("terms:{repo}")
}

pub fn check(app: &App, m: &Model) -> Answer<()> {
    if (crate::sounds::has_terms(&m.repo) || crate::mesh::has_terms(&m.repo))
        && accepted(app, &terms_key(&m.repo))?.is_none()
    {
        return refuse(
            StatusCode::PRECONDITION_REQUIRED,
            "Its maker has terms of use. Read and accept them first.",
        );
    }
    if m.refusals_removed() {
        needed(app, &m.repo)?;
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct Accept {
    repo: String,
}

pub async fn accept(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Body(b): Body<Accept>,
) -> Answer<Json<Value>> {
    blocking(move || {
        if b.repo.is_empty() || b.repo.len() > 300 {
            return refuse(StatusCode::BAD_REQUEST, "Say which model.");
        }
        app.change_web(|w| {
            let (by, at) = (me.name, now());
            w.accepted
                .insert(b.repo.to_lowercase(), Accepted { by, at });
            Ok(Json(json!({})))
        })
    })
    .await
}
