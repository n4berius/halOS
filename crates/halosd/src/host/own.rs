//! What halOS itself uses beside the engine: this service, the menu on the display and what keeps
//! the engine's container. The kernel counts it for each of them.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use serde::Serialize;

use crate::app::{App, lock};

const GROUPS: &str = "/sys/fs/cgroup";
const SERVICES: [(&str, &str); 2] = [
    ("halosd.service", "Web page, API and downloads"),
    ("halos-menu.service", "Menu on the display"),
];
const HELPERS: &str = "Keeps the engine's container";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    pub name: &'static str,
    /// Bytes.
    pub memory: u64,
    /// Percent of the whole processor.
    pub cpu: f64,
}

/// Bytes, and microseconds of the processor since it started.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Use(u64, u64);

type Reading = Vec<(&'static str, Use)>;

#[derive(Default)]
pub struct Own {
    before: Mutex<Option<(Instant, Reading)>>,
    parts: Mutex<Vec<Part>>,
}

/// The value after a name, one on each line.
fn value(text: &str, name: &str) -> u64 {
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.trim().parse().ok())
        .unwrap_or(0)
}

/// None where there is no such group. The file cache isn't in it: the kernel gives that back when
/// somebody needs the memory.
fn group(at: &Path) -> Option<Use> {
    let memory = fs::read_to_string(at.join("memory.stat")).ok()?;
    let kinds = [
        "anon ",
        "kernel_stack ",
        "pagetables ",
        "slab_unreclaimable ",
    ];
    let cpu = fs::read_to_string(at.join("cpu.stat")).unwrap_or_default();
    Some(Use(
        kinds.iter().map(|k| value(&memory, k)).sum(),
        value(&cpu, "usage_usec "),
    ))
}

/// The containers in this group. Their own helpers are called libpod-conmon.
fn containers(at: &Path, depth: usize) -> Vec<PathBuf> {
    let mut all = Vec::new();
    for d in fs::read_dir(at).into_iter().flatten().flatten() {
        let name = d.file_name().to_string_lossy().into_owned();
        if !d.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if name.starts_with("libpod-") && !name.contains("conmon") {
            all.push(d.path());
        } else if depth > 0 {
            all.extend(containers(&d.path(), depth - 1));
        }
    }
    all
}

fn read(root: &Path) -> Reading {
    let mut all: Reading = SERVICES
        .iter()
        .filter_map(|(unit, name)| Some((*name, group(&root.join("system.slice").join(unit))?)))
        .collect();
    // The engine runs as a user of its own.
    let user = root.join("user.slice/user-970.slice");
    if let Some(mut u) = group(&user) {
        for c in containers(&user, 4) {
            let engine = group(&c).unwrap_or_default();
            u = Use(u.0.saturating_sub(engine.0), u.1.saturating_sub(engine.1));
        }
        all.push((HELPERS, u));
    }
    all
}

/// While developing there are no such groups, only this process.
fn this_process() -> Reading {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let stat = fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let ticks: u64 = stat
        .rsplit(')')
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .skip(11)
        .take(2)
        .filter_map(|n| n.parse::<u64>().ok())
        .sum();
    let kb = status
        .lines()
        .find_map(|l| l.strip_prefix("RssAnon:")?.trim().strip_suffix(" kB"))
        .and_then(|n| n.trim().parse::<u64>().ok());
    vec![(SERVICES[0].1, Use(kb.unwrap_or(0) * 1024, ticks * 10_000))]
}

/// Takes one reading, like machine::sample.
pub fn sample(app: &App) {
    let now = Instant::now();
    let reading = if app.env.dev() {
        this_process()
    } else {
        read(Path::new(GROUPS))
    };
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let before = lock(&app.own.before).replace((now, reading.clone()));
    let parts = reading.into_iter().map(|(name, u)| {
        let cpu = before.as_ref().and_then(|(at, all)| {
            let old = all.iter().find(|x| x.0 == name)?.1.1;
            let us = now.duration_since(*at).as_micros() as f64;
            // It started again if it is less than before.
            (us > 0.0).then(|| u.1.checked_sub(old).unwrap_or(u.1) as f64 / us / cores * 100.0)
        });
        Part {
            name,
            memory: u.0,
            cpu: (cpu.unwrap_or(0.0).min(100.0) * 100.0).round() / 100.0,
        }
    });
    *lock(&app.own.parts) = parts.collect();
}

pub fn parts(app: &App) -> Vec<Part> {
    lock(&app.own.parts).clone()
}

pub fn gib(app: &App) -> f64 {
    let bytes: u64 = parts(app).iter().map(|p| p.memory).sum();
    bytes as f64 / (1u64 << 30) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_and_the_file_cache_are_not_halos() {
        let root = std::env::temp_dir().join(format!("halos-own-{}", std::process::id()));
        let make = |at: &str, anon: u64, cpu: u64| {
            let d = root.join(at);
            fs::create_dir_all(&d).unwrap();
            let memory = format!("anon {anon}\nfile 900000\nkernel_stack 10\nslab 7\n");
            fs::write(d.join("memory.stat"), memory).unwrap();
            fs::write(
                d.join("cpu.stat"),
                format!("usage_usec {cpu}\nuser_usec 1\n"),
            )
            .unwrap();
        };
        let user = "user.slice/user-970.slice";
        make("system.slice/halosd.service", 1000, 50);
        make(user, 70_000, 900);
        let deep = format!("{user}/user@970.service/user.slice");
        make(&format!("{deep}/libpod-0a1b.scope"), 60_000, 800);
        make(&format!("{deep}/libpod-conmon-0a1b.scope"), 500, 3);
        let r = read(&root);
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            r,
            [(SERVICES[0].1, Use(1010, 50)), (HELPERS, Use(10_000, 100)),]
        );
    }
}
