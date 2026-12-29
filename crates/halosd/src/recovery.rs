//! The recovery key: opens the settings when this machine's TPM can't, for example after the drive
//! moved to another machine. halOS shows it once and never stores it.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::vault;
use serde_json::{Value, json};

use crate::app::{Answer, App, blocking, lock, refuse};
use crate::auth::{Admin, Someone, confirm_password};
use crate::{Body, Shared};

#[derive(Default)]
pub struct Recovery {
    /// Whether there is one, and when halOS looked.
    made: Mutex<Option<(Instant, bool)>>,
    /// Two at once could remove each other's key.
    making: Mutex<()>,
}

/// Not while everything is in memory, after a start from the network.
fn encrypted(app: &App) -> bool {
    !matches!(vault::state(), vault::State::Missing) && !crate::live::in_memory(app)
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

/// Only where halOS knows that there is no key yet does a new one end nothing. When it can't
/// tell, there may be one.
fn needs_password(made: Option<bool>, encrypted: bool) -> bool {
    match made {
        Some(yes) => yes,
        None => encrypted,
    }
}

#[derive(serde::Deserialize)]
pub struct Make {
    #[serde(default)]
    password: String,
}

/// A new key ends the one somebody saved, so it takes the password of whoever asks. The first one
/// ends nothing.
pub async fn make(
    State(app): State<Shared>,
    _: Admin,
    Someone(me): Someone,
    Body(b): Body<Make>,
) -> Answer<Json<Value>> {
    let a = app.clone();
    let before = blocking(move || Ok((made(&a), a.env.dev() || encrypted(&a)))).await?;
    let confirmed = needs_password(before.0, before.1);
    if confirmed {
        if b.password.is_empty() {
            return refuse(
                StatusCode::FORBIDDEN,
                "Type your password to replace the recovery key.",
            );
        }
        confirm_password(&app, &me.name, b.password).await?;
    }
    blocking(move || {
        let _one = lock(&app.recovery.making);
        // Somebody else made one meanwhile: theirs isn't ended without the password either.
        if !confirmed && needs_password(made(&app), true) {
            return refuse(
                StatusCode::FORBIDDEN,
                "Type your password to replace the recovery key.",
            );
        }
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

#[cfg(test)]
mod tests {
    use super::needs_password;

    #[test]
    fn a_key_that_may_be_there_takes_the_password() {
        assert!(needs_password(Some(true), true));
        assert!(!needs_password(Some(false), true));
        // halOS couldn't read whether there is one.
        assert!(needs_password(None, true));
        // Nothing is encrypted: there is no key to end, and the request is refused for that.
        assert!(!needs_password(None, false));
    }
}
