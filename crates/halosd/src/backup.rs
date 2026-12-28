//! One file with every setting, locked with a password the user picks. Chats aren't in it, nor models, since
//! they can be downloaded again, and neither is halos_admin's password, which is the machine's.

use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;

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
use halos::system::ADMIN;
use halos::system::{hex, random_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, now, refuse};
use crate::auth::{Admin, Kept, Someone};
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
    /// The approval of each of those files by halOS's maker, by engine. Backups from before 0.0.9
    /// have none.
    #[serde(default)]
    approvals: BTreeMap<String, String>,
    #[serde(default)]
    https: Option<https::Saved>,
    #[serde(default)]
    usage: Option<crate::usage::Totals>,
    /// Each model's own settings and saved setups.
    #[serde(default)]
    remembered: halos::remember::Remembered,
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
        version: halos::version().into(),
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
    let (mut engines, mut approvals) = (BTreeMap::new(), BTreeMap::new());
    if let Ok(files) = fs::read_dir(app.env.secure.join("engines")) {
        for f in files.flatten() {
            if let Ok(text) = fs::read_to_string(f.path())
                && let Ok(e) = Engine::parse(&text)
            {
                if let Ok(a) = fs::read_to_string(updates::beside(&f.path())) {
                    approvals.insert(e.id.clone(), a);
                }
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
        approvals,
        https: https::read(app)?,
        usage: Some(crate::usage::to_keep(app)?),
        // What happened here and hasn't been seen yet stays here.
        remembered: halos::remember::Remembered {
            report: None,
            last_seen: None,
            ..crate::recall::read(app)
        },
    })
}

/// The backup's engine files that go on this machine, and the ones that don't.
#[derive(Default)]
struct EngineFiles<'a> {
    taken: Vec<(Engine, &'a str)>,
    skipped: Vec<Engine>,
}

/// Sorts the backup's engine files. One goes on this machine only with its approval by halOS's
/// maker: an engine file says which program runs here, so the password of the backup isn't
/// enough for it.
fn engine_files<'a>(
    c: &'a Content,
    here: &[Arc<Engine>],
    approved: impl Fn(&str, &str) -> bool,
) -> Result<EngineFiles<'a>> {
    let mut files = EngineFiles::default();
    for text in c.engines.values() {
        let e = Engine::parse(text)?;
        // An engine that is newer here stays.
        if here
            .iter()
            .any(|h| h.id == e.id && !halos::update::newer(&e.version, &h.version))
        {
            continue;
        }
        match c.approvals.get(&e.id) {
            Some(a) if approved(text, a) => files.taken.push((e, text.as_str())),
            _ => files.skipped.push(e),
        }
    }
    Ok(files)
}

