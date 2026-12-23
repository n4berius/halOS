//! The switch for SSH.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::ssh;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, refuse};
use crate::auth::Admin;
use crate::{Body, Shared, live};

/// While developing there is no sshd: a file stands for it.
fn pretend(app: &App) -> std::path::PathBuf {
    app.env.secure.join("pretend-ssh")
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let on = if app.env.dev() {
            pretend(&app).exists()
        } else {
            ssh::is_on()
        };
        Ok(Json(
            json!({ "on": on, "can_change": !live::is_live(&app) }),
        ))
    })
    .await
}

#[derive(Deserialize)]
pub struct Wanted {
    on: bool,
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(w): Body<Wanted>,
) -> Answer<Json<Value>> {
    blocking(move || {
        // Anyone may be the admin then. With SSH they could erase drives without the display's code.
        if live::is_live(&app) {
            return refuse(
                StatusCode::BAD_REQUEST,
                "SSH can be turned on once halOS is installed.",
            );
        }
        if !app.env.dev() {
            ssh::set(w.on)?;
        } else if w.on {
            std::fs::write(pretend(&app), "").map_err(anyhow::Error::from)?;
        } else {
            let _ = std::fs::remove_file(pretend(&app));
        }
        Ok(Json(json!({})))
    })
    .await
}
