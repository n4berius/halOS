//! More drives for models, beside the one halOS is on. Each stands alone: it has one partition,
//! found by its name, halos-extra-<id>. A model on it has its folder there, and a link to it where
//! the model would be on the first drive, so everything else finds it as usual. Everything needed
//! is on the drives themselves, so a new install finds the models again.
//!
//! The engine's account owns the folders for models. So a link is followed for deleting only when
//! it leads where halOS puts models.

use std::fs;
use std::os::unix::fs::{chown, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};

use crate::system::{self, ENGINE_ID, run};

/// Where the drives are mounted, each in a folder with its id.
pub const DRIVES: &str = "/var/lib/halos/drives";
const LABEL: &str = "halos-extra-";
const LABELS: &str = "/dev/disk/by-partlabel";

/// Mounts every drive for models that is in the machine, and finds its models. One that fails
/// doesn't hold up the others.
pub fn mount_all(models: &Path) -> Result<()> {
    let mut all = Ok(());
    for id in present(Path::new(LABELS)) {
        let one = mount(&id).and_then(|at| adopt(models, &at));
        if let Err(e) = one {
            all = Err(e.context(format!("the drive for models {id} isn't ready")));
        }
    }
    all
}

/// The ids of the drives for models that the machine has now.
fn present(labels: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(labels)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_prefix(LABEL)?.to_owned()))
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit()))
        .collect();
    all.sort();
    all
}

fn mount(id: &str) -> Result<PathBuf> {
    let at = Path::new(DRIVES).join(id);
    let place = at.to_str().context("no path")?;
    if !system::is_mounted(place) {
        fs::create_dir_all(&at)?;
        run(Command::new("mount")
            .args(["-o", "nodev,nosuid,noexec"])
            .arg(Path::new(LABELS).join(format!("{LABEL}{id}")))
            .arg(&at))?;
    }
    chown(&at, Some(ENGINE_ID), Some(ENGINE_ID))?;
    let _ = run(Command::new("restorecon").arg(&at));
    Ok(at)
}

/// The partition of a drive for models, such as /dev/nvme1n1p1.
pub fn device(id: &str) -> Option<PathBuf> {
    fs::canonicalize(Path::new(LABELS).join(format!("{LABEL}{id}"))).ok()
}

/// The drives that are mounted, by id.
pub fn mounted(drives: &Path) -> Vec<(String, PathBuf)> {
    let mut all: Vec<(String, PathBuf)> = fs::read_dir(drives)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .filter(|(_, p)| p.to_str().is_some_and(system::is_mounted))
        .collect();
    all.sort();
    all
}

/// Links the models of a drive to where they belong, unless a model of that name is there. So a
/// drive brings its models along to a new install.
pub fn adopt(models: &Path, drive: &Path) -> Result<()> {
    for e in fs::read_dir(drive)?.flatten() {
        let name = e.file_name();
        if name.to_string_lossy().starts_with('.') || !e.file_type()?.is_dir() {
            continue;
        }
        let link = models.join(&name);
        // The version before an update, or one that is being put in place, has its link aside.
        let aside = [".old", ".new"].map(|a| models.join(a).join(&name));
        if aside
            .iter()
            .any(|a| fs::read_link(a).is_ok_and(|t| t == e.path()))
        {
            continue;
        }
        if is_missing(&link) {
            fs::remove_file(&link)?;
        }
        if fs::symlink_metadata(&link).is_err() {
            symlink(e.path(), &link)?;
        }
    }
    Ok(())
}

/// Whether this is a link to a drive that isn't here.
pub fn is_missing(dir: &Path) -> bool {
    dir.is_symlink() && !dir.exists()
}

/// Removes the link of a model whose drive isn't here, so that the model can come again.
pub fn forget_missing(dir: &Path) -> Result<()> {
    if is_missing(dir) {
        fs::remove_file(dir)?;
    }
    Ok(())
}

