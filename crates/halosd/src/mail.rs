//! Sends the alerts by email, through the mail account that the user sets up.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use axum::Json;
use axum::extract::State;
use lettre::message::{Mailbox, header::ContentType};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{Message, SmtpTransport, Transport};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, now, sentence};
use crate::auth::Admin;
use crate::{Body, Shared, machine};

/// After a failed try, so that a wrong password doesn't lock the mail account.
const AGAIN_S: u64 = 15 * 60;
/// An alert that comes and goes is sent once in this time.
const QUIET_S: u64 = 86400;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Security {
    /// Encrypted from the start, mostly port 465.
    Tls,
    /// Encrypted before anything is said, mostly port 587.
    Starttls,
    None,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Account {
    host: String,
    port: u16,
    security: Security,
    user: String,
    #[serde(default)]
    password: String,
    from: String,
    to: String,
}

#[derive(Default)]
pub struct Mail {
    state: Mutex<Sending>,
}

#[derive(Default)]
struct Sending {
    /// The alerts of the look before. One that lasts for two looks is sent.
    seen: Vec<String>,
    /// Why the last email didn't go out, and when to try again.
    error: String,
    again: u64,
}

fn send(a: &Account, subject: &str, text: String) -> Result<()> {
    let mailbox = |what: &str, s: &str| -> Result<Mailbox> {
        s.parse()
            .with_context(|| format!("the address to send {what} isn't an email address"))
    };
    let message = Message::builder()
        .from(mailbox("from", &a.from)?)
        .to(mailbox("to", &a.to)?)
        .subject(subject)
        .header(ContentType::TEXT_PLAIN)
        .body(text)
        .context("the email can't be written")?;
    let parameters = || {
        TlsParameters::new(a.host.clone()).context("the mail server's name can't be used for TLS")
    };
    let mut to = SmtpTransport::builder_dangerous(&a.host)
        .port(a.port)
        .timeout(Some(Duration::from_secs(20)))
        .tls(match a.security {
            Security::Tls => Tls::Wrapper(parameters()?),
            Security::Starttls => Tls::Required(parameters()?),
            Security::None => Tls::None,
        });
    if !a.user.is_empty() {
        to = to.credentials(Credentials::new(a.user.clone(), a.password.clone()));
    }
    if let Err(e) = to.build().send(&message) {
        let code = e.status().map(|c| c.to_string());
        if matches!(code.as_deref(), Some("530" | "534" | "535")) {
            bail!("the mail server refused the user name or password: {e}");
        }
        if e.is_timeout() {
            bail!("the mail server didn't answer on port {}", a.port);
        }
        // It names its own causes.
        bail!("the mail server didn't take the email: {e}");
    }
    Ok(())
}

fn footer() -> String {
    let addresses = halos::menu::addresses();
    if addresses.is_empty() {
        return String::new();
    }
    let open: String = addresses.iter().map(|a| format!("\nhttp://{a}")).collect();
    format!("\n\nOpen halOS on {}:{open}\n", machine::hostname())
}

/// Sends what is new. Called every minute.
pub fn look(app: &Shared) {
    let Ok((Some(account), mailed)) = app.web(|w| (w.mail.clone(), w.mailed.clone())) else {
        return;
    };
    let alerts = machine::alerts(app);
    let id = |a: &Value| a["id"].as_str().unwrap_or("").to_owned();
    let ids: Vec<String> = alerts.iter().map(id).collect();
    let new: Vec<&Value> = {
        let mut s = lock(&app.mail.state);
        let before = std::mem::replace(&mut s.seen, ids.clone());
        if now() < s.again {
            return;
        }
        alerts
            .iter()
            .filter(|a| before.contains(&id(a)) && !mailed.contains_key(&id(a)))
            // Of no use by email.
            .filter(|a| !id(a).starts_with("mail-"))
            .collect()
    };
    let old = |i: &str, at: u64| !ids.iter().any(|x| x == i) && at + QUIET_S < now();
    if new.is_empty() && !mailed.iter().any(|(i, at)| old(i, *at)) {
        return;
    }
    if let [first, rest @ ..] = new.as_slice() {
        let more = match rest.len() {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        let title = first["title"].as_str().unwrap_or("");
        let text: Vec<String> = new
            .iter()
            .map(|a| {
                let part = |k: &str| a[k].as_str().unwrap_or("").to_owned();
                format!("{}\n{}", part("title"), part("text"))
            })
            .collect();
        let sent = send(
            &account,
            &format!("{}: {title}{more}", machine::hostname()),
            text.join("\n\n") + &footer(),
        );
        let mut s = lock(&app.mail.state);
        if let Err(e) = sent {
            eprintln!("halosd: no email: {e:#}");
            s.error = sentence(&e);
            s.again = now() + if app.env.dev() { 2 } else { AGAIN_S };
            return;
        }
        s.error.clear();
    }
    let sent: Vec<String> = new.into_iter().map(id).collect();
    let _ = app.change_web(|w| {
        w.mailed.retain(|i, at| !old(i, *at));
        w.mailed.extend(sent.into_iter().map(|i| (i, now())));
        Ok(())
    });
}

/// Why alerts don't go out.
pub fn problem(app: &App) -> Option<String> {
    let e = lock(&app.mail.state).error.clone();
    (!e.is_empty()).then_some(e)
}

// ---- Routes ------------------------------------------------------------------------------------------

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    let account = app.web(|w| w.mail.clone())?;
    let mut v = serde_json::to_value(&account).map_err(bad)?;
    if let Some(o) = v.as_object_mut() {
        let password = o.remove("password");
        o.insert("password_set".into(), json!(password != Some(json!(""))));
    }
    Ok(Json(
        json!({ "account": v, "error": problem(&app).unwrap_or_default() }),
    ))
}

fn test(a: &Account) -> Result<()> {
    let text = "Alerts from halOS reach you at this address.".to_owned() + &footer();
    send(a, &format!("{}: test email", machine::hostname()), text)
}

fn check(mut a: Account, saved: Option<Account>) -> Result<Account> {
    for s in [&mut a.host, &mut a.user, &mut a.from, &mut a.to] {
        *s = s.trim().to_owned();
    }
    ensure!(!a.host.is_empty(), "type the name of the mail server");
    if a.password.is_empty()
        && let Some(s) = saved
        // Another server must not get the password of this one.
        && s.host == a.host
        && s.user == a.user
    {
        a.password = s.password;
    }
    ensure!(
        a.user.is_empty() || !a.password.is_empty(),
        "type the password of the mail account"
    );
    ensure!(
        a.user.is_empty() || a.security != Security::None,
        "a password is only sent with encryption. Choose TLS or STARTTLS"
    );
    Ok(a)
}

/// Saves the account once a test email went out.
pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(account): Body<Account>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let a = check(account, app.web(|w| w.mail.clone())?).map_err(bad)?;
        test(&a).map_err(bad)?;
        // Those that are there now were seen on the page.
        let known: BTreeMap<String, u64> = machine::alerts(&app)
            .iter()
            .filter_map(|x| Some((x["id"].as_str()?.to_owned(), now())))
            .collect();
        app.change_web(|w| {
            w.mail = Some(a);
            w.mailed = known;
            Ok(())
        })?;
        *lock(&app.mail.state) = Sending::default();
        Ok(Json(json!({})))
    })
    .await
}

pub async fn send_test(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        let a = app
            .web(|w| w.mail.clone())?
            .context("email isn't set up")
            .map_err(bad)?;
        test(&a).map_err(bad)?;
        *lock(&app.mail.state) = Sending::default();
        Ok(Json(json!({})))
    })
    .await
}

pub async fn off(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    app.change_web(|w| {
        w.mail = None;
        w.mailed.clear();
        Ok(())
    })?;
    *lock(&app.mail.state) = Sending::default();
    Ok(Json(json!({})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(host: &str, password: &str, security: Security) -> Account {
        Account {
            host: host.into(),
            port: 465,
            security,
            user: "me".into(),
            password: password.into(),
            from: "me@example.org".into(),
            to: "me@example.org".into(),
        }
    }

    #[test]
    fn a_saved_password_stays_with_its_server() {
        let saved = || Some(account("mail.example.org", "secret", Security::Tls));
        let kept = check(account(" mail.example.org ", "", Security::Tls), saved()).unwrap();
        assert_eq!(kept.password, "secret");
        assert!(check(account("other.example.org", "", Security::Tls), saved()).is_err());
        assert!(check(account("mail.example.org", "x", Security::None), None).is_err());
    }
}
