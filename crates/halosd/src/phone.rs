//! Sends the alerts to phones, through the ntfy app (https://ntfy.sh).
//!
//! The text passes through a server that isn't this machine, so only a headline goes: never the
//! alert's own text, and nobody's name. Nothing can be answered from the phone.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking};
use crate::auth::Admin;
use crate::outbox::{self, Outbox};
use crate::{Body, Shared, machine};

const NTFY: &str = "https://ntfy.sh";

/// Which alerts go to the phone.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Kinds {
    updates: bool,
    drives: bool,
    requests: bool,
    other: bool,
}

impl Default for Kinds {
    fn default() -> Kinds {
        Kinds {
            updates: true,
            drives: true,
            requests: true,
            other: true,
        }
    }
}

impl Kinds {
    pub fn wants(self, id: &str) -> bool {
        let starts = |all: &[&str]| all.iter().any(|p| id.starts_with(p));
        if starts(&["update-", "model-"]) {
            self.updates
        } else if starts(&["drive-", "hot-", "disk-"]) {
            self.drives
        } else if starts(&["more-"]) {
            self.requests
        } else {
            self.other
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    server: String,
    /// Whoever knows it can read the alerts, so it is long and random.
    topic: String,
    #[serde(default)]
    kinds: Kinds,
}

#[derive(Default)]
pub struct Phone {
    outbox: Outbox,
}

/// The server's address as it is used: nothing but the protocol, the name and the port.
fn server(typed: &str) -> Result<String> {
    let s = typed.trim();
    let s = s.strip_suffix('/').unwrap_or(s);
    if s.is_empty() {
        return Ok(NTFY.into());
    }
    let s = if s.contains("://") {
        s.to_owned()
    } else {
        format!("https://{s}")
    };
    let host = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or("");
    let fits = |c: char| c.is_ascii_alphanumeric() || ".-:[]".contains(c);
    ensure!(
        !host.is_empty() && host.chars().all(fits),
        "type the address of the ntfy server, such as https://ntfy.example.org"
    );
    Ok(s)
}

/// What the Android app opens to subscribe.
fn link(s: &Settings) -> String {
    let (plain, host) = match s.server.strip_prefix("http://") {
        Some(host) => ("&secure=false", host),
        None => ("", s.server.trim_start_matches("https://")),
    };
    format!("ntfy://{host}/{}?display=halOS{plain}", s.topic)
}

/// Where a tap on the alert goes.
fn open(app: &App) -> Option<String> {
    crate::https::url(app).or_else(|| {
        let mut all = halos::menu::addresses().into_iter();
        all.next().map(|a| format!("http://{a}"))
    })
}

/// Posts JSON. The status and the answer.
pub fn post(url: &str, body: &Value) -> Result<(u16, String), ureq::Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        // A redirect would turn the message into a plain visit, which looks like it worked.
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build()
        .into();
    let mut answer = agent
        .post(url)
        .header("Content-Type", "application/json")
        .send(body.to_string())?;
    let text = answer.body_mut().read_to_string().unwrap_or_default();
    Ok((answer.status().as_u16(), text))
}

fn send(app: &App, s: &Settings, title: &str, message: &str, urgent: bool) -> Result<()> {
    let mut body = json!({
        "topic": s.topic, "title": title, "message": message,
        "priority": if urgent { 4 } else { 3 },
    });
    if let Some(url) = open(app) {
        body["click"] = json!(url);
    }
    let (status, text) =
        post(&s.server, &body).map_err(|e| anyhow!("{} can't be reached: {e}", s.server))?;
    match status {
        200 => {}
        401 | 403 => bail!("{} wants a sign-in, which halOS can't give", s.server),
        429 => bail!("{} has had too many messages from here today", s.server),
        code => bail!("{} didn't take the alert (error {code})", s.server),
    }
    let said: Value = serde_json::from_str(&text).unwrap_or_default();
    said["id"]
        .as_str()
        .with_context(|| format!("{} doesn't answer like an ntfy server", s.server))?;
    Ok(())
}

/// The headline of an alert, as it may leave the machine.
pub fn headline(alert: &Value) -> &str {
    let id = outbox::id(alert);
    if id.starts_with("more-") {
        "Someone asks for more tokens"
    } else if id.starts_with("model-") {
        "A model has a newer version"
    } else {
        alert["title"].as_str().unwrap_or("")
    }
}

/// Sends what is new. Called every minute.
pub fn look(app: &Shared) {
    let Ok((Some(settings), sent)) = app.web(|w| (w.phone.clone(), w.phoned.clone())) else {
        return;
    };
    let alerts = machine::alerts(app);
    let Some(new) = app.phone.outbox.due(&alerts, &sent) else {
        return;
    };
    let wanted: Vec<&Value> = new
        .iter()
        .copied()
        // Of no use on the phone.
        .filter(|a| !outbox::id(a).starts_with("phone-"))
        .filter(|a| settings.kinds.wants(outbox::id(a)))
        .collect();
    if !wanted.is_empty() {
        let text: Vec<&str> = wanted.iter().map(|a| headline(a)).collect();
        let urgent = wanted.iter().any(|a| a["level"] == "error");
        let title = format!("halOS on {}", machine::hostname());
        if let Err(e) = send(app, &settings, &title, &text.join("\n"), urgent) {
            eprintln!("halosd: no alert to the phone: {e:#}");
            app.phone.outbox.failed(&e, app.env.dev());
            return;
        }
        app.phone.outbox.worked();
    }
    // Also those of a kind that is off, so that turning it on doesn't send old news.
    let noted = app.change_web(|w| {
        Outbox::remember(&mut w.phoned, &alerts, &new);
        Ok(())
    });
    crate::app::logged("noting which alerts were sent", noted);
}

/// Why alerts don't reach the phone.
pub fn problem(app: &App) -> Option<String> {
    app.phone.outbox.problem()
}

// ---- Routes ------------------------------------------------------------------------------------------

fn show(app: &App) -> Answer<Value> {
    let Some(s) = app.web(|w| w.phone.clone())? else {
        return Ok(json!({ "setup": null, "error": "" }));
    };
    let link = link(&s);
    let picture = qrcode::QrCode::new(&link)
        .map_err(|e| bad(anyhow!("the QR code can't be drawn: {e}")))?
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(200, 200)
        .build();
    let server = if s.server == NTFY { "" } else { &s.server };
    Ok(json!({
        "setup": { "server": server, "topic": s.topic, "kinds": s.kinds, "link": link, "picture": picture },
        "error": problem(app).unwrap_or_default(),
    }))
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(show(&app)?))).await
}

