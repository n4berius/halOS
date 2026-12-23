//! The recovery key: opens the settings when this machine's TPM can't, for example after the drive
//! moved to another machine. halOS shows it once and never stores it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::vault;
use serde_json::{Value, json};

use crate::Shared;
use crate::app::{Answer, App, blocking, lock, refuse};
use crate::auth::Admin;

#[derive(Default)]
pub struct Recovery {
    /// Whether there is one, and when halOS looked.
    made: Mutex<Option<(Instant, bool)>>,
    /// Two at once could remove each other's key.
    making: Mutex<()>,
}

/// Not while everything is in memory, after a start from the network.
fn encrypted(app: &App) -> bool {
    std::path::Path::new(vault::DEVICE).exists() && !crate::live::in_memory(app)
}

/// None where there are no encrypted settings, or when halOS can't tell.
pub fn made(app: &App) -> Option<bool> {
    if app.env.fake_live {
        return None;
    }
    let mut made = lock(&app.recovery.made);
    if let Some((at, yes)) = *made
        && (app.env.dev() || at.elapsed() < Duration::from_secs(600))
    {
        return Some(yes);
    }
    let yes = if app.env.dev() {
        false
    } else if !encrypted(app) {
        return None;
    } else {
        match vault::has_recovery_key() {
            Ok(yes) => yes,
            Err(e) => {
                eprintln!("halosd: {e:#}");
                return None;
            }
        }
    };
    *made = Some((Instant::now(), yes));
    Some(yes)
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(json!({ "made": made(&app) })))).await
}

pub async fn make(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let _one = lock(&app.recovery.making);
        let key = if app.env.dev() {
            ["cbdefghi"; 8].join("-")
        } else if !encrypted(&app) {
            return refuse(
                StatusCode::BAD_REQUEST,
                "This machine has no encrypted settings, so it needs no recovery key.",
            );
        } else {
            vault::new_recovery_key()?
        };
        *lock(&app.recovery.made) = Some((Instant::now(), true));
        Ok(Json(json!({ "key": key })))
    })
    .await
}
