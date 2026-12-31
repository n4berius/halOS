//! Installs, starts and stops engines.

use std::fs;
use std::os::unix::fs::{PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};

use crate::engine::{self, Engine};
use crate::remember::{self, Report, Setup};
use crate::system::{self, ENGINE_ID, MODELS, QUADLETS, RUN, SECURE, as_engine_user, run};
use crate::{
    adapters, config, fallback, firmware, live, loom, model, parts, power, said, second, unit,
    vault, versions,
};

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

/// An admin uninstalled it: halOS's own starts, such as at power-on, don't bring it back.
fn still_wanted(conf: &config::Config, e: &Engine) -> Result<()> {
    ensure!(
        !conf.uninstalled.contains(&e.id),
        "{} was uninstalled. An admin can install it again under Engines",
        e.name
    );
    Ok(())
}

pub fn start(id: &str) -> Result<()> {
    start_with(id, false, &AtomicBool::new(false))
}

/// `once`: give up when it crashes the first time, because there is something else to start.
pub fn start_with(id: &str, once: bool, ran: &AtomicBool) -> Result<()> {
    // One who waits for an earlier start to be over leaves it alone from now on.
    note_starter(&starter_file(), &me());
    // Until the container runs, this start says nothing about the engine's files. See never_ran.
    if let Err(e) = system::write_file(&unstarted_file(), b"", 0o600) {
        eprintln!("halos: couldn't note that the engine is starting: {e:#}");
    }
    let e = find(id)?;
    let mut conf = config::load()?;
    still_wanted(&conf, &e)?;
    let mut choice = conf.engines.get(id).cloned().unwrap_or_default();
    // Gone while the IOMMU is off. The main model works without it.
    if e.npu.is_some() && !choice.npu_models.is_empty() && !e.npu_reachable() {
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
    unit::check_adapters(&e, m, &env, &on)?;

    install(&e)?;
    // The download can take long, and it may have been uninstalled meanwhile.
    still_wanted(&config::load()?, &e)?;
    // Before the engine that runs is stopped: it may be a newer start's.
    goes_on(&starter_file(), &me())?;
    // The first model gets the memory first. The web service brings the second one back.
    if let Err(e) = second::stop() {
        eprintln!("halos: couldn't stop the second model: {e:#}");
    }
    stop_running()?;
    model::prepare_cache(Path::new(MODELS), id, unit::keeps_cache(&e, &choice))?;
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
        adapters::place(models, &folder, &e, m, &on)?;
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
    goes_on(&starter_file(), &me())?;
    if let Err(why) = run(as_engine_user("systemctl").args(["--user", "start", &service()])) {
        eprintln!("halos: {why:#}");
        bail!(
            "{} didn't start. Its log says why: see the web page, or run: sudo halos engine logs",
            e.name
        );
    }
    // Stopped while the container was coming up: that stop may have found nothing to stop yet.
    if stopped(&starter_file()) {
        stop_running()?;
        bail!(STOPPED);
    }
    goes_on(&starter_file(), &me())?;
    ran.store(true, Ordering::Relaxed);
    let _ = fs::remove_file(unstarted_file());
    // Read again: an admin may have changed something while this start went on, and saving what
    // was read before it would undo that.
    let mut conf = config::load()?;
    conf.active = Some(e.id.clone());
    config::save(&conf)?;
    wait_until_healthy(&e, once)
}

/// How halOS asks an engine or an add-on something. Their network has no way out, so what they
/// answer is the answer: halOS goes to no other address they name.
pub fn to_container(timeout: Duration) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .proxy(None)
        .max_redirects(0)
}

