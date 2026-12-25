//! The machine's network. A change is kept only once an admin reached halOS with it and said so;
//! otherwise the old settings come back, so a mistake doesn't lock anyone out.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::StatusCode;
use halos::network::{self, Change, Mode, Settings};
use halos::system::random_hex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, refuse, sentence};
use crate::auth::Admin;
use crate::visitor::Visitor;
use crate::{Body, Shared};

/// How long halOS waits for someone to keep a change.
const TRY_S: u64 = 120;

#[derive(Default)]
pub struct Network {
    /// A change is being put in use, or waits to be kept.
    busy: Mutex<bool>,
    /// When the waiting change goes back.
    until: Mutex<Option<Instant>>,
    /// Why the last change was taken back.
    error: Mutex<String>,
}

#[derive(Deserialize)]
pub struct Wanted {
    automatic: bool,
    #[serde(default)]
    address: String,
    #[serde(default)]
    gateway: String,
    #[serde(default)]
    dns: String,
}

impl Wanted {
    fn settings(&self) -> Result<Settings, anyhow::Error> {
        if self.automatic {
            return Ok(Settings::automatic());
        }
        Settings::fixed(self.address.trim(), self.gateway.trim(), self.dns.trim())
    }
}

#[derive(Deserialize)]
pub struct Address {
    device: String,
    #[serde(flatten)]
    wanted: Wanted,
}

#[derive(Deserialize)]
pub struct Combine {
    ports: Vec<String>,
    mode: Mode,
    #[serde(flatten)]
    wanted: Wanted,
}

#[derive(Deserialize)]
pub struct Name {
    name: String,
}

/// The machine stays at its address, so nothing has to be taken back.
pub async fn rename(_: Admin, Body(w): Body<Name>) -> Answer<Json<Value>> {
    blocking(move || {
        let name = w.name.trim().to_lowercase();
        network::check_name(&name).map_err(bad)?;
        network::set_name(&name)?;
        Ok(Json(json!({ "name": name })))
    })
    .await
}

#[derive(Deserialize)]
pub struct Split {
    bond: String,
}

/// The port or bond that has this address of the machine.
fn device_with(all: &network::Overview, address: Ipv4Addr) -> Option<String> {
    let has = |a: &network::Address| {
        a.address.split('/').next().and_then(|a| a.parse().ok()) == Some(address)
    };
    let bond = all.bonds.iter().find(|b| has(&b.ip)).map(|b| &b.name);
    let port = all.ports.iter().find(|p| has(&p.ip)).map(|p| &p.name);
    bond.or(port).cloned()
}

fn v4(address: Option<IpAddr>) -> Option<Ipv4Addr> {
    match address?.to_canonical() {
        IpAddr::V4(a) => Some(a),
        IpAddr::V6(_) => None,
    }
}

pub async fn get(
    State(app): State<Shared>,
    admin: Admin,
    ConnectInfo(visitor): ConnectInfo<Visitor>,
) -> Answer<Json<Value>> {
    let _ = admin;
    blocking(move || {
        let all = network::overview().unwrap_or_default();
        let via = v4(visitor.at).and_then(|a| device_with(&all, a));
        let pending = network::pending().map(|p| {
            let left = lock(&app.network.until)
                .map(|u| u.saturating_duration_since(Instant::now()).as_secs());
            json!({ "code": p.code, "ready": p.ready, "seconds_left": left })
        });
        Ok(Json(json!({
            "ports": all.ports,
            "bonds": all.bonds,
            "via": via,
            "linked": crate::pool::linked(&app),
            "hostname": network::hostname(),
            "live": app.env.fake_live || halos::live::is_live(),
            "name": network::local_name(),
            "changing": *lock(&app.network.busy) || pending.is_some(),
            "pending": pending,
            "error": *lock(&app.network.error),
        })))
    })
    .await
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(w): Body<Address>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let settings = w.wanted.settings().map_err(bad)?;
        let all = network::overview()?;
        let port = all.ports.iter().find(|p| p.name == w.device);
        if port.is_none() && !all.bonds.iter().any(|b| b.name == w.device) {
            return refuse(StatusCode::NOT_FOUND, "This machine has no such port.");
        }
        if let Some(b) = port.and_then(|p| p.bond.as_ref()) {
            return refuse(
                StatusCode::CONFLICT,
                format!("That port is part of {b}, which has the address."),
            );
        }
        start(
            app,
            Change::Address {
                device: w.device,
                settings,
            },
        )
    })
    .await
}

