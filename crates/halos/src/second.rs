//! A second model that stays loaded beside the engine that chats, in a container of its own. It
//! comes second: it is stopped before the first one starts, and the kernel ends it first when the
//! memory runs out. The web service starts it once the first one runs.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::Path;

use anyhow::{Context, Result, ensure};

use crate::config::Choice;
use crate::engine::{Engine, Model};
use crate::system::{self, ENGINE_ID, MODELS, QUADLETS, RUN, as_engine_user, run};
use crate::{model, unit};

pub const CONTAINER: &str = "halos-engine-second";
pub const PORT: u16 = 8741;
/// The longest conversations to choose from, in tokens.
pub const CONTEXTS: [u64; 4] = [32768, 65536, 131072, 262144];
/// Answers it writes at a time.
const SLOTS: u64 = 2;
/// Halogen reads a prompt in parts of this size, which keeps its working memory small.
const BATCH: u64 = 16384;
/// Higher than any engine gives itself, so that the kernel ends this one first.
const OOM_SCORE: &str = "800";

/// The settings the second model runs with: short conversations and few at a time, so that it
/// takes little memory. They are its own, not the ones the model has when it is the first. A
/// model that makes or writes down sound has no conversations to set.
pub fn choice(engine: &Engine, model: &Model, context: u64) -> Choice {
    let mut settings = BTreeMap::new();
    if let Some(m) = engine.memory.as_ref().filter(|_| model.writes()) {
        let mut set = |name: &str, value: u64| {
            if let Ok(s) = engine.setting(name)
                && s.check_value(&value.to_string()).is_ok()
            {
                settings.insert(name.to_owned(), value.to_string());
            }
        };
        set(&m.context, context);
        set(&m.slots, SLOTS);
        // Room for one conversation of that length.
        if !m.per_slot {
            set(&m.pool, context);
        }
        if let Some(batch) = &m.batch {
            set(batch, BATCH);
        }
    }
    Choice {
        model: Some(model.id.clone()),
        settings,
        ..Default::default()
    }
}

/// The longest conversation a choice was made with.
pub fn context(engine: &Engine, choice: &Choice) -> Option<u64> {
    let name = &engine.memory.as_ref()?.context;
    choice.settings.get(name)?.parse().ok()
}

pub fn variables(
    engine: &Engine,
    model: &Model,
    choice: &Choice,
    api_key: &str,
    memory_gib: u64,
) -> Result<BTreeMap<String, String>> {
    let mut env = unit::variables(engine, Some(model), choice, api_key, memory_gib)?;
    // The GPU stays busy at idle once too many queues are open, and the first engine has some.
    env.insert("GPU_MAX_HW_QUEUES".into(), "2".into());
    Ok(env)
}

fn quadlet(
    engine: &Engine,
    model: &Model,
    choice: &Choice,
    env: &BTreeMap<String, String>,
    env_path: &str,
) -> Result<String> {
    let own = format!("PodmanArgs=--oom-score-adj={OOM_SCORE}\n");
    let place = unit::Place {
        name: CONTAINER,
        port: PORT,
        own: &own,
    };
    unit::quadlet_at(&place, engine, Some(model), choice, env, env_path, &[])
}

/// Writes its unit and starts it, on an installed system. Returns without waiting for the model.
pub fn start(
    engine: &Engine,
    model: &Model,
    choice: &Choice,
    api_key: &str,
    memory_gib: u64,
) -> Result<()> {
    ensure!(
        model::is_downloaded(engine, model),
        "{} isn't downloaded",
        model.name
    );
    for d in &engine.devices {
        ensure!(
            Path::new(d).exists(),
            "{} can't run here: this machine has no {d}",
            engine.name
        );
    }
    let env = variables(engine, model, choice, api_key, memory_gib)?;
    stop()?;
    if unit::keeps_cache(engine, choice) {
        model::prepare_cache(Path::new(MODELS), &engine.id, true)?;
    }
    let env_path = Path::new(RUN).join("second/env");
    system::write_file(&env_path, unit::env_file(&env).as_bytes(), 0o400)?;
    chown(&env_path, Some(ENGINE_ID), Some(ENGINE_ID))?;
    for dir in [RUN, &format!("{RUN}/second")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o711))?;
    }
    let quadlet = quadlet(engine, model, choice, &env, &env_path.to_string_lossy())?;
    system::write_file(&unit_file(), quadlet.as_bytes(), 0o644)?;
    run(as_engine_user("systemctl").args(["--user", "daemon-reload"]))?;
    let _ = run(as_engine_user("systemctl").args(["--user", "reset-failed", &service()]));
    run(as_engine_user("systemctl").args(["--user", "start", "--no-block", &service()]))
        .with_context(|| format!("{} didn't start", engine.name))?;
    Ok(())
}

fn service() -> String {
    format!("{CONTAINER}.service")
}

fn unit_file() -> std::path::PathBuf {
    Path::new(QUADLETS).join(format!("{CONTAINER}.container"))
}

/// Whether its container is there and at work, or being tried again.
pub fn is_running() -> bool {
    let state = as_engine_user("systemctl")
        .args(["--user", "is-active", &service()])
        .output();
    state.is_ok_and(|o| {
        matches!(
            String::from_utf8_lossy(&o.stdout).trim(),
            "active" | "activating"
        )
    })
}

pub fn stop() -> Result<()> {
    if unit_file().exists() && is_running() {
        run(as_engine_user("systemctl").args(["--user", "stop", &service()]))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn shipped(id: &str) -> Engine {
        let file =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../engines/{id}.json"));
        Engine::parse(&fs::read_to_string(file).unwrap()).unwrap()
    }

    #[test]
    fn it_has_its_own_place_and_dies_first() {
        for id in ["halogen", "llama"] {
            let e = shipped(id);
            let m = e.models.iter().find(|m| m.writes()).unwrap();
            let c = choice(&e, m, 32768);
            assert_eq!(context(&e, &c), Some(32768), "{id}");
            let env = variables(&e, m, &c, "key", 128).unwrap();
            assert_eq!(env["GPU_MAX_HW_QUEUES"], "2");
            let u = quadlet(&e, m, &c, &env, "/run/halos/second/env").unwrap();
            assert!(u.contains("ContainerName=halos-engine-second\n"), "{u}");
            let port = format!("PublishPort=127.0.0.1:8741:{}\n", e.port);
            assert!(u.contains(&port), "{u}");
            let oom = u.find("PodmanArgs=--oom-score-adj=800\n").unwrap();
            assert!(oom < u.find("[Service]").unwrap(), "{u}");
        }
    }

    #[test]
    fn a_voice_has_no_conversations_to_set() {
        let e = shipped("halogen");
        let mut m = e.models[0].clone();
        m.format = crate::engine::Format::Loom;
        m.tags = vec![crate::engine::SPEECH.to_owned()];
        assert!(choice(&e, &m, 32768).settings.is_empty());
    }
}