pub fn healthy(e: &Engine) -> bool {
    let agent: ureq::Agent = to_container(Duration::from_secs(5)).build().into();
    let mut ask = agent.get(format!("http://127.0.0.1:{}{}", e.port, e.health.path));
    if e.id == crate::searxng::ID {
        let (name, value) = crate::searxng::ASKS_AS;
        ask = ask.header(name, value);
    }
    ask.call().is_ok_and(|answer| answer.status().is_success())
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
    // Noted first: a start that still downloads or loads, such as the one at power-on, ends
    // without starting anything.
    note_starter(&starter_file(), STOP);
    // And the settings: one who waits for this start reads them as soon as the container is gone.
    let before = config::load()?;
    let mut conf = before.clone();
    conf.stop();
    config::save(&conf)?;
    if let Err(why) = stop_running() {
        // It still runs, so it is set to run as it was. Read again, so that what an admin changed
        // meanwhile stays.
        let mut conf = config::load()?;
        if conf.active.is_none() {
            conf.active = before.active;
            conf.last = before.last;
        }
        config::save(&conf)?;
        return Err(why);
    }
    Ok(())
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
        let part = parts::find("halos-models")?.context("there is no disk for models")?;
        run(Command::new("mount")
            .args(["-o", "nodev,nosuid,noexec"])
            .arg(part)
            .arg(MODELS))?;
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
    let (back_to, steps) = plan(&conf, &tried).unwrap_or_else(|why| {
        eprintln!("halos: {why:#}");
        (None, Vec::new())
    });
    let since = now();
    let ran = AtomicBool::new(false);
    let Err(why) = start_with(id, !steps.is_empty(), &ran) else {
        return Ok(());
    };
    // Somebody stopped it or started another meanwhile: nothing went wrong here.
    if started_by_another() {
        println!("The engine was stopped or started anew meanwhile");
        return Ok(());
    }
    // Only an engine that ran says something about its settings and files: what halOS found
    // before that, such as a missing device, stays for its owner to put right. Slow is not
    // failed: one that still loads is left alone. And what somebody stopped or chose meanwhile
    // stays as they have it.
    if !ran.load(Ordering::Relaxed) || (is_running() && !restarted()) || !still_ours(&tried) {
        return Err(why);
    }
    // An app's request doesn't load these settings by itself from here on.
    if let Err(e) = remember::change(secure, |r| r.did_not_start(id, &tried.choice)) {
        eprintln!("halos: {e:#}");
    }
    if steps.is_empty() {
        return Err(why);
    }
    let mut report = Report {
        at: now(),
        failed: tried.clone(),
        // Read now, before anything else writes to the log.
        why: said(id, since, &why),
        running: None,
        went_back_to: None,
    };
    stop_running()?;
    let count = steps.len();
    for (n, step) in steps.into_iter().enumerate() {
        if !still_ours(&tried) {
            remember::change(secure, |r| r.report = None)?;
            return Err(why);
        }
        eprintln!("{why:#}. Starting what worked before instead.");
        let mut conf = config::load()?;
        let mut all = adapters::load(secure)?;
        // Noted before it is tried: a machine that is turned off meanwhile still knows.
        let aside = system::random_hex(6)?;
        remember::change(secure, |r| {
            r.stash(id, &tried.choice);
            if let Some(c) = conf.engines.get(&step.setup.engine) {
                r.stash(&step.setup.engine, c);
            }
            if !step.own {
                r.set_aside(&conf, &step.setup.engine, &step.setup.choice, aside, now());
            }
            r.report = Some(Report {
                running: Some(step.setup.clone()),
                ..report.clone()
            });
        })?;
        let swapped = back_to.as_ref().filter(|_| step.own).and_then(|version| {
            versions::try_previous(secure, &system::engine_dirs(), id)
                .map(|tried| (tried, version.clone()))
                .map_err(|e| eprintln!("halos: {e:#}"))
                .ok()
        });
        let undo = fallback::apply(&mut conf, &mut all, &step.setup);
        config::save(&conf)?;
        adapters::save(secure, &all)?;
        let once = n + 1 < count;
        let failed = start_with(&step.setup.engine, once, &AtomicBool::new(false)).err();
        let Some(failed) = failed else {
            if let Some((_, version)) = swapped {
                versions::keep_previous(secure, id);
                report.went_back_to = Some(version);
            }
            report.running = Some(step.setup);
            break;
        };
        eprintln!("{failed:#}");
        // Somebody else started the engine meanwhile: everything is theirs now.
        if started_by_another() {
            remember::change(secure, |r| r.report = None)?;
            return Err(why);
        }
        let ours = still_ours(&step.setup);
        if ours {
            stop_running()?;
        }
        if let Some((tried_version, _)) = swapped {
            versions::undo_previous(secure, id, tried_version)?;
        }
        let mut conf = config::load()?;
        let mut all = adapters::load(secure)?;
        fallback::undo(&mut conf, &mut all, undo);
        config::save(&conf)?;
        adapters::save(secure, &all)?;
        if !ours {
            remember::change(secure, |r| r.report = None)?;
            return Err(why);
        }
    }
    let ran = report.running.is_some();
    remember::change(secure, |r| r.report = Some(report))?;
    if ran { Ok(()) } else { Err(why) }
}

