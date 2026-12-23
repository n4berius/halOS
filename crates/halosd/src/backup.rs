//! One file with every setting, locked with a password the user picks. Chats aren't in it, nor models, since
//! they can be downloaded again, and neither is halos_admin's password, which is the machine's.

use std::collections::BTreeMap;
use std::fs;

use anyhow::{Context, Result, ensure};
use argon2::Argon2;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use halos::config::Config;
use halos::engine::{Engine, Model};
use halos::run::{added_models, save_added_models};
use halos::system::{hex, random_hex, write_file};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, now, refuse};
use crate::auth::{Admin, Kept};
use crate::{Body, Shared, engines, https, models, updates};

/// Goes up when an older halOS couldn't read the file any more.
const FORMAT: u32 = 1;

#[derive(Serialize, Deserialize)]
pub struct Sealed {
    halos_backup: u32,
    version: String,
    created: u64,
    salt: String,
    nonce: String,
    data: String,
}

#[derive(Serialize, Deserialize)]
struct Content {
    config: Config,
    web: Kept,
    /// Models the user added, by engine.
    models: BTreeMap<String, Vec<Model>>,
    /// Engine files that are newer than halOS's own, or that the user brought.
    engines: BTreeMap<String, String>,
    #[serde(default)]
    https: Option<https::Saved>,
    #[serde(default)]
    usage: Option<crate::usage::Totals>,
}

fn unhex(s: &str) -> Result<Vec<u8>> {
    ensure!(
        s.len().is_multiple_of(2) && s.bytes().all(|b| b.is_ascii_hexdigit()),
        "this backup file is damaged"
    );
    Ok((0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap_or(0))
        .collect())
}

fn cipher(password: &str, salt: &str) -> Result<XChaCha20Poly1305> {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt.as_bytes(), &mut key)
        .map_err(|_| anyhow::anyhow!("this backup file is damaged"))?;
    Ok(XChaCha20Poly1305::new(&key.into()))
}

fn nonce(text: &str) -> Result<XNonce> {
    let bytes: [u8; 24] = unhex(text)?
        .try_into()
        .ok()
        .context("this backup file is damaged")?;
    Ok(bytes.into())
}

fn seal(content: &Content, password: &str) -> Result<Sealed> {
    let (salt, nonce_text) = (random_hex(16)?, random_hex(24)?);
    let data = cipher(password, &salt)?
        .encrypt(
            &nonce(&nonce_text)?,
            serde_json::to_vec(content)?.as_slice(),
        )
        .map_err(|_| anyhow::anyhow!("the backup couldn't be locked"))?;
    Ok(Sealed {
        halos_backup: FORMAT,
        version: env!("CARGO_PKG_VERSION").into(),
        created: now(),
        salt,
        nonce: nonce_text,
        data: hex(&data),
    })
}

fn open(s: &Sealed, password: &str) -> Result<Content> {
    ensure!(
        s.halos_backup <= FORMAT,
        "this backup is from a newer halOS ({}). Update halOS first",
        s.version
    );
    let data = cipher(password, &s.salt)?
        .decrypt(&nonce(&s.nonce)?, unhex(&s.data)?.as_slice())
        .map_err(|_| anyhow::anyhow!("that password doesn't open this backup"))?;
    serde_json::from_slice(&data).context("this backup file is damaged")
}

fn collect(app: &App) -> Answer<Content> {
    let mut engines = BTreeMap::new();
    if let Ok(files) = fs::read_dir(app.env.secure.join("engines")) {
        for f in files.flatten() {
            if let Ok(text) = fs::read_to_string(f.path())
                && let Ok(e) = Engine::parse(&text)
            {
                engines.insert(e.id, text);
            }
        }
    }
    let models = app
        .engines()
        .iter()
        .map(|e| (e.id.clone(), added_models(&app.env.secure, &e.id)))
        .filter(|(_, m)| !m.is_empty())
        .collect();
    Ok(Content {
        config: app.config()?,
        web: app.web(|w| w.to_keep())?,
        models,
        engines,
        https: https::read(app)?,
        usage: Some(crate::usage::to_keep(app)?),
    })
}

