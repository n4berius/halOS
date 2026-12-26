//! Installs, starts and stops engines.

use std::fs;
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};

use crate::engine::{self, Engine};
use crate::remember::{self, Report, Setup};
use crate::system::{self, ENGINE_ID, MODELS, QUADLETS, RUN, SECURE, as_engine_user, run};
use crate::{adapters, config, fallback, firmware, live, loom, model, power, unit, vault};

fn service() -> String {
    format!("{}.service", unit::NAME)
}

pub fn find(id: &str) -> Result<Engine> {
    let mut all: Vec<Engine> = engine::load_all(&system::engine_dirs())
        .into_iter()
        .map(|e| {
            let added = added_models(Path::new(system::SECURE), &e.id);
            e.with_models(added)
        })
        .collect();
    engine::share_loom(&mut all);
    all.into_iter()
        .find(|e| e.id == id)
        .with_context(|| format!("there is no engine {id}. See: halos engine list"))
}

fn added_models_file(secure: &Path, engine: &str) -> std::path::PathBuf {
    secure.join("models").join(format!("{engine}.json"))
}

/// Models the user added to an engine, such as one from Hugging Face.
pub fn added_models(secure: &Path, engine: &str) -> Vec<engine::Model> {
    let Ok(text) = fs::read_to_string(added_models_file(secure, engine)) else {
        return vec![];
    };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        eprintln!("halos: the list of added models is damaged: {e}");
        vec![]
    })
}

pub fn save_added_models(secure: &Path, engine: &str, models: &[engine::Model]) -> Result<()> {
    system::write_file(
        &added_models_file(secure, engine),
        &serde_json::to_vec_pretty(models)?,
        0o600,
    )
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
    start_with(id, false)
}

/// `once`: give up when it crashes the first time, because there is something else to start.
pub fn start_with(id: &str, once: bool) -> Result<()> {
    let e = find(id)?;
    let mut conf = config::load()?;
    let mut choice = conf.engines.get(id).cloned().unwrap_or_default();
    // Gone while the IOMMU is off. The main model works without it.
    if let Some(npu) = &e.npu
        && !choice.npu_models.is_empty()
        && !npu.devices.iter().all(|d| Path::new(d).exists())
    {
        println!(
            "The NPU isn't available now, so {} starts without its models",
            e.name
        );
        choice.npu_models.clear();
    }
    let m = unit::chosen_model(&e, &choice)?;
    for m in m.into_iter().chain(e.npu_files_for(&choice.npu_models)?) {
        ensure!(
            model::is_downloaded(&e, m),
            "{} isn't downloaded yet. Download it with: sudo halos model pull {id} {}",
            m.name,
            m.id
        );
    }
    for d in unit::devices(&e, &choice) {
        ensure!(
            Path::new(&d).exists(),
            "{} can't run here: this machine has no {d}, which it needs",
            e.name
        );
    }
    if conf.api_key.is_empty() {
        conf.api_key = format!("halos-{}", system::random_hex(24)?);
        config::save(&conf)?;
    }
    let mut env = unit::variables(&e, m, &choice, &conf.api_key, system::memory_gib())?;
    if let Some(m) = m {
        loom::name_preset(&mut env, &e, Some(m), &choice, &model::folder(&e, m));
    }
    let all = adapters::load(Path::new(SECURE))?;
    let on = adapters::on_for(&all, &e, m);
    unit::check_adapters(&e, &env, &on)?;

    install(&e)?;
    stop_running()?;
    let cache = unit::keeps_cache(&e, &choice);
    model::prepare_cache(Path::new(MODELS), id, cache)?;
    if cache {
        let dir = model::cache_dir(Path::new(MODELS), id);
        chown(dir, Some(ENGINE_ID), Some(ENGINE_ID))?;
    }
    let npu_on = !choice.npu_models.is_empty();
    fabric_clock(npu_on && e.npu.as_ref().is_some_and(|n| n.hold_fabric_clock))?;
    // In memory, because it holds the API key. Podman reads it as the engine account.
    let env_path = Path::new(RUN).join("engine/env");
    system::write_file(&env_path, unit::env_file(&env).as_bytes(), 0o400)?;
    chown(&env_path, Some(ENGINE_ID), Some(ENGINE_ID))?;
    for dir in [RUN, &format!("{RUN}/engine")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o711))?;
    }
    if let Some(m) = m {
        let models = Path::new(MODELS);
        let folder = model::folder_in(models, &e, m);
        adapters::place(models, &folder, &e, &on)?;
        if folder.join("adapters").is_dir() {
            run(Command::new("chown")
                .args(["-R", "-h", &format!("{ENGINE_ID}:{ENGINE_ID}")])
                .arg(folder.join("adapters")))?;
        }
    }
    let quadlet = unit::quadlet(&e, m, &choice, &env, &env_path.to_string_lossy(), &on)?;
    system::write_file(
        &Path::new(QUADLETS).join(format!("{}.container", unit::NAME)),
        quadlet.as_bytes(),
        0o644,
    )?;
    run(as_engine_user("systemctl").args(["--user", "daemon-reload"]))?;
    // All engines share this unit, and systemd counts its starts: a model that failed three times would
    // block the next one. This start was asked for, so count from zero. A unit systemd doesn't
    // know yet has nothing to forget, and says so.
    let _ = run(as_engine_user("systemctl").args(["--user", "reset-failed", &service()]));
    if let Err(why) = run(as_engine_user("systemctl").args(["--user", "start", &service()])) {
        eprintln!("halos: {why:#}");
        bail!(
            "{} didn't start. Its log says why: see the web page, or run: sudo halos engine logs",
            e.name
        );
    }
    conf.active = Some(e.id.clone());
    config::save(&conf)?;
    wait_until_healthy(&e, once)
}