/// What to try if a start of `tried` doesn't work, and the earlier engine version it goes with.
fn plan(conf: &config::Config, tried: &Setup) -> Result<(Option<String>, Vec<fallback::Step>)> {
    let secure = Path::new(SECURE);
    let e = find(&tried.engine)?;
    let old = versions::previous(secure, &e.id)
        .map(|(old, _)| old.with_models(added_models(secure, &e.id)))
        .filter(has_image);
    remember::change(secure, |r| {
        r.sync(conf, now());
        let back_to = tried
            .choice
            .model
            .as_deref()
            .and_then(|m| fallback::back_to(r, &e.id, m, &e.version))
            .filter(|v| old.as_ref().is_some_and(|o| o.version == *v));
        let old = back_to.as_ref().and(old.as_ref());
        let steps = fallback::plan(r, tried, &e.version, back_to.is_some(), |s| {
            // What an admin uninstalled doesn't come back by itself.
            !conf.uninstalled.contains(&s.engine)
                && match old {
                    // The same model is started with the version before.
                    Some(old) if s.engine == e.id && s.choice.model == tried.choice.model => {
                        startable_on(old, s)
                    }
                    _ => find(&s.engine).is_ok_and(|e| startable_on(&e, s)),
                }
        });
        (back_to, steps)
    })
}

/// Why the engine didn't start, in words for the web page: what its log says, else what halOS found.
fn said(id: &str, since: u64, why: &anyhow::Error) -> String {
    let log = Command::new("journalctl")
        .args(["--no-pager", "-n", "200", "-o", "cat", "--since"])
        .arg(format!("@{since}"))
        .arg(format!("_SYSTEMD_USER_UNIT={}", service()))
        .output();
    let log = log.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let own = said::own_words(&log.unwrap_or_default(), unit::NAME, 40);
    find(id)
        .ok()
        .and_then(|e| said::stopped(&e.name, &own))
        .unwrap_or_else(|| without_commands(&format!("{why:#}")))
}

/// Without what to type at a terminal, which means nothing on a web page.
fn without_commands(why: &str) -> String {
    let cut = [
        ". See why with:",
        " See why with:",
        ". Download it with:",
        ". See:",
    ];
    let end = cut.iter().filter_map(|c| why.find(c)).min();
    end.map_or_else(|| why.to_owned(), |end| format!("{}.", &why[..end]))
}

fn starter_file() -> PathBuf {
    Path::new(RUN).join("starter")
}

/// What the starter file says after a stop.
const STOP: &str = "stopped";
const STOPPED: &str = "The engine was stopped while it was starting";

fn me() -> String {
    std::process::id().to_string()
}

/// Notes who started the engine last, or that it was stopped since.
fn note_starter(file: &Path, who: &str) {
    if let Err(e) = system::write_file(file, who.as_bytes(), 0o600) {
        eprintln!("halos: couldn't note who started the engine: {e:#}");
    }
}

fn stopped(file: &Path) -> bool {
    fs::read_to_string(file).is_ok_and(|by| by == STOP)
}

