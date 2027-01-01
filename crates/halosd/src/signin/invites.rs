//! Invite links: an admin makes one, sends it on, and whoever opens it makes their own account.
//! It makes a user, never an admin, works once, and stops by itself after a few days.
//!
//! The link holds a long random code, and only its hash is kept. The code is after the # of the
//! address, so browsers don't send it with the page. The page sends it in the body of a request.

use std::net::IpAddr;

use axum::Json;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use halos::system::{ADMIN, random_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, blocking, now, refuse};
use crate::auth::{self, Admin, Role, Someone, Web};
use crate::limits::{Limit, Saved};
use crate::tries;
use crate::visitor::Visitor;
use crate::{Body, Shared};

/// Links that can wait at the same time.
const MOST: usize = 20;
/// The longest a link can work, in days.
const LONGEST: u64 = 7;
/// Taken names that a link forgives. Then it stops working, so that nobody can use it to find out
/// who has an account.
const MISSES: u8 = 10;
/// Bytes of chance in a code.
const CODE: usize = 24;

const GONE: &str = "This invite link doesn’t work anymore. Ask for a new one.";

#[derive(Clone, Serialize, Deserialize)]
pub struct Invite {
    id: String,
    /// Of the code.
    hash: String,
    /// Who the admin made it for. May be empty.
    label: String,
    /// The limit the new user gets. None: no limit.
    preset: Option<String>,
    /// The admin who made it. The link ends when they stop being one.
    pub by: String,
    created: u64,
    expires: u64,
    #[serde(default)]
    misses: u8,
}

impl Invite {
    fn works(&self, web: &Web) -> bool {
        self.expires > now() && web.role(&self.by) == Some(Role::Admin)
    }

    fn shown(&self) -> Value {
        json!({ "id": self.id, "label": self.label, "preset": self.preset, "by": self.by,
                "created": self.created, "expires": self.expires })
    }
}

/// The place of the invite that this code opens.
fn find(web: &Web, code: &str) -> Option<usize> {
    let hash = auth::sha(code);
    web.invites
        .iter()
        .position(|i| auth::same(&i.hash, &hash) && i.works(web))
}

fn gone<T>() -> Answer<T> {
    refuse(StatusCode::NOT_FOUND, GONE)
}

pub async fn list(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    app.web(|w| {
        let waiting = w.invites.iter().filter(|i| i.works(w));
        Json(json!(waiting.map(Invite::shown).collect::<Vec<_>>()))
    })
}

#[derive(Deserialize)]
pub struct New {
    #[serde(default)]
    label: String,
    preset: Option<String>,
    days: u64,
}

pub async fn add(
    State(app): State<Shared>,
    // Before the request is read: only an admin is told what is wrong with one.
    _: Admin,
    Someone(me): Someone,
    Body(b): Body<New>,
) -> Answer<Json<Value>> {
    blocking(move || {
        if auth::no_password(&app)? {
            return refuse(
                StatusCode::CONFLICT,
                "Choose a password for halos_admin first.",
            );
        }
        let label = b.label.trim().to_owned();
        if label.chars().count() > 60 || label.chars().any(char::is_control) {
            return refuse(StatusCode::BAD_REQUEST, "Use a shorter name for the link.");
        }
        if !(1..=LONGEST).contains(&b.days) {
            return refuse(StatusCode::BAD_REQUEST, "A link works for 1 to 7 days.");
        }
        if let Some(preset) = &b.preset {
            let plans = app.web(|w| w.plans.clone())?;
            limit_of(preset).settled(&plans)?;
        }
        let code = random_hex(CODE)?;
        let invite = Invite {
            id: random_hex(8)?,
            hash: auth::sha(&code),
            label,
            preset: b.preset,
            by: me.name,
            created: now(),
            expires: now() + b.days * 86400,
            misses: 0,
        };
        let shown = invite.shown();
        app.change_web(|w| {
            // Not a worker's lead: it has no account here.
            if w.role(&invite.by) != Some(Role::Admin) {
                return refuse(
                    StatusCode::FORBIDDEN,
                    "Only an admin of this halOS can do this.",
                );
            }
            let mut waiting = std::mem::take(&mut w.invites);
            waiting.retain(|i| i.works(w));
            w.invites = waiting;
            if w.invites.len() >= MOST {
                return refuse(
                    StatusCode::CONFLICT,
                    "There are too many links waiting. Cancel one first.",
                );
            }
            w.invites.push(invite);
            Ok(())
        })?;
        Ok(Json(json!({ "code": code, "invite": shown })))
    })
    .await
}