/// Puts the settings back. Returns the models they need that aren't on this machine.
fn put_back(app: &Shared, c: Content) -> Answer<Value> {
    // Everything is read before anything changes.
    let mut files = Vec::new();
    for text in c.engines.values() {
        let e = Engine::parse(text).map_err(bad)?;
        // An engine that is newer here stays.
        if app
            .engine(&e.id)
            .is_ok_and(|here| !updates::newer(&e.version, &here.version))
        {
            continue;
        }
        files.push((format!("{}.json", e.id), text));
    }
    for e in app.engines() {
        for m in c.models.get(&e.id).into_iter().flatten() {
            m.check(&e).map_err(bad)?;
        }
    }
    if let Some(active) = app.config()?.active {
        engines::stop_now(app, &active)?;
    }
    for (name, text) in files {
        let to = app.env.secure.join("engines").join(name);
        write_file(&to, text.as_bytes(), 0o644)?;
    }
    for e in app.engines() {
        let Some(from_file) = c.models.get(&e.id) else {
            continue;
        };
        // Models that were added here since then stay too.
        let mut all = added_models(&app.env.secure, &e.id);
        for m in from_file {
            if !all.iter().any(|x| x.id == m.id) {
                all.push(m.clone());
            }
        }
        save_added_models(&app.env.secure, &e.id, &all)?;
    }

    let mut conf = c.config;
    let mut missing: BTreeMap<String, Model> = BTreeMap::new();
    let mut start = conf.active.take();
    for e in app.engines() {
        let choice = conf.engines.get(&e.id).cloned().unwrap_or_default();
        let mut wanted: Vec<&str> = choice.npu_models.iter().map(String::as_str).collect();
        wanted.extend(choice.model.as_deref());
        let mut ready = true;
        for m in wanted.into_iter().filter_map(|id| e.any_model(id).ok()) {
            if !models::installed(app, &e, m) {
                ready = false;
                missing.insert(m.id.clone(), m.clone());
            }
        }
        for m in added_models(&app.env.secure, &e.id) {
            if !models::installed(app, &e, &m) {
                missing.insert(m.id.clone(), m);
            }
        }
        if !ready && start.as_deref() == Some(e.id.as_str()) {
            start = None;
        }
    }
    let mode = conf.power_mode;
    app.change_config(|x| *x = conf)?;
    app.change_web(|w| {
        w.put_back(c.web);
        Ok(())
    })?;
    if let Some(u) = c.usage {
        crate::usage::put_back(app, u)?;
    }
    crate::usage::sweep(app)?;
    if let Some(h) = c.https {
        https::write(app, &h)?;
        https::load(app)?;
    }
    if !app.env.dev()
        && let Err(e) = halos::power::set(mode)
    {
        eprintln!("halosd: {e:#}");
    }
    if let Some(id) = start.filter(|id| app.engine(id).is_ok()) {
        engines::launch(app, &id)?;
    }
    let missing: Vec<_> = missing
        .into_values()
        .map(|m| {
            let removed = m.refusals_removed();
            json!({ "id": m.id, "name": m.name, "repo": m.repo, "refusals_removed": removed })
        })
        .collect();
    Ok(json!({ "missing": missing }))
}

#[derive(Deserialize)]
pub struct Make {
    password: String,
}

/// The file as it is saved.
pub fn sealed(app: &App, password: &str) -> Answer<Vec<u8>> {
    let s = seal(&collect(app)?, password)?;
    Ok(serde_json::to_vec(&s).map_err(anyhow::Error::from)?)
}

pub async fn make(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<Make>,
) -> Answer<Json<Sealed>> {
    blocking(move || {
        if b.password.chars().count() < 8 {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Use at least 8 characters for the password.",
            );
        }
        Ok(Json(seal(&collect(&app)?, &b.password)?))
    })
    .await
}

#[derive(Deserialize)]
pub struct Restore {
    password: String,
    file: Value,
}

pub async fn restore(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<Restore>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let Ok(sealed) = serde_json::from_value::<Sealed>(b.file) else {
            return refuse(StatusCode::BAD_REQUEST, "That isn't a halOS backup file.");
        };
        let content = open(&sealed, &b.password).map_err(bad)?;
        Ok(Json(put_back(&app, content)?))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_password_opens_a_backup_and_a_changed_file_never_does() {
        let content = Content {
            config: Config {
                api_key: "very secret".into(),
                ..Default::default()
            },
            web: Default::default(),
            models: BTreeMap::new(),
            engines: BTreeMap::new(),
            https: None,
            usage: None,
        };
        let mut s = seal(&content, "a password").unwrap();
        assert!(!serde_json::to_string(&s).unwrap().contains("secret"));
        assert_eq!(open(&s, "a password").unwrap().config, content.config);
        assert!(open(&s, "another one").is_err());
        let last = if s.data.ends_with('0') { "1" } else { "0" };
        s.data.replace_range(s.data.len() - 1.., last);
        assert!(open(&s, "a password").is_err());
        for broken in ["", "zz", "é", "0"] {
            s.nonce = broken.into();
            assert!(open(&s, "a password").is_err());
        }
        s.halos_backup = FORMAT + 1;
        let e = open(&s, "a password").err().unwrap();
        assert!(e.to_string().contains("newer halOS"));
    }
}