/// Ends a start that was overtaken by a stop, or by a start in another process.
fn goes_on(file: &Path, me: &str) -> Result<()> {
    ensure!(!stopped(file), STOPPED);
    ensure!(
        fs::read_to_string(file).map_or(true, |by| by == me),
        "The engine was started anew meanwhile"
    );
    Ok(())
}

/// Who started the engine last: this process, or another one since.
fn started_by_another() -> bool {
    fs::read_to_string(starter_file()).is_ok_and(|by| by != me())
}

fn unstarted_file() -> PathBuf {
    Path::new(RUN).join("unstarted")
}

/// Whether the last start on this machine ended, or still is, before its container ran. An engine
/// that is down then says nothing about an update that it never tried.
pub fn never_ran() -> bool {
    unstarted_file().exists()
}

/// Whether the engine is still set up as this run left it, so that it may go on.
fn still_ours(setup: &Setup) -> bool {
    !started_by_another() && config::load().is_ok_and(|c| fallback::in_place(&c, setup))
}

/// Whether a setup can be started now on this version of its engine, without downloading anything.
fn startable_on(e: &Engine, s: &Setup) -> bool {
    let check = || -> Result<()> {
        let m = unit::chosen_model(e, &s.choice)?;
        for m in m.into_iter().chain(e.npu_files_for(&s.choice.npu_models)?) {
            ensure!(model::is_downloaded(e, m), "not downloaded");
        }
        let there = unit::devices(e, &s.choice)
            .iter()
            .all(|d| Path::new(d).exists());
        ensure!(there && has_image(e), "not installed");
        unit::variables(e, m, &s.choice, "", system::memory_gib())?;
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
    fn a_stop_ends_a_start_that_is_under_way() {
        let file = std::env::temp_dir().join(format!("halos-starter-{}", std::process::id()));
        note_starter(&file, "1");
        assert!(goes_on(&file, "1").is_ok());
        note_starter(&file, STOP);
        assert_eq!(goes_on(&file, "1").unwrap_err().to_string(), STOPPED);
        // A start after the stop is its own again, and the one before stays ended.
        note_starter(&file, "2");
        assert!(goes_on(&file, "2").is_ok());
        assert!(goes_on(&file, "1").is_err());
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn what_to_type_at_a_terminal_is_left_out_on_the_web() {
        assert_eq!(
            without_commands("Halogen stopped. See why with: sudo halos engine logs"),
            "Halogen stopped."
        );
        assert_eq!(
            without_commands("X isn't downloaded yet. Download it with: sudo halos model pull a b"),
            "X isn't downloaded yet."
        );
        assert_eq!(without_commands("no memory"), "no memory");
    }

    #[test]
    fn the_top_speed_is_the_last_one() {
        let low = "0: 1000Mhz *\n1: 1500Mhz\n2: 2000Mhz \n";
        assert_eq!(top_speed(low), Some("2"));
        assert!(!at_top_speed(low));
        assert!(at_top_speed("0: 1000Mhz\n1: 2000Mhz *\n"));
        assert!(!at_top_speed("0: 1000Mhz *\n1: 2000Mhz *\n"));
        assert_eq!(top_speed(""), None);
    }

    #[test]
    fn a_container_is_asked_at_its_own_address_only() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        other.set_nonblocking(true).unwrap();
        let engine = TcpListener::bind("127.0.0.1:0").unwrap();
        let to = format!("http://{}/", other.local_addr().unwrap());
        let at = format!("http://{}/health", engine.local_addr().unwrap());
        let answers = std::thread::spawn(move || {
            let (mut c, _) = engine.accept().unwrap();
            let _ = c.read(&mut [0; 1024]);
            let answer =
                "HTTP/1.1 302 Found\r\nContent-Length: 0\r\nConnection: close\r\nLocation: ";
            write!(c, "{answer}{to}\r\n\r\n").unwrap();
        });
        let agent: ureq::Agent = to_container(Duration::from_secs(5)).build().into();
        let answer = agent.get(&at).call().unwrap();
        assert_eq!(answer.status().as_u16(), 302);
        assert!(other.accept().is_err(), "nothing went to the other address");
        answers.join().unwrap();
    }
}