pub fn healthy(e: &Engine) -> bool {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    agent
        .get(format!("http://127.0.0.1:{}{}", e.port, e.health.path))
        .call()
        .is_ok()
}

pub fn is_running() -> bool {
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

/// It crashed, and systemd starts it again. The count starts anew with each start that was asked for.
fn restarted() -> bool {
    let shown = as_engine_user("systemctl")
        .args(["--user", "show", &service(), "-p", "SubState,NRestarts"])
        .output();
    shown.is_ok_and(|o| {
        let text = String::from_utf8_lossy(&o.stdout);
        text.lines().any(|l| {
            l == "SubState=auto-restart"
                || l.strip_prefix("NRestarts=")
                    .is_some_and(|n| n.parse::<u32>().is_ok_and(|n| n > 0))
        })
    })
}

fn wait_until_healthy(e: &Engine, once: bool) -> Result<()> {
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
        if !is_running() || (once && restarted()) {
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

/// Holds the clock between the GPU, the NPU and memory at its top speed, or lets it go. AMD's driver
/// lists the speeds slowest first.
fn fabric_clock(hold: bool) -> Result<()> {
    let mut held = false;
    for card in fs::read_dir("/sys/class/drm")
        .into_iter()
        .flatten()
        .flatten()
    {
        let device = card.path().join("device");
        let (level, speeds) = (
            device.join("power_dpm_force_performance_level"),
            device.join("pp_dpm_fclk"),
        );
        if !card.file_name().to_string_lossy().starts_with("card") || !speeds.exists() {
            continue;
        }
        if !hold {
            if fs::read_to_string(&level)?.trim() == "manual" {
                fs::write(&level, "auto")?;
            }
            continue;
        }
        let text = fs::read_to_string(&speeds)?;
        let top = top_speed(&text).context("the GPU lists no clock speeds")?;
        fs::write(&level, "manual")?;
        fs::write(&speeds, top)?;
        let end = Instant::now() + Duration::from_secs(30);
        while !at_top_speed(&fs::read_to_string(&speeds)?) {
            ensure!(
                Instant::now() < end,
                "the GPU's fabric clock can't be held, which the NPU needs. Turn the NPU off, or \
                 install the newest firmware from the machine's maker"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        held = true;
    }
    ensure!(
        held || !hold,
        "this GPU's fabric clock can't be held, which the NPU needs"
    );
    Ok(())
}

fn top_speed(speeds: &str) -> Option<&str> {
    speeds
        .trim()
        .lines()
        .last()?
        .split_once(':')
        .map(|l| l.0.trim())
}

/// The speed in use has a star. Only the last one may.
fn at_top_speed(speeds: &str) -> bool {
    speeds.matches('*').count() == 1 && speeds.trim().ends_with('*')
}

/// Stops the container without forgetting that the user wants it.
pub fn stop_running() -> Result<()> {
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
    conf.stop();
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
    let (models, vault) = if live::is_live() {
        (live::boot(), Ok(()))
    } else {
        let models = mount_models();
        // Without one of them its models are missing, and the rest runs on.
        if let Err(e) = crate::drives::mount_all(Path::new(MODELS)) {
            eprintln!("{e:#}");
        }
        live::tidy();
        (models, vault::open_with_tpm())
    };
    // Machines installed before 0.0.4 don't have it. No reason to fail a start either.
    if !live::is_live()
        && let Err(e) = start_menu()
    {
        eprintln!("the start menu couldn't be set up: {e:#}");
    }
    if !live::is_live()
        && let Err(e) = firmware::name_entry()
    {
        eprintln!("the machine's own start menu couldn't be changed: {e:#}");
    }
    // Balanced until the settings can be read. Not having modes is no reason to fail a start.
    let mode = config::load().map(|c| c.power_mode).unwrap_or_default();
    if power::status().modes.contains(&mode) {
        power::set(mode)?;
    }
    models.and(vault)
}

/// The start menu shows for one second otherwise, too short to pick the version before.
fn start_menu() -> Result<()> {
    let ours = fs::read("/usr/share/halos/start-menu.cfg")?;
    let place = Path::new("/boot/grub2/custom.cfg");
    if fs::read(place).is_ok_and(|now| now == ours) {
        return Ok(());
    }
    // /boot is read-only. Only this command sees it writable.
    let copy = "mount -o remount,rw /boot && install -m 644 /usr/share/halos/start-menu.cfg /boot/grub2/custom.cfg";
    run(Command::new("unshare").args(["--mount", "sh", "-c", copy]))?;
    Ok(())
}

pub fn mount_models() -> Result<()> {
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

/// Restarts the running engine, with its newest version and settings.
pub fn restart() -> Result<()> {
    crate::update::cancel(crate::update::Job::Engine)?;
    let active = config::load()?.active.context("no engine is running")?;
    start_or_fall_back(&active)
}

/// Later at every start: starts the engine the user had running.
pub fn autostart() -> Result<()> {
    let conf = config::load()?;
    let Some(id) = conf.active else {
        println!("No engine is set to start");
        return Ok(());
    };
    start_or_fall_back(&id)
}

/// Starts the engine. If it can't, something that worked before starts instead: else the machine
/// would come up with a model that doesn't load at every start.
fn start_or_fall_back(id: &str) -> Result<()> {
    let secure = Path::new(SECURE);
    let conf = config::load()?;
    let tried = fallback::current(&conf, &adapters::load(secure)?, id);
    // Going back is a help, never a reason not to start.
    let steps = find(id)
        .and_then(|e| {
            remember::change(secure, |r| {
                r.sync(&conf, now());
                fallback::plan(r, &tried, &e.version, false, startable)
            })
        })
        .unwrap_or_else(|why| {
            eprintln!("halos: {why:#}");
            Vec::new()
        });
    let Err(why) = start_with(id, !steps.is_empty()) else {
        return Ok(());
    };
    // Slow is not failed: one that still loads is left alone.
    if steps.is_empty() || (is_running() && !restarted()) {
        return Err(why);
    }
    stop_running()?;
    let mut report = Report {
        at: now(),
        failed: tried.clone(),
        why: format!("{why:#}"),
        running: None,
        went_back_to: None,
    };
    for (n, step) in steps.iter().enumerate() {
        eprintln!("{why:#}. Starting what worked before instead.");
        let mut conf = config::load()?;
        let mut all = adapters::load(secure)?;
        let undo = fallback::apply(&mut conf, &mut all, &step.setup);
        config::save(&conf)?;
        adapters::save(secure, &all)?;
        match start_with(&step.setup.engine, n + 1 < steps.len()) {
            Ok(()) => {
                report.running = Some(step.setup.clone());
                break;
            }
            Err(e) => {
                eprintln!("{e:#}");
                stop_running()?;
                let mut conf = config::load()?;
                let mut all = adapters::load(secure)?;
                fallback::undo(&mut conf, &mut all, undo);
                config::save(&conf)?;
                adapters::save(secure, &all)?;
            }
        }
    }
    let ran = report.running.is_some();
    remember::change(secure, |r| {
        r.stash(id, &tried.choice);
        r.report = Some(report);
    })?;
    if ran { Ok(()) } else { Err(why) }
}

/// Whether a setup can be started now, without downloading anything.
fn startable(s: &Setup) -> bool {
    let check = || -> Result<()> {
        let e = find(&s.engine)?;
        let m = unit::chosen_model(&e, &s.choice)?;
        for m in m.into_iter().chain(e.npu_files_for(&s.choice.npu_models)?) {
            ensure!(model::is_downloaded(&e, m), "not downloaded");
        }
        let there = unit::devices(&e, &s.choice)
            .iter()
            .all(|d| Path::new(d).exists());
        ensure!(there && has_image(&e), "not installed");
        unit::variables(&e, m, &s.choice, "", system::memory_gib())?;
        Ok(())
    };
    check().is_ok()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_speed_is_the_last_one() {
        let low = "0: 1000Mhz *\n1: 1500Mhz\n2: 2000Mhz \n";
        assert_eq!(top_speed(low), Some("2"));
        assert!(!at_top_speed(low));
        assert!(at_top_speed("0: 1000Mhz\n1: 2000Mhz *\n"));
        assert!(!at_top_speed("0: 1000Mhz *\n1: 2000Mhz *\n"));
        assert_eq!(top_speed(""), None);
    }
}