pub async fn remove(
    State(app): State<Shared>,
    _: Admin,
    Path(id): Path<String>,
) -> Answer<Json<Value>> {
    blocking(move || {
        app.change_web(|w| {
            w.invites.retain(|i| i.id != id);
            Ok(Json(json!({})))
        })
    })
    .await
}

fn limit_of(preset: &str) -> Limit {
    Limit {
        preset: Some(preset.into()),
        ..Default::default()
    }
}

/// Before the first password there is no account to add to.
async fn set_up(app: &Shared) -> Answer<()> {
    let app = app.clone();
    if blocking(move || auth::no_password(&app)).await? {
        return gone();
    }
    Ok(())
}

/// Lets a code be looked at. Wrong ones stay counted, as wrong passwords do. See tries.rs.
async fn tried<T: Send + 'static>(
    from: IpAddr,
    code: &str,
    look: impl FnOnce() -> Answer<Option<T>> + Send + 'static,
) -> Answer<T> {
    // What can't be a code costs nothing.
    if code.len() != CODE * 2 || !code.bytes().all(|b| b.is_ascii_hexdigit()) {
        return gone();
    }
    // Counted by address alone: a stranger's wrong codes must not make other people wait.
    let turn = tries::begin("invite", &from.to_string(), Some(from))?;
    tokio::time::sleep(turn.wait).await;
    match blocking(look).await {
        Ok(Some(found)) => {
            turn.right();
            Ok(found)
        }
        Ok(None) => gone(),
        Err(e) => {
            turn.undo();
            Err(e)
        }
    }
}

#[derive(Deserialize)]
pub struct Code {
    code: String,
}

/// Whether a link still works, for the page it opens. Without a sign-in.
pub async fn look(
    State(app): State<Shared>,
    ConnectInfo(visitor): ConnectInfo<Visitor>,
    Body(b): Body<Code>,
) -> Answer<Json<Value>> {
    set_up(&app).await?;
    let code = b.code.clone();
    let expires = tried(visitor.from, &b.code, move || {
        app.web(|w| find(w, &code).map(|i| w.invites[i].expires))
    })
    .await?;
    Ok(Json(json!({ "expires": expires })))
}

#[derive(Deserialize)]
pub struct Accept {
    code: String,
    name: String,
    password: String,
}

/// Makes the account of whoever opened the link, and signs them in. Without a sign-in.
pub async fn accept(
    State(app): State<Shared>,
    ConnectInfo(visitor): ConnectInfo<Visitor>,
    Body(b): Body<Accept>,
) -> Answer<Response> {
    set_up(&app).await?;
    // Before the account is made: whoever it is for couldn't sign in.
    let (a, name) = (app.clone(), b.name.clone());
    blocking(move || auth::may_sign_in(&a, &name)).await?;
    let (a, code) = (app.clone(), b.code.clone());
    tried(visitor.from, &b.code, move || {
        a.web(|w| find(w, &code).map(drop))
    })
    .await?;
    // One at a time: the first to use a link ends it for the others, before any of them costs more.
    static JOINING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _one = JOINING.acquire().await;
    blocking(move || {
        join(&app, &b.code, &b.name, &b.password)?;
        auth::sign_in_as(&app, &b.name, false, None)
    })
    .await
}