/// The form of the key that halOS makes for the engine.
fn is_model_key(key: &str) -> bool {
    key.strip_prefix("halos-")
        .is_some_and(|k| k.len() == 48 && k.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The engine to start after a restore: the backup's, or the one that ran here if this machine
/// doesn't have the backup's.
fn engine_to_start(
    wanted: Option<String>,
    before: Option<String>,
    here: &[Arc<Engine>],
) -> Option<String> {
    let known = |id: &String| here.iter().any(|e| e.id == *id);
    match wanted {
        Some(id) if !known(&id) => before.filter(known),
        other => other,
    }
}

/// Puts the settings back. Returns the models they need that aren't on this machine, and the
/// engine versions that were left out.
fn put_back(app: &Shared, c: Content, who: &str) -> Answer<Value> {
    // Everything is read before anything changes.
    let files = engine_files(&c, &app.engines(), updates::is_approved).map_err(bad)?;
    let skipped: Vec<_> = files
        .skipped
        .iter()
        .map(|e| json!({ "id": e.id, "name": e.name, "version": e.version }))
        .collect();
    for e in app.engines() {
        for m in c.models.get(&e.id).into_iter().flatten() {
            m.check(&e).map_err(bad)?;
        }
    }
    let before = app.config()?.active;
    if let Some(active) = &before {
        engines::stop_now(app, active)?;
    }
    for (e, text) in &files.taken {
        let approval = c.approvals.get(&e.id).map(String::as_str);
        let _changing = crate::installed::changing(app);
        updates::keep_before(app, &e.id, &e.version)?;
        updates::write_with_approval(&updates::added_file(app, &e.id), text, approval)?;
    }
    // Without the models that people added: theirs don't say what is allowed.
    let own = halos::engine::load_all(&app.env.engine_dirs);
    for e in app.engines() {
        let Some(from_file) = c.models.get(&e.id) else {
            continue;
        };
        let may = own.iter().find(|o| o.id == e.id);
        let may = may.map(|o| o.model_variables()).unwrap_or_default();
        // Models that were added here since then stay too.
        let mut all = added_models(&app.env.secure, &e.id);
        for m in from_file {
            if !all.iter().any(|x| x.id == m.id) {
                let mut m = m.clone();
                m.env.retain(|k, _| may.contains(k));
                all.push(m);
            }
        }
        save_added_models(&app.env.secure, &e.id, &all)?;
    }

    let mut conf = c.config;
    // It goes into a file of variables, a line each.
    if !is_model_key(&conf.api_key) {
        conf.api_key = app.config()?.api_key;
    }
    let mut missing: BTreeMap<String, Model> = BTreeMap::new();
    let mut start = engine_to_start(conf.active.take(), before, &app.engines());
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
    // What was uninstalled here is about this machine's drive, not about the settings. A restore
    // downloads none of it, and neither starts it nor goes back to it.
    let uninstalled = app.config()?.uninstalled;
    start = start.filter(|id| !uninstalled.contains(id));
    conf.uninstalled.clear();
    for id in &uninstalled {
        conf.uninstall(id);
    }
    let mode = conf.power_mode;
    // What the engines are set to now stays with its models.
    for (engine, choice) in &app.config()?.engines {
        crate::recall::keep(app, engine, choice);
    }
    // What ran last here stays that: the backup's may never have run on this machine.
    conf.last_worked = app.config()?.last_worked;
    app.change_config(|x| *x = conf)?;
    let remembered = c.remembered;
    crate::recall::change(app, |r| r.merge(remembered))?;
    let mut web = c.web;
    let here = app.web(|w| w.keys.clone())?;
    crate::memories::guard_restore(who, &here, web.keys_mut());
    app.change_web(|w| {
        let proxy = w.proxy.clone();
        w.put_back(web);
        // Only halos_admin says which proxy is believed, also by way of a backup.
        if who != ADMIN {
            w.proxy = proxy;
        }
        Ok(())
    })?;
    if let Some(u) = c.usage {
        crate::usage::put_back(app, u)?;
    }
    crate::usage::sweep(app)?;
    // Nor HTTPS, which says where halos_admin's passkey works.
    if let Some(h) = c.https
        && (who == ADMIN || https::may_change(app, "")?)
    {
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
    Ok(json!({ "missing": missing, "skipped_engines": skipped }))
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
    Someone(me): Someone,
    Body(b): Body<Restore>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let Ok(sealed) = serde_json::from_value::<Sealed>(b.file) else {
            return refuse(StatusCode::BAD_REQUEST, "That isn't a halOS backup file.");
        };
        let content = open(&sealed, &b.password).map_err(bad)?;
        Ok(Json(put_back(&app, content, &me.name)?))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(engines: &[(&str, &str)], approvals: &[(&str, &str)]) -> Content {
        let map = |all: &[(&str, &str)]| {
            all.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        Content {
            config: Config::default(),
            web: Default::default(),
            models: BTreeMap::new(),
            engines: map(engines),
            approvals: map(approvals),
            https: None,
            usage: None,
            remembered: Default::default(),
        }
    }

    /// The engine file of this repository as another engine or version.
    fn engine_file(id: &str, version: &str) -> String {
        let text = include_str!("../../../engines/halogen.json");
        let here = Engine::parse(text).unwrap();
        let text = text.replacen(
            &format!("\"{}\"", here.version),
            &format!("\"{version}\""),
            1,
        );
        text.replacen("\"halogen\"", &format!("\"{id}\""), 1)
    }

    #[test]
    fn a_restored_model_sets_only_what_halos_writes_for_one() {
        for (id, model, others) in [
            ("llama", "LLAMA_ARG_MODEL", ["LD_PRELOAD", "PYTHONPATH"]),
            ("halogen", "HALOGEN_CHECKPOINT", ["LD_LIBRARY_PATH", "PATH"]),
        ] {
            let text = fs::read_to_string(format!("../../engines/{id}.json")).unwrap();
            let may = Engine::parse(&text).unwrap().model_variables();
            assert!(may.contains(model), "{id}: {may:?}");
            assert!(others.iter().all(|v| !may.contains(*v)), "{id}: {may:?}");
        }
        assert!(is_model_key(&format!("halos-{}", "0a".repeat(24))));
        assert!(!is_model_key("halos-abc") && !is_model_key("a\nPYTHONPATH=/x"));
    }

    #[test]
    fn a_restore_takes_only_engine_files_with_their_approval() {
        let here = [Arc::new(
            Engine::parse(&engine_file("halogen", "1.0.0")).unwrap(),
        )];
        let (newer, other, older) = (
            engine_file("halogen", "1.0.1"),
            engine_file("notapproved", "1.0.0"),
            engine_file("halogen", "0.9.0"),
        );
        // Stands for the maker's key: an approval is the file's length here.
        let approved = |file: &str, approval: &str| approval == file.len().to_string();
        let right = newer.len().to_string();
        let ids = |c: &Content| {
            let files = engine_files(c, &here, approved).unwrap();
            let id = |e: &Engine| e.id.clone();
            (
                files.taken.iter().map(|f| id(&f.0)).collect::<Vec<_>>(),
                files.skipped.iter().map(id).collect::<Vec<_>>(),
            )
        };
        let none: Vec<String> = vec![];
        // A backup from before approvals were kept, and one whose file was changed afterwards.
        let old = content(&[("halogen", &newer), ("notapproved", &other)], &[]);
        assert_eq!(
            ids(&old),
            (none.clone(), vec!["halogen".into(), "notapproved".into()])
        );
        let changed = newer.replacen("ghcr.io", "example.org", 1);
        assert_ne!(changed.len(), newer.len());
        let c = content(&[("halogen", &changed)], &[("halogen", &right)]);
        assert_eq!(ids(&c), (none.clone(), vec!["halogen".into()]));
        // An approval of one engine's file doesn't count for another's.
        let c = content(
            &[("notapproved", &other)],
            &[("halogen", &other.len().to_string())],
        );
        assert_eq!(ids(&c), (none.clone(), vec!["notapproved".into()]));
        let c = content(&[("halogen", &newer)], &[("halogen", &right)]);
        assert_eq!(ids(&c), (vec!["halogen".to_owned()], none.clone()));
        // The real check, with an approval that halOS's key gave to another file.
        let key = [include_str!("../testdata/key.pem").to_owned()];
        let (file, approval) = (
            include_str!("../testdata/engine.json"),
            include_str!("../testdata/engine.json.sig"),
        );
        let real = |f: &str, a: &str| updates::approved(&key, f, a).is_ok();
        assert!(real(file, approval) && !real(&newer, approval));
        let c = content(&[("halogen", &newer)], &[("halogen", approval)]);
        assert!(engine_files(&c, &here, real).unwrap().taken.is_empty());
        // What this machine has already, or has newer, is neither written nor reported.
        let c = content(&[("halogen", &older)], &[]);
        assert_eq!(ids(&c), (none.clone(), none.clone()));
        let c = content(&[("halogen", "not an engine file")], &[]);
        assert!(engine_files(&c, &here, approved).is_err());
    }

    #[test]
    fn the_engine_that_ran_here_stays_when_the_backup_names_one_that_is_not_here() {
        let here = [Arc::new(
            Engine::parse(&engine_file("halogen", "1.0.0")).unwrap(),
        )];
        let some = |id: &str| Some(id.to_owned());
        let start = |wanted, before| engine_to_start(wanted, before, &here);
        assert_eq!(start(some("notapproved"), some("halogen")), some("halogen"));
        assert_eq!(start(some("notapproved"), some("gone")), None);
        assert_eq!(start(some("notapproved"), None), None);
        assert_eq!(start(some("halogen"), None), some("halogen"));
        // An engine that was stopped when the backup was made stays stopped.
        assert_eq!(start(None, some("halogen")), None);
    }

    #[test]
    fn a_backup_from_before_approvals_still_opens() {
        let mut old =
            serde_json::to_value(content(&[("halogen", "{}")], &[("halogen", "x")])).unwrap();
        old.as_object_mut().unwrap().remove("approvals").unwrap();
        old.as_object_mut().unwrap().remove("remembered").unwrap();
        let c: Content = serde_json::from_value(old).unwrap();
        assert!(c.approvals.is_empty() && c.engines.len() == 1);
    }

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
            approvals: BTreeMap::new(),
            https: None,
            usage: None,
            remembered: Default::default(),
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
