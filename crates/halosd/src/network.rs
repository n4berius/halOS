//! The machine's address. A new fixed one is kept only once a browser reached halOS there;
//! otherwise the old one comes back, so a mistake doesn't lock anyone out.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Context;
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use halos::network::{self, Settings};
use halos::system::random_hex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, refuse, sentence};
use crate::auth::Admin;
use crate::{Body, Shared};

/// How long halOS waits for a browser at the new address.
const TRY_S: u64 = 120;

#[derive(Default)]
pub struct Network {
    change: Mutex<Option<Change>>,
    /// Why the last change was taken back.
    error: Mutex<String>,
}

struct Change {
    code: String,
    /// The new address is in use, so a visit proves that it works.
    in_use: bool,
    kept: bool,
}

#[derive(Deserialize)]
pub struct Wanted {
    port: String,
    automatic: bool,
    #[serde(default)]
    address: String,
    #[serde(default)]
    gateway: String,
    #[serde(default)]
    dns: String,
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let ports: Vec<_> = network::ports()
            .unwrap_or_default()
            .iter()
            .filter_map(|p| network::look(p).ok())
            .collect();
        Ok(Json(json!({
            "ports": ports,
            "changing": lock(&app.network.change).is_some(),
            "error": *lock(&app.network.error),
        })))
    })
    .await
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(w): Body<Wanted>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let settings = if w.automatic {
            Settings::automatic()
        } else {
            Settings::fixed(w.address.trim(), w.gateway.trim(), w.dns.trim()).map_err(bad)?
        };
        if !network::ports()?.contains(&w.port) {
            return refuse(StatusCode::NOT_FOUND, "This machine has no such port.");
        }
        let code = random_hex(16)?;
        {
            let mut change = lock(&app.network.change);
            if change.is_some() {
                return refuse(StatusCode::CONFLICT, "The address is already changing.");
            }
            *change = Some(Change {
                code: code.clone(),
                in_use: false,
                kept: false,
            });
        }
        let before = match network::before(&w.port) {
            Ok(b) => b,
            Err(e) => {
                *lock(&app.network.change) = None;
                return Err(e.into());
            }
        };
        lock(&app.network.error).clear();
        std::thread::spawn(move || {
            // The answer to this request still goes out through the old address.
            std::thread::sleep(Duration::from_secs(1));
            if let Err(e) = change(&app, &w, &settings) {
                eprintln!("halosd: {}: {e:#}", w.port);
                let mut why = sentence(&e);
                if let Err(e) = before.put_back() {
                    eprintln!("halosd: {}: {e:#}", w.port);
                    why = format!("{why} The old settings didn't come back either: {e:#}.");
                }
                *lock(&app.network.error) = why;
            }
            *lock(&app.network.change) = None;
        });
        Ok(Json(json!({ "code": code })))
    })
    .await
}

fn change(app: &App, w: &Wanted, s: &Settings) -> anyhow::Result<()> {
    network::apply(&w.port, s).context("the network didn't take the new settings")?;
    if w.automatic {
        // The router answered. Nobody can know the address before that, so nobody can visit it.
        return Ok(());
    }
    if let Some(c) = lock(&app.network.change).as_mut() {
        c.in_use = true;
    }
    let wait = Duration::from_secs(if app.env.dev() { 8 } else { TRY_S });
    let from = Instant::now();
    while from.elapsed() < wait {
        if lock(&app.network.change).as_ref().is_some_and(|c| c.kept) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let address = w.address.trim().split('/').next().unwrap_or("");
    anyhow::bail!("no browser opened halOS at {address} in time")
}

/// Asked for at the new address. The code stands for the admin who made the change, because a
/// browser is signed in only at the old address.
pub async fn keep(State(app): State<Shared>, Path(code): Path<String>) -> Answer<Json<Value>> {
    match lock(&app.network.change).as_mut() {
        Some(c) if c.code == code && c.in_use => {
            c.kept = true;
            Ok(Json(json!({})))
        }
        Some(c) if c.code == code => refuse(StatusCode::CONFLICT, "The address isn't in use yet."),
        _ => refuse(StatusCode::NOT_FOUND, "No such change is waiting."),
    }
}
