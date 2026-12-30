//! How long a sound will take. audio.cpp reports no progress while it makes one, so the page shows
//! an estimate from the sounds made before on this machine.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use halos::system;
use serde::{Deserialize, Serialize};

/// The sounds kept for each model, newest last.
const KEPT: usize = 12;
/// The part of a run that doesn't grow with the sound, in seconds.
const FIXED: f64 = 15.0;

/// What decides how long a sound takes.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Size {
    /// How long it plays, in seconds.
    pub length: f64,
    pub steps: f64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Run {
    size: Size,
    took: f64,
}

#[derive(Default, Serialize, Deserialize)]
pub struct History(BTreeMap<String, Vec<Run>>);

impl History {
    pub fn load(file: &Path) -> History {
        fs::read(file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn add(&mut self, model: &str, size: Size, took: f64) {
        let runs = self.0.entry(model.into()).or_default();
        runs.push(Run { size, took });
        let over = runs.len().saturating_sub(KEPT);
        runs.drain(..over);
    }

    pub fn save(&self, file: &Path) -> anyhow::Result<()> {
        system::write_file(file, &serde_json::to_vec(self)?, 0o600)
    }

    /// The seconds it should take, and whether that comes from earlier sounds.
    pub fn estimate(&self, model: &str, music: bool, size: Size) -> (f64, bool) {
        let Some(runs) = self.0.get(model).filter(|r| !r.is_empty()) else {
            return (first_guess(music, size), false);
        };
        let mut same: Vec<f64> = runs
            .iter()
            .rev()
            .filter(|r| r.size == size)
            .take(3)
            .map(|r| r.took)
            .collect();
        if !same.is_empty() {
            same.sort_by(f64::total_cmp);
            return (same[same.len() / 2], true);
        }
        // The newest one, stretched or shrunk to this size.
        let last = &runs[runs.len() - 1];
        let ratio = first_guess(music, size) - FIXED;
        let ratio = ratio / (first_guess(music, last.size) - FIXED);
        (FIXED + (last.took - FIXED).max(1.0) * ratio, true)
    }
}

/// Before this machine has made any. On a Strix Halo a song of about a minute was done in one to two
/// minutes. For effects nobody has measured, so it is a guess.
fn first_guess(music: bool, size: Size) -> f64 {
    if music {
        FIXED + 1.8 * size.length * (size.steps / 15.0)
    } else {
        FIXED + (60.0 + size.length) * (size.steps / 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_sounds_decide_the_estimate() {
        let size = |length| Size {
            length,
            steps: 15.0,
        };
        let mut h = History::default();
        assert_eq!(h.estimate("m", true, size(30.0)), (69.0, false));
        h.add("m", size(30.0), 57.0);
        assert_eq!(h.estimate("m", true, size(30.0)), (57.0, true));
        // Twice as long takes twice as long, apart from what is fixed.
        assert_eq!(h.estimate("m", true, size(60.0)), (99.0, true));
        for _ in 0..20 {
            h.add("m", size(30.0), 40.0);
        }
        assert_eq!(h.0["m"].len(), KEPT);
    }
}
