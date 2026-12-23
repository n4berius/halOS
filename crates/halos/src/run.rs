//! Installs, starts and stops engines.

use std::fs;
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

use crate::engine::{self, Engine};
use crate::system::{self, ENGINE_ID, MODELS, QUADLETS, RUN, as_engine_user, run};
use crate::{config, model, unit, vault};

fn service() -> String {
    format!("{}.service", unit::NAME)
}

pub fn find(id: &str) -> Result<Engine> {
    engine::load_all(&system::engine_dirs())
        .into_iter()
        .find(|e| e.id == id)
        .with_context(|| format!("there is no engine {id}. See: halos engine list"))
}

/// Keeps an engine file the user brought, in place of the one halOS came with.
pub fn add(file: &Path) -> Result<Engine> {
    let text = fs::read_to_string(file)?;
    let e = Engine::parse(&text)?;
    config::load()?; // fails while the encrypted area is locked
    let to = Path::new(system::ADDED_ENGINES).join(format!("{}.json", e.id));
    system::write_file(&to, text.as_bytes(), 0o644)?;
    Ok(e)
}

pub fn has_image(e: &Engine) -> bool {
    run(as_engine_user("podman").args(["image", "exists", &e.image])).is_ok()
}

/// Downloads the engine's container.
pub fn install(e: &Engine) -> Result<()> {
    if has_image(e) {
        println!("{} {} is already installed", e.name, e.version);
        return Ok(());
    }
    println!("Downloading {} {}", e.name, e.version);
    let ok = as_engine_user("podman")
        .args(["pull", &e.image])
        .status()?
        .success();
    ensure!(ok, "the download of {} failed", e.name);
    Ok(())
}

pub fn start(id: &str) -> Result<()> {
    let e = find(id)?;
    let mut conf = config::load()?;
    let choice = conf.engines.get(id).cloned().unwrap_or_default();
    let m = unit::chosen_model(&e, &choice)?;
    if let Some(m) = m {
        ensure!(
            model::is_downloaded(m),
            "{} isn't downloaded yet. Download it with: sudo halos model pull {id} {}",
            m.name,
            m.id
        );
    }
    for d in &e.devices {
        ensure!(
            Path::new(d).exists(),
            "{} can't run here: this machine has no {d}, which it needs for the GPU",
            e.name
        );
    }
    if conf.api_key.is_empty() {
        conf.api_key = format!("halos-{}", system::random_hex(24)?);
        config::save(&conf)?;
    }
    let env = unit::variables(&e, m, &choice, &conf.api_key, system::memory_gib())?;

    stop_running()?;
    install(&e)?;
    // In memory, because it holds the API key. Podman reads it as the engine account.
    let env_path = Path::new(RUN).join("engine/env");
    system::write_file(&env_path, unit::env_file(&env).as_bytes(), 0o400)?;
    chown(&env_path, Some(ENGINE_ID), Some(ENGINE_ID))?;
    for dir in [RUN, &format!("{RUN}/engine")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o711))?;
    }
    let quadlet = unit::quadlet(&e, m, &env_path.to_string_lossy())?;
    system::write_file(
        &Path::new(QUADLETS).join(format!("{}.container", unit::NAME)),
        quadlet.as_bytes(),
        0o644,
    )?;
    run(as_engine_user("systemctl").args(["--user", "daemon-reload"]))?;
    run(as_engine_user("systemctl").args(["--user", "start", &service()])).with_context(|| {
        format!(
            "{} didn't start. See why with: sudo halos engine logs",
            e.name
        )
    })?;
    if e.api_key_env.is_some() {
        run(Command::new("firewall-cmd").arg(format!("--add-port={}/tcp", e.port)))?;
    }
    conf.active = Some(e.id.clone());
    config::save(&conf)?;
    wait_until_healthy(&e)
}

fn healthy(e: &Engine) -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    agent
        .get(format!("http://127.0.0.1:{}{}", e.port, e.health.path))
        .call()
        .is_ok()
}

fn is_running() -> bool {
    let state = as_engine_user("systemctl")
        .args(["--user", "is-active", &service()])
        .output();
    // "activating" is also the wait between a crash and the next try.
    state.is_ok_and(|o| {
        matches!(
            String::from_utf8_lossy(&o.stdout).trim(),
            "active" | "activating"
        )
    })
}

fn wait_until_healthy(e: &Engine) -> Result<()> {
    println!(
        "Starting {}. Loading a large model takes a few minutes.",
        e.name
    );
    let end = Instant::now() + Duration::from_secs(e.health.timeout_s);
    while Instant::now() < end {
        if healthy(e) {
            println!("{} is running on port {}", e.name, e.port);
            return Ok(());
        }
        if !is_running() {
            bail!("{} stopped. See why with: sudo halos engine logs", e.name);
        }
        std::thread::sleep(Duration::from_secs(2));
    }
    bail!(
        "{} is still not answering after {} minutes. See: sudo halos engine logs",
        e.name,
        e.health.timeout_s / 60
    )
}

fn stop_running() -> Result<()> {
    if Path::new(QUADLETS)
        .join(format!("{}.container", unit::NAME))
        .exists()
        && is_running()
    {
        run(as_engine_user("systemctl").args(["--user", "stop", &service()]))?;
    }
    Ok(())
}

/// Stops the engine, and keeps it stopped after a restart.
pub fn stop() -> Result<()> {
    let mut conf = config::load()?;
    stop_running()?;
    if let Some(e) = conf.active.take().and_then(|id| find(&id).ok()) {
        let _ = run(Command::new("firewall-cmd").arg(format!("--remove-port={}/tcp", e.port)));
    }
    config::save(&conf)
}

pub fn status() -> Result<String> {
    let conf = config::load()?;
    let Some(id) = conf.active else {
        return Ok("No engine is running".into());
    };
    let e = find(&id)?;
    Ok(if healthy(&e) {
        format!("{} is running on port {}", e.name, e.port)
    } else if is_running() {
        format!("{} is starting", e.name)
    } else {
        format!(
            "{} has stopped. See why with: sudo halos engine logs",
            e.name
        )
    })
}

pub fn logs() -> Result<()> {
    Command::new("journalctl")
        .args(["--no-pager", "-n", "200", "-o", "short-iso"])
        .arg(format!("_SYSTEMD_USER_UNIT={}", service()))
        .status()?;
    Ok(())
}

/// Early at every start: opens the encrypted area and mounts the models.
pub fn boot() -> Result<()> {
    fs::create_dir_all(RUN)?;
    let models = mount_models();
    let vault = vault::open_with_tpm();
    models.and(vault)
}

fn mount_models() -> Result<()> {
    if !system::is_mounted(MODELS) {
        fs::create_dir_all(MODELS)?;
        run(Command::new("mount").args([
            "-o",
            "nodev,nosuid,noexec",
            "/dev/disk/by-partlabel/halos-models",
            MODELS,
        ]))?;
    }
    chown(MODELS, Some(ENGINE_ID), Some(ENGINE_ID))?;
    let _ = run(Command::new("restorecon").arg(MODELS));
    Ok(())
}

/// Later at every start: starts the engine the user had running.
pub fn autostart() -> Result<()> {
    match config::load()?.active {
        Some(id) => start(&id),
        None => {
            println!("No engine is set to start");
            Ok(())
        }
    }
}
