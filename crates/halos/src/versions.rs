//! Engine files: the one in use, and the one before the last update, which halOS can go back to.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::engine::Engine;
use crate::system;

/// An engine file with the approval that stands beside it.
#[derive(Debug, Clone)]
pub struct EngineFile {
    pub text: String,
    pub approval: Option<String>,
}

/// Where the approval of a file is.
pub fn beside(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".sig");
    name.into()
}

/// Writes an engine file with its approval beside it, so that a backup can show later that halOS's
/// maker approved the file. An approval of another file doesn't stay.
pub fn write_with_approval(file: &Path, text: &str, approval: Option<&str>) -> Result<()> {
    let sig = beside(file);
    let _ = fs::remove_file(&sig);
    system::write_file(file, text.as_bytes(), 0o644)?;
    match approval {
        Some(a) => system::write_file(&sig, a.as_bytes(), 0o644),
        None => Ok(()),
    }
}

/// Where an engine file that came after the system image is.
pub fn added_file(secure: &Path, id: &str) -> PathBuf {
    secure.join("engines").join(format!("{id}.json"))
}

pub fn previous_file(secure: &Path, id: &str) -> PathBuf {
    secure.join("engines/previous").join(format!("{id}.json"))
}

fn read(file: &Path) -> Option<EngineFile> {
    Some(EngineFile {
        text: fs::read_to_string(file).ok()?,
        approval: fs::read_to_string(beside(file)).ok(),
    })
}

/// The engine file in use, as it is on the disk.
pub fn in_use(dirs: &[PathBuf], id: &str) -> Option<EngineFile> {
    dirs.iter()
        .filter_map(|d| fs::read_dir(d).ok())
        .flat_map(|d| d.flatten())
        .map(|f| f.path())
        .find(|f| fs::read_to_string(f).is_ok_and(|t| Engine::parse(&t).is_ok_and(|e| e.id == id)))
        .and_then(|f| read(&f))
}

/// The version before the last update.
pub fn previous(secure: &Path, id: &str) -> Option<(Engine, EngineFile)> {
    let file = read(&previous_file(secure, id))?;
    Some((Engine::parse(&file.text).ok()?, file))
}

/// The engine version that was taken out of use to try the one before.
pub struct Tried {
    /// What the added engine file was. None: the system's own file was in use.
    added: Option<EngineFile>,
    /// The version that was in use.
    pub newer: Option<EngineFile>,
}

/// Takes the version before into use, so that [`keep_previous`] or [`undo_previous`] can follow.
pub fn try_previous(secure: &Path, dirs: &[PathBuf], id: &str) -> Result<Tried> {
    let (_, file) = previous(secure, id).context("there is no earlier version on this machine")?;
    let added = added_file(secure, id);
    let tried = Tried {
        added: read(&added),
        newer: in_use(dirs, id),
    };
    write_with_approval(&added, &file.text, file.approval.as_deref())?;
    Ok(tried)
}

/// The version before works: it stays in use, as when somebody goes back to it.
pub fn keep_previous(secure: &Path, id: &str) {
    let file = previous_file(secure, id);
    let _ = fs::remove_file(&file);
    let _ = fs::remove_file(beside(&file));
}

/// The version before didn't work either: the newer one is in use again.
pub fn undo_previous(secure: &Path, id: &str, tried: Tried) -> Result<()> {
    let file = added_file(secure, id);
    match tried.added {
        Some(f) => write_with_approval(&file, &f.text, f.approval.as_deref()),
        None => {
            let _ = fs::remove_file(beside(&file));
            Ok(fs::remove_file(&file)?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_before_can_be_tried_and_given_up_again() {
        let secure =
            std::env::temp_dir().join(format!("halos-v-{}", system::random_hex(6).unwrap()));
        let shipped = secure.join("shipped");
        let new = include_str!("../../../engines/llama.json");
        let old = new.replacen("\"version\": \"", "\"version\": \"0.", 1);
        system::write_file(&shipped.join("llama.json"), new.as_bytes(), 0o644).unwrap();
        write_with_approval(&previous_file(&secure, "llama"), &old, Some("sig")).unwrap();
        let dirs = [secure.join("engines"), shipped.clone()];
        let version = || {
            Engine::parse(&in_use(&dirs, "llama").unwrap().text)
                .unwrap()
                .version
        };
        let was = version();

        // The system's own file was in use: giving up leaves it so.
        let tried = try_previous(&secure, &dirs, "llama").unwrap();
        assert_eq!(version(), format!("0.{was}"));
        assert_eq!(
            in_use(&dirs, "llama").unwrap().approval.as_deref(),
            Some("sig")
        );
        undo_previous(&secure, "llama", tried).unwrap();
        assert_eq!(version(), was);
        assert!(!beside(&added_file(&secure, "llama")).exists());

        try_previous(&secure, &dirs, "llama").unwrap();
        keep_previous(&secure, "llama");
        assert_eq!(version(), format!("0.{was}"));
        assert!(previous(&secure, "llama").is_none());
        fs::remove_dir_all(secure).unwrap();
    }
}