pub async fn combine(
    State(app): State<Shared>,
    _: Admin,
    ConnectInfo(visitor): ConnectInfo<Visitor>,
    Body(w): Body<Combine>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let settings = w.wanted.settings().map_err(bad)?;
        let all = network::overview()?;
        let mut ports = w.ports.clone();
        ports.sort();
        ports.dedup();
        if ports.len() < 2 {
            return refuse(StatusCode::BAD_REQUEST, "Choose two ports or more.");
        }
        let chosen: Vec<_> = all
            .ports
            .iter()
            .filter(|p| ports.contains(&p.name))
            .collect();
        if chosen.len() != ports.len() {
            return refuse(StatusCode::NOT_FOUND, "This machine has no such port.");
        }
        if chosen.iter().any(|p| p.bond.is_some()) {
            return refuse(StatusCode::CONFLICT, "One of them is combined already.");
        }
        if !chosen.iter().any(|p| p.cable) {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Plug a cable into at least one of these ports first.",
            );
        }
        let like = v4(visitor.at).and_then(|a| device_with(&all, a));
        start(
            app,
            Change::Combine {
                ports,
                mode: w.mode,
                settings,
                like,
            },
        )
    })
    .await
}

pub async fn split(
    State(app): State<Shared>,
    _: Admin,
    Body(w): Body<Split>,
) -> Answer<Json<Value>> {
    blocking(move || {
        if !network::overview()?.bonds.iter().any(|b| b.name == w.bond) {
            return refuse(StatusCode::NOT_FOUND, "This machine has no such bond.");
        }
        start(app, Change::Split { bond: w.bond })
    })
    .await
}

fn start(app: Shared, change: Change) -> Answer<Json<Value>> {
    let code = random_hex(16)?;
    {
        let mut busy = lock(&app.network.busy);
        if *busy || network::pending().is_some() {
            return refuse(StatusCode::CONFLICT, "The network is already changing.");
        }
        *busy = true;
    }
    lock(&app.network.error).clear();
    let theirs = code.clone();
    std::thread::spawn(move || {
        // The answer to this request still goes out over the old settings.
        std::thread::sleep(Duration::from_secs(1));
        if let Err(why) = try_out(&app, &change, &theirs) {
            eprintln!("halosd: network: {why}");
            *lock(&app.network.error) = why;
        }
        *lock(&app.network.until) = None;
        *lock(&app.network.busy) = false;
    });
    Ok(Json(json!({ "code": code })))
}

/// Puts the change in use and waits until someone keeps it or goes back, here or at the display.
fn try_out(app: &App, change: &Change, code: &str) -> Result<(), String> {
    network::begin(change, code)
        .map_err(|e| sentence(&e.context("the network didn't take the new settings")))?;
    let wait = Duration::from_secs(if app.env.dev() { 8 } else { TRY_S });
    let until = Instant::now() + wait;
    *lock(&app.network.until) = Some(until);
    while network::pending().is_some_and(|p| p.code == code) {
        if Instant::now() >= until {
            match network::undo(code) {
                Ok(true) => return Err("Nobody kept the new settings in time.".into()),
                // Kept or taken back just now.
                Ok(false) => break,
                Err(e) => return Err(sentence(&e)),
            }
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}

/// A change that was waiting when this service stopped goes back: nobody counts its time.
pub fn at_start(app: &App) {
    let Some(p) = network::pending() else {
        return;
    };
    *lock(&app.network.error) = match network::undo(&p.code) {
        Ok(_) => "halOS restarted before anyone kept the new settings.".into(),
        Err(e) => sentence(&e),
    };
}

/// Asked for with the new settings in use. The code stands for the admin who made the change,
/// because a browser at a new address isn't signed in.
pub async fn keep(Path(code): Path<String>) -> Answer<Json<Value>> {
    blocking(
        move || match network::pending().filter(|p| p.code == code) {
            Some(p) if !p.ready => {
                refuse(StatusCode::CONFLICT, "The new settings aren't in use yet.")
            }
            Some(_) if network::keep(&code)? => Ok(Json(json!({}))),
            _ => refuse(StatusCode::NOT_FOUND, "No such change is waiting."),
        },
    )
    .await
}

pub async fn undo(_: Admin) -> Answer<Json<Value>> {
    blocking(move || match network::pending() {
        Some(p) if p.ready && network::undo(&p.code)? => Ok(Json(json!({}))),
        _ => refuse(StatusCode::NOT_FOUND, "No change is waiting."),
    })
    .await
}