#[derive(Deserialize)]
pub struct Wanted {
    #[serde(default)]
    server: String,
    #[serde(default)]
    kinds: Kinds,
}

/// Turns it on, or changes it. The topic stays until it is turned off.
pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(wanted): Body<Wanted>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let server = server(&wanted.server).map_err(bad)?;
        let topic = format!("halos-{}", halos::system::random_hex(10)?);
        let there = outbox::known(&machine::alerts(&app));
        app.change_web(|w| {
            match &mut w.phone {
                Some(s) => (s.server, s.kinds) = (server, wanted.kinds),
                None => {
                    w.phone = Some(Settings {
                        server,
                        topic,
                        kinds: wanted.kinds,
                    });
                    w.phoned = there;
                }
            }
            Ok(())
        })?;
        app.phone.outbox.reset();
        Ok(Json(show(&app)?))
    })
    .await
}

pub async fn send_test(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let s = app
            .web(|w| w.phone.clone())?
            .context("alerts to the phone aren't set up")
            .map_err(bad)?;
        let title = format!("halOS on {}", machine::hostname());
        send(
            &app,
            &s,
            &title,
            "Alerts from halOS reach this phone.",
            false,
        )
        .map_err(bad)?;
        app.phone.outbox.reset();
        Ok(Json(json!({})))
    })
    .await
}

pub async fn off(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    app.change_web(|w| {
        w.phone = None;
        w.phoned.clear();
        Ok(())
    })?;
    app.phone.outbox.reset();
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_server_address_is_taken() {
        assert_eq!(server("").unwrap(), NTFY);
        assert_eq!(
            server(" ntfy.example.org/ ").unwrap(),
            "https://ntfy.example.org"
        );
        assert_eq!(
            server("http://192.168.1.5:8080").unwrap(),
            "http://192.168.1.5:8080"
        );
        for wrong in [
            "ftp://x",
            "https://",
            "https://me@x",
            "https://x/topic",
            "a b",
        ] {
            assert!(server(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn each_alert_has_one_kind() {
        let off = |change: fn(&mut Kinds)| {
            let mut k = Kinds::default();
            change(&mut k);
            k
        };
        assert!(!off(|k| k.updates = false).wants("update-halos-1.0.0"));
        assert!(!off(|k| k.drives = false).wants("disk-low"));
        assert!(!off(|k| k.requests = false).wants("more-user:a-1"));
        assert!(!off(|k| k.other = false).wants("engine-halogen-ab"));
        assert!(off(|k| k.other = false).wants("hot-1"));
    }

    #[test]
    fn names_stay_on_the_machine() {
        let ask = json!({ "id": "more-user:ana-1", "title": "ana asks for more" });
        assert_eq!(headline(&ask), "Someone asks for more tokens");
    }
}
