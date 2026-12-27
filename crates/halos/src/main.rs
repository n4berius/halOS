//! halos: runs engines, keeps the encrypted settings, and draws the display's menu.
//!
//! The web UI will do all of this from a browser. Until then it is also the command line.

use halos::{
    config, engine, iommu, live, menu, model, parts, power, remember, run, system, update, vault,
};

use std::path::Path;
use std::process::ExitCode;

use anyhow::{Context, Result, bail, ensure};

const HELP: &str = "\
halos runs AI engines on this machine. Most commands need sudo.

  halos engine list                      the engines, and what each can be set to
  halos engine model <engine> <model>    pick the model an engine runs
  halos engine npu <engine> <model>...   run small models on the NPU too, or off
  halos engine set <engine> NAME=value   change a setting (NAME= goes back to the default)
  halos engine start <engine>            install the engine if needed, and start it
  halos engine stop | status | logs
  halos engine add <file>                add an engine, or a newer version of one, from its file
  halos model list                       the models, and which fit this machine
  halos model pull <engine> <model>      download a model
  halos update                           the version, and whether there is a newer one
  halos update download                  download it, and change nothing yet
  halos update download --unsigned       the same without checking who made it, if halOS lost its keys
  halos update apply ['2026-12-24 03:00']   restart into it, now or at a time
  halos update back                      restart into the version before
  halos iommu [on|off]                   off reads prompts faster, but ends the NPU. Needs a restart
  halos power                            the performance mode, and the watts in use
  halos power <mode>                     low-power, balanced or performance
  halos key                              show the API key apps use
  halos vault status                     whether the encrypted settings are open
  halos vault recovery-key               make a recovery key, and show it once
  halos live                             whether halOS runs from the network, and what it keeps where
  halos live disks                       the disks it could use
  halos live keep                        keep models and settings on a disk, and use it now
  halos live install                     install halOS on this machine
  halos vault unlock                     open the encrypted settings with the recovery key
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match command(&args.iter().map(String::as_str).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("halos: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn command(args: &[&str]) -> Result<()> {
    match args {
        [] | ["help" | "--help" | "-h"] => {
            print!("{HELP}");
            return Ok(());
        }
        ["version" | "--version"] => {
            println!("halOS {}", halos::version());
            return Ok(());
        }
        ["engine", "list"] => return engine_list(),
        ["model", "list"] => return model_list(),
        ["engine", "check", file] => {
            let e = engine::Engine::parse(&std::fs::read_to_string(file)?)?;
            println!("{}: {} {} is valid", file, e.name, e.version);
            return Ok(());
        }
        _ => system::require_root()?,
    }
    match args {
        ["engine", "model", id, model] => {
            let e = run::find(id)?;
            let m = e.model(model)?;
            let mut c = config::load()?;
            let was = c.engines.get(&e.id).cloned().unwrap_or_default();
            let next = remember::change(Path::new(system::SECURE), |r| {
                r.stash(&e.id, &was);
                r.settings(&c, &e.id, &m.id)
            })?;
            // What was set before a model was chosen is meant for the one chosen now.
            let next = next.or_else(|| {
                was.model.is_none().then(|| config::Choice {
                    model: Some(m.id.clone()),
                    ..was.clone()
                })
            });
            // The settings the model had, or else the engine's defaults.
            let next = next.map_or_else(
                || config::Choice {
                    model: Some(m.id.clone()),
                    npu_models: was.npu_models.clone(),
                    ..Default::default()
                },
                |mut next| {
                    next = remember::still_good(&e, next);
                    next.npu_models.retain(|id| {
                        e.npu_model(id)
                            .is_ok_and(|m| halos::model::is_downloaded(&e, m))
                    });
                    next
                },
            );
            c.engines.insert(e.id.clone(), next);
            config::save(&c)?;
            println!("{} will run {} the next time it starts", e.name, m.name);
        }
        ["engine", "npu", id, picked @ ..] if !picked.is_empty() => {
            let e = run::find(id)?;
            let picked: Vec<String> = match picked {
                ["off"] => vec![],
                _ => picked.iter().map(|m| m.to_string()).collect(),
            };
            e.npu_files_for(&picked)?;
            let mut c = config::load()?;
            c.engines.entry(e.id.clone()).or_default().npu_models = picked;
            config::save(&c)?;
            println!("Saved. It takes effect the next time {} starts", e.name);
        }
        ["update"] => print!("{}", update::status(true)?.describe()),
        ["update", "download"] => {
            update::download(false)?;
            println!("Downloaded. Restart into it with: sudo halos update apply");
        }
        ["update", "download", "--unsigned"] => {
            update::download(true)?;
            println!(
                "Downloaded without checking who made it. Restart into it with: sudo halos update apply"
            );
        }
        ["update", "apply"] => update::apply()?,
        ["update", "apply", when] => {
            update::schedule(update::Job::System, when)?;
            println!("The machine restarts into the update at {when}");
        }
        ["update", "back"] => update::back()?,
        ["update", "cancel"] => update::cancel(update::Job::System)?,
        ["engine", "restart"] => run::restart()?,
        ["engine", "restart", when] => {
            update::schedule(update::Job::Engine, when)?;
            println!("The engine restarts at {when}");
        }
        ["engine", "set", id, changes @ ..] if !changes.is_empty() => {
            let e = run::find(id)?;
            let mut c = config::load()?;
            let settings = &mut c.engines.entry(e.id.clone()).or_default().settings;
            for change in changes {
                let (name, value) = change.split_once('=').context("write it as NAME=value")?;
                let s = e.setting(name)?;
                if value.is_empty() {
                    settings.remove(name);
                } else {
                    s.check_value(value)?;
                    settings.insert(name.into(), value.into());
                }
            }
            config::save(&c)?;
            println!("Saved. It takes effect the next time {} starts", e.name);
        }
        ["engine", "install", id] => {
            run::install(&run::find(id)?)?;
            wanted(id)?;
        }
        ["engine", "start", id] => {
            wanted(id)?;
            run::start(id)?;
        }
        ["engine", "add", file] => {
            let e = run::add(Path::new(file))?;
            println!(
                "Added {} {}. It is used the next time it starts",
                e.name, e.version
            );
        }
        ["engine", "stop"] => run::stop()?,
        ["engine", "status"] => println!("{}", run::status()?),
        ["engine", "logs"] => run::logs()?,
        ["engine", "autostart"] => run::autostart()?,
        ["model", "pull", engine, model] => {
            // The engine file is read first: only root can read the ones in the encrypted area.
            let e = run::find(engine)?;
            let m = e.any_model(model)?;
            ensure!(
                system::is_mounted(system::MODELS),
                "the models disk isn't mounted"
            );
            system::become_engine_user()?;
            model::pull(&e, m, model::HUGGING_FACE)
                .context("the download didn't finish. Run it again to continue")?;
        }
        ["power"] => println!("{}", serde_json::to_string_pretty(&power::status())?),
        ["power", mode] => {
            let mode = power::Mode::parse(mode)?;
            let mut c = config::load()?;
            power::set(mode)?;
            c.power_mode = mode;
            config::save(&c)?;
            println!("The machine runs in {} mode", mode.name());
        }
        ["iommu"] => println!("{}", serde_json::to_string_pretty(&iommu::status()?)?),
        ["iommu", choice @ ("on" | "off")] => {
            iommu::set(*choice == "off")?;
            println!("The machine starts with the IOMMU {choice} from its next restart on");
        }
        ["iommu", "restart"] => iommu::restart()?,
        ["key"] => {
            let key = config::load()?.api_key;
            ensure!(
                !key.is_empty(),
                "the key is made when an engine first starts"
            );
            println!("{key}");
        }
        ["vault", "status"] => println!(
            "{}",
            match vault::state() {
                vault::State::Open => "open",
                vault::State::Locked => "locked",
                vault::State::Missing => "missing",
            }
        ),
        ["vault", "recovery-key"] => {
            let key = vault::new_recovery_key()?;
            println!("{key}");
            eprintln!(
                "\nKeep this somewhere safe, away from this machine. It is not shown again, and\n\
                 any earlier recovery key no longer works."
            );
        }
        ["vault", "unlock"] => {
            eprintln!("Type or paste the recovery key, then press Enter.");
            let mut key = String::new();
            std::io::stdin().read_line(&mut key)?;
            vault::open_with_key(&key)?;
            println!("open");
        }
        ["live"] => println!("{}", serde_json::to_string_pretty(&live::status())?),
        ["live", "disks"] => println!("{}", serde_json::to_string_pretty(&live::disks()?)?),
        ["live", "keep"] => live::keep(None)?,
        ["live", "keep", answers] => live::keep(Some(answers))?,
        ["live", "install"] => live::install(None)?,
        ["live", "install", answers] => live::install(Some(answers))?,
        // For live-disk: where the USB drive's own halOS image is, if it has one.
        ["live", "stick-image"] => {
            if let Some(part) = parts::stick_image()? {
                println!("{}", part.display());
            }
        }
        ["boot"] => run::boot()?,
        ["menu"] => menu::show()?,
        _ => bail!("I don't know that command. See: halos help"),
    }
    Ok(())
}

/// Somebody asked for this engine by name, so it may be downloaded and started again.
fn wanted(id: &str) -> Result<()> {
    let mut c = config::load()?;
    if c.uninstalled.remove(id) {
        config::save(&c)?;
    }
    Ok(())
}

fn engine_list() -> Result<()> {
    for e in engine::load_all(&system::engine_dirs()) {
        println!("{}  {} {}\n  {}", e.id, e.name, e.version, e.about);
        println!("  Licence: {}\n  Guide: {}", e.licence_url, e.docs_url);
        for s in &e.settings {
            let more = if s.advanced { " (advanced)" } else { "" };
            println!("  {}  {}{more}. {}", s.env, s.label, s.help);
            if let Some(d) = &s.default {
                println!("      Default: {d}");
            }
        }
    }
    Ok(())
}

fn model_list() -> Result<()> {
    let memory = system::memory_gib();
    for e in engine::load_all(&system::engine_dirs()) {
        for m in e.all_models() {
            let fit = if e.is_npu_model(&m.id) {
                "for the NPU"
            } else if memory >= m.min_memory_gib {
                "fits this machine"
            } else {
                "needs more memory than this machine has"
            };
            let here = if model::is_downloaded(&e, m) {
                ", downloaded"
            } else {
                ""
            };
            println!(
                "{} {}  {}\n  {} Download {} GiB, {fit}{here}.",
                e.id, m.id, m.name, m.about, m.download_gib
            );
        }
    }
    Ok(())
}
