//! Sends the alerts to an address of the admin's choice, as JSON.
//!
//! It takes the same headlines as the phone, since the other end is often a chat service.

use anyhow::{Context, Result, anyhow, ensure};
use axum::Json;
use axum::extract::State;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking};
use crate::auth::Admin;
use crate::outbox::{self, Outbox};
use crate::phone::{Kinds, headline, post};
use crate::{Body, Shared, machine};

#[derive(Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Often holds a token, so the page never gets it back.
    url: String,
    #[serde(default)]
    kinds: Kinds,
}

#[derive(Default)]
pub struct Webhook {
    outbox: Outbox,
}

fn address(typed: &str) -> Result<reqwest::Url> {
    let wrong = "type the whole address of the webhook, such as https://example.org/hook";
    let url = reqwest::Url::parse(typed.trim()).context(wrong)?;
    ensure!(
        matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
        wrong
    );
    Ok(url)
}

/// What is sent. `text` is what Slack and Mattermost show, `content` what Discord shows.
fn body(machine: &str, alerts: &[Value]) -> Value {
    let lines: Vec<&str> = alerts.iter().map(headline).collect();
    let text = format!("halOS on {machine}\n{}", lines.join("\n"));
    let each: Vec<Value> = alerts
        .iter()
        .map(|a| json!({ "title": headline(a), "level": a["level"] }))
        .collect();
    json!({ "source": "halOS", "machine": machine, "alerts": each, "text": text, "content": text })
}

fn send(s: &Settings, body: &Value) -> Result<()> {
    let url = address(&s.url)?;
    // The errors name the server only: the rest of the address is as good as a password.
    let name = url.host_str().unwrap_or_default().to_owned();
    let (status, _) = post(url.as_str(), body).map_err(|_| anyhow!("{name} can't be reached"))?;
    ensure!(
        (200..300).contains(&status),
        "{name} didn't take the alert (error {status})"
    );
    Ok(())
}

/// Sends what is new. Called every minute.
pub fn look(app: &Shared) {
    let Ok((Some(settings), sent)) = app.web(|w| (w.hook.clone(), w.hooked.clone())) else {
        return;
    };
    let alerts = machine::alerts(app);
    let Some(new) = app.webhook.outbox.due(&alerts, &sent) else {
        return;
    };
    let wanted: Vec<Value> = new
        .iter()
        .copied()
        // Of no use there.
        .filter(|a| !outbox::id(a).starts_with("webhook-"))
        .filter(|a| settings.kinds.wants(outbox::id(a)))
        .cloned()
        .collect();
    if !wanted.is_empty() {
        if let Err(e) = send(&settings, &body(&machine::hostname(), &wanted)) {
            eprintln!("halosd: no alert to the webhook: {e:#}");
            app.webhook.outbox.failed(&e, app.env.dev());
            return;
        }
        app.webhook.outbox.worked();
    }
    let noted = app.change_web(|w| {
        Outbox::remember(&mut w.hooked, &alerts, &new);
        Ok(())
    });
    crate::app::logged("noting which alerts were sent", noted);
}

/// Why alerts don't reach the webhook.
pub fn problem(app: &App) -> Option<String> {
    app.webhook.outbox.problem()
}

// ---- Routes ------------------------------------------------------------------------------------------

fn show(app: &App) -> Answer<Value> {
    let setup = app.web(|w| w.hook.clone())?.map(|s| {
        let server = address(&s.url).ok();
        let server = server.as_ref().and_then(|u| u.host_str()).unwrap_or("");
        json!({ "server": server, "kinds": s.kinds })
    });
    Ok(json!({ "setup": setup, "error": problem(app).unwrap_or_default() }))
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(show(&app)?))).await
}

#[derive(Deserialize)]
pub struct Wanted {
    /// Empty: the one that is saved.
    #[serde(default)]
    url: String,
    #[serde(default)]
    kinds: Kinds,
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(wanted): Body<Wanted>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let typed = wanted.url.trim();
        let url = if typed.is_empty() {
            app.web(|w| w.hook.clone())?
                .context("type the address of the webhook")
                .map_err(bad)?
                .url
        } else {
            address(typed).map_err(bad)?.to_string()
        };
        let there = outbox::known(&machine::alerts(&app));
        app.change_web(|w| {
            if w.hook.is_none() {
                w.hooked = there;
            }
            w.hook = Some(Settings {
                url,
                kinds: wanted.kinds,
            });
            Ok(())
        })?;
        app.webhook.outbox.reset();
        Ok(Json(show(&app)?))
    })
    .await
}

pub async fn send_test(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let s = app
            .web(|w| w.hook.clone())?
            .context("there is no webhook")
            .map_err(bad)?;
        let test = json!({ "title": "Alerts from halOS reach this webhook.", "level": "info" });
        send(&s, &body(&machine::hostname(), &[test])).map_err(bad)?;
        app.webhook.outbox.reset();
        Ok(Json(json!({})))
    })
    .await
}

pub async fn off(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    app.change_web(|w| {
        w.hook = None;
        w.hooked.clear();
        Ok(())
    })?;
    app.webhook.outbox.reset();
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_web_address_is_taken() {
        assert!(address(" https://discord.com/api/webhooks/1/x ").is_ok());
        assert!(address("http://192.168.1.5:8123/api/webhook/a").is_ok());
        for wrong in ["", "discord.com/x", "ftp://x/y", "https://"] {
            assert!(address(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn chat_services_and_programs_both_find_the_text() {
        let ask = json!({ "id": "more-user:ana-1", "title": "ana asks for more", "level": "info" });
        let b = body("box", &[ask]);
        assert_eq!(b["text"], "halOS on box\nSomeone asks for more tokens");
        assert_eq!(b["content"], b["text"]);
        assert_eq!(b["alerts"][0]["title"], "Someone asks for more tokens");
    }
}