/// Puts a new model's folder on a drive: the folder is made there, and linked.
pub fn place(dir: &Path, drive: &Path) -> Result<()> {
    let name = dir.file_name().context("no name")?;
    let there = drive.join(name);
    fs::create_dir_all(&there)?;
    fs::create_dir_all(dir.parent().context("no folder")?)?;
    symlink(&there, dir)?;
    if fs::metadata(&there).is_ok() {
        // Fails where tests run without root, and then nothing needs it.
        let _ = chown(&there, Some(ENGINE_ID), Some(ENGINE_ID));
    }
    Ok(())
}

/// The folder a model's link leads to, when it is one that halOS made: a model's folder right on a
/// drive.
fn target(dir: &Path, drives: &Path) -> Option<PathBuf> {
    let to = fs::read_link(dir).ok()?;
    let name = to.file_name()?;
    (Some(name) == dir.file_name() && to.parent()?.parent() == Some(drives) && !to.is_symlink())
        .then_some(to)
}

/// Deletes a model's folder, wherever it is.
pub fn delete(dir: &Path, drives: &Path) -> std::io::Result<()> {
    if !dir.is_symlink() {
        return fs::remove_dir_all(dir);
    }
    if let Some(there) = target(dir, drives).filter(|t| t.is_dir()) {
        fs::remove_dir_all(there)?;
    }
    fs::remove_file(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_on_a_drive_are_linked_found_again_and_deleted() {
        let root = std::env::temp_dir().join(format!("halos-d-{}", system::random_hex(6).unwrap()));
        let (models, drives) = (root.join("models"), root.join("drives"));
        let drive = drives.join("ab12");
        fs::create_dir_all(&models).unwrap();
        fs::create_dir_all(&drive).unwrap();

        place(&models.join("one"), &drive).unwrap();
        fs::write(models.join("one/file"), "x").unwrap();
        assert!(drive.join("one/file").is_file());

        // A new install has an empty first drive.
        fs::remove_file(models.join("one")).unwrap();
        adopt(&models, &drive).unwrap();
        assert!(models.join("one/file").is_file());

        // The version before an update stays aside, and isn't linked a second time.
        fs::create_dir_all(models.join(".old")).unwrap();
        fs::rename(models.join("one"), models.join(".old/one")).unwrap();
        adopt(&models, &drive).unwrap();
        assert!(fs::symlink_metadata(models.join("one")).is_err());
        fs::rename(models.join(".old/one"), models.join("one")).unwrap();

        // The drive is taken out, and the model comes again.
        fs::rename(&drive, root.join("away")).unwrap();
        assert!(is_missing(&models.join("one")));
        forget_missing(&models.join("one")).unwrap();
        fs::create_dir_all(models.join("one")).unwrap();
        fs::rename(root.join("away"), &drive).unwrap();
        adopt(&models, &drive).unwrap();
        assert!(!models.join("one").is_symlink(), "the newer one stays");
        delete(&models.join("one"), &drives).unwrap();
        adopt(&models, &drive).unwrap();

        delete(&models.join("one"), &drives).unwrap();
        assert!(!drive.join("one").exists());
        assert!(fs::symlink_metadata(models.join("one")).is_err());

        // A link that leads elsewhere takes nothing with it.
        let other = root.join("other/two");
        fs::create_dir_all(&other).unwrap();
        symlink(&other, models.join("two")).unwrap();
        delete(&models.join("two"), &drives).unwrap();
        assert!(other.is_dir());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_halos_own_names_count() {
        let dir = std::env::temp_dir().join(format!("halos-l-{}", system::random_hex(6).unwrap()));
        fs::create_dir_all(&dir).unwrap();
        for name in [
            "halos-extra-0a1b",
            "halos-extra-",
            "halos-extra-../x",
            "halos-models",
        ] {
            let _ = fs::write(dir.join(name.replace('/', "_")), "");
        }
        assert_eq!(present(&dir), ["0a1b"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