fn join(app: &Shared, code: &str, name: &str, password: &str) -> Answer<()> {
    auth::check_name(name)?;
    auth::check_password_rules(password)?;
    // A taken name is told here, where it counts against the link.
    let taken = app.change_web(|w| {
        let Some(i) = find(w, code) else {
            return gone();
        };
        if name != ADMIN && name != "root" && !w.users.contains_key(name) {
            return Ok(false);
        }
        w.invites[i].misses += 1;
        if w.invites[i].misses >= MISSES {
            w.invites.remove(i);
        }
        Ok(true)
    })?;
    if taken {
        return auth::taken(name);
    }
    auth::create_account(app, name, password, Role::User, |w| {
        // Looked for again: another request may have used the link meanwhile.
        let Some(i) = find(w, code) else {
            return gone();
        };
        let limit = match &w.invites[i].preset {
            Some(preset) => Some(limit_of(preset).settled(&w.plans)?),
            None => None,
        };
        w.invites.remove(i);
        match limit {
            Some(limit) => w.limits.insert(name.into(), Saved(limit)),
            None => w.limits.remove(name),
        };
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::idle::test_app;

    fn with_admin(name: &str) -> Shared {
        let app = test_app(name);
        app.change_web(|w| {
            w.admin = Some(auth::test_user().password);
            Ok(())
        })
        .unwrap();
        app
    }

    fn invite(app: &Shared, code: &str, by: &str, preset: Option<&str>, expires: u64) {
        app.change_web(|w| {
            w.invites.push(Invite {
                id: code.into(),
                hash: auth::sha(code),
                label: String::new(),
                preset: preset.map(Into::into),
                by: by.into(),
                created: now(),
                expires,
                misses: 0,
            });
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_link_makes_one_user_with_its_limit() {
        let app = with_admin("invite-once");
        invite(&app, "c", ADMIN, Some("Pro"), now() + 60);
        join(&app, "c", "sam", "correct horse").unwrap();
        app.web(|w| {
            assert_eq!(w.role("sam"), Some(Role::User));
            assert_eq!(w.limits["sam"].0.preset.as_deref(), Some("Pro"));
            assert!(w.invites.is_empty());
        })
        .unwrap();
        assert!(join(&app, "c", "kim", "correct horse").is_err());
        assert_eq!(app.web(|w| w.role("kim")).unwrap(), None);
    }

    #[test]
    fn a_link_ends_with_time_with_its_admin_and_with_guessed_names() {
        let app = with_admin("invite-ends");
        invite(&app, "old", ADMIN, None, now());
        assert!(join(&app, "old", "sam", "correct horse").is_err());

        app.change_web(|w| {
            let mut maria = auth::test_user();
            maria.role = Role::Admin;
            w.users.insert("maria".into(), maria);
            Ok(())
        })
        .unwrap();
        invite(&app, "hers", "maria", None, now() + 60);
        app.change_web(|w| {
            w.forget_logins("maria");
            Ok(())
        })
        .unwrap();
        assert!(join(&app, "hers", "sam", "correct horse").is_err());

        invite(&app, "nosy", ADMIN, None, now() + 60);
        for _ in 0..MISSES {
            assert!(join(&app, "nosy", "maria", "correct horse").is_err());
        }
        assert!(join(&app, "nosy", "sam", "correct horse").is_err());
        assert_eq!(app.web(|w| w.role("sam")).unwrap(), None);
    }

    #[test]
    fn a_bad_name_or_password_leaves_the_link() {
        let app = with_admin("invite-bad");
        invite(&app, "c", ADMIN, None, now() + 60);
        assert!(join(&app, "c", "Sam!", "correct horse").is_err());
        assert!(join(&app, "c", "sam", "short").is_err());
        join(&app, "c", "sam", "correct horse").unwrap();
    }
}
