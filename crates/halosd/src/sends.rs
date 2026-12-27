//! Copies models of this machine to a share that allows it. Each one gets a folder of its own under
//! `halos-models`, which has its name only once every file is there and as it should be.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, ensure};
use axum::Json;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use halos::engine::{Engine, Model};
use halos::model::{Watch, folder_in, is_complete, marker};
use halos::system::hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::app::{Answer, App, bad, blocking, refuse};
use crate::auth::Admin;
use crate::copies::{self, Told, join};
use crate::jobs::What;
use crate::models::installed;
use crate::shares::{self, Mounted, Share, beneath};
use crate::{Body, Shared};

pub const FOLDER: &str = "halos-models";
/// Beside the files: what the model is, so that it can come back as that.
pub const NOTE: &str = "halos-model.json";
/// Left free on the share beyond the files themselves.
const SPARE: u64 = 64 << 20;

#[derive(Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub name: String,
    pub repo: String,
    pub revision: String,
    pub refusals_removed: bool,
    pub files: Vec<NoteFile>,
}

#[derive(Serialize, Deserialize)]
pub struct NoteFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

/// The models that are whole on this machine, with their folders.
pub fn local(app: &App) -> Vec<(Arc<Engine>, Model, PathBuf)> {
    let mut all = Vec::new();
    for e in app.engines() {
        for m in e.all_models() {
            if installed(app, &e, m) {
                all.push((e.clone(), m.clone(), folder_in(&app.env.models, &e, m)));
            }
        }
    }
    all
}

/// Why halOS couldn't bring it back, so it doesn't offer to take it there.
pub fn stays(m: &Model) -> bool {
    m.files.iter().any(|f| f.convert.is_some())
}

/// The model's folder, to read from: it may be on another drive.
struct Source {
    root: File,
}

impl Source {
    /// Never through a link: the engine's account owns these folders.
    fn open(&self, path: &str) -> Result<File> {
        let f = beneath(
            &self.root,
            path,
            libc::O_RDONLY,
            0,
            libc::RESOLVE_NO_SYMLINKS,
        )?;
        ensure!(f.metadata()?.is_file(), "{path} isn't a file");
        Ok(f)
    }
}

fn pick(app: &App, id: &str) -> Result<(Model, PathBuf, Source)> {
    let (_, m, dir) = local(app)
        .into_iter()
        .find(|(_, m, _)| m.id == id)
        .context("that model isn't on this machine any more")?;
    ensure!(
        !stays(&m),
        "{} is built on this machine from its download, so halOS can't copy it",
        m.name
    );
    ensure!(
        !app.jobs.downloading(&m.id),
        "{} is being updated. Wait until that is done",
        m.name
    );
    let root = File::open(&dir).context("its drive isn't here")?;
    Ok((m, dir, Source { root }))
}

fn sizes(m: &Model, from: &Source) -> Result<Vec<u64>> {
    m.files
        .iter()
        .map(|f| Ok(from.open(&f.path)?.metadata()?.len()))
        .collect()
}

/// Where it goes while it is copied.
fn part(id: &str) -> String {
    format!("{FOLDER}/.{id}.part")
}

/// FAT32, which many USB sticks come with, can't hold a file of 4 GB or more.
fn fits(share: &Share, m: &Model, sizes: &[u64]) -> Result<()> {
    let largest = sizes.iter().copied().max().unwrap_or(0);
    ensure!(
        share.fs != "vfat" || largest <= u64::from(u32::MAX),
        "{} is formatted as FAT32, which can't hold a file over 4 GB, and {} has one of {} GB. Use a drive formatted as exFAT",
        share.name(),
        m.name,
        largest.div_ceil(1_000_000_000)
    );
    Ok(())
}

/// The share connected for writing, if it allows that.
fn writable(app: &App, share: &str) -> Result<(Share, Arc<Mounted>)> {
    let s = shares::find(app, share).map_err(|f| anyhow!(f.1))?;
    ensure!(
        s.write,
        "{} is read only for halOS. Change the share to allow copying models to it",
        s.name()
    );
    let m = shares::writing(app, &s)?;
    m.check_writable(FOLDER)?;
    Ok((s, m))
}

fn room(to: &Mounted, need: u64) -> Result<()> {
    // Some servers don't say. Then writing finds out.
    if let Ok(free) = to.free() {
        ensure!(
            free > need + SPARE,
            "there isn't enough space there. This needs {} GB and {} GB is free",
            (need + SPARE).div_ceil(1_000_000_000),
            free / 1_000_000_000
        );
    }
    Ok(())
}

/// Copies one file, or the rest of it, and returns the hash of the whole.
fn copy(from: &mut File, to: &Mounted, path: &str, watch: &dyn Watch) -> Result<String> {
    let size = from.metadata()?.len();
    let mut out = to.file_to_write(path)?;
    let mut have = out.metadata()?.len();
    if have > size {
        out.set_len(0)?;
        have = 0;
    }
    let mut hash = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    let mut there = vec![0; 1 << 20];
    let mut done = 0;
    // What an earlier try left there counts only if it is the same.
    while done < have {
        let n = (have - done).min(buf.len() as u64) as usize;
        from.read_exact(&mut buf[..n])?;
        out.read_exact(&mut there[..n])
            .context("the connection to the share broke")?;
        if buf[..n] != there[..n] {
            out.set_len(done)?;
            from.seek(SeekFrom::Start(done))?;
            out.seek(SeekFrom::Start(done))?;
            break;
        }
        hash.update(&buf[..n]);
        done += n as u64;
        watch.moved(n as i64);
        ensure!(!watch.stop(), "stopped");
    }
    let mut unkept = 0;
    loop {
        let n = from.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])
            .context("writing to the share failed")?;
        hash.update(&buf[..n]);
        done += n as u64;
        // Now and then, so that the progress shown is what the other machine has.
        unkept += n;
        if unkept >= 256 << 20 {
            out.sync_data().context("the server didn't keep the file")?;
            unkept = 0;
        }
        watch.moved(n as i64);
        ensure!(!watch.stop(), "stopped");
    }
    out.sync_all().context("the server didn't keep the file")?;
    ensure!(
        done == size && out.metadata()?.len() == size,
        "the file changed or the connection to the share broke"
    );
    Ok(hex(&hash.finalize()))
}

fn send(
    m: &Model,
    dir: &std::path::Path,
    from: &Source,
    (share, to): (&Share, &Mounted),
    job: &Told,
) -> Result<()> {
    let sizes = sizes(m, from)?;
    fits(share, m, &sizes)?;
    let total: u64 = sizes.iter().sum();
    (job.total)(total);
    let part = part(&m.id);
    let have: u64 = m
        .files
        .iter()
        .filter_map(|f| to.open(&format!("{part}/{}", f.path)).ok())
        .filter_map(|f| Some(f.metadata().ok()?.len()))
        .sum();
    room(to, total.saturating_sub(have))?;
    // After an update of the engine, what is here may be the version before.
    // Like the files: never through a link.
    let mut revision = String::new();
    let noted = from.open(&marker(Path::new("")).to_string_lossy())?;
    noted.take(200).read_to_string(&mut revision)?;
    let revision = revision.trim().to_owned();
    let current = is_complete(dir, m);
    let mut note = Note {
        id: m.id.clone(),
        name: m.name.clone(),
        repo: m.repo.clone(),
        revision,
        refusals_removed: m.refusals_removed(),
        files: Vec::new(),
    };
    for (n, f) in m.files.iter().enumerate() {
        (job.say)(format!("Copying file {} of {}", n + 1, m.files.len()));
        let path = format!("{part}/{}", f.path);
        let (folder, _) = path.rsplit_once('/').context("no folder")?;
        to.make_folders(folder)?;
        let mut source = from.open(&f.path)?;
        let sha = copy(&mut source, to, &path, job.watch)
            .with_context(|| format!("{} couldn't be copied", f.path))?;
        if current && sha != f.sha256 {
            let _ = to.remove(&path);
            return Err(anyhow!(
                "{} is damaged on this machine. Delete the model and download it again",
                f.path
            ));
        }
        note.files.push(NoteFile {
            path: f.path.clone(),
            size: sizes[n],
            sha256: sha,
        });
    }
    to.write(
        &format!("{part}/{NOTE}"),
        &serde_json::to_vec_pretty(&note)?,
    )?;
    // A folder with its name is one halOS didn't count as this model: it stays.
    let name = (1..100)
        .map(|n| match n {
            1 => format!("{FOLDER}/{}", m.id),
            n => format!("{FOLDER}/{}-{n}", m.id),
        })
        .find(|p| !to.there(p))
        .context("the share has too many folders with this name")?;
    to.rename(&part, &name)
}

pub fn work(app: &Shared, share: &str, id: &str, job: &Told) -> Result<()> {
    let (m, dir, from) = pick(app, id)?;
    let (s, to) = writable(app, share)?;
    let done = send(&m, &dir, &from, (&s, &to), job);
    // What was looked at before doesn't show the new files. A drive is let go of once all is on it.
    drop(to);
    app.shares.close(share);
    done
}

/// Deletes what a cancelled copy left on the share. Only the files it can have written.
pub fn clean(app: &App, share: &str, id: &str) {
    let Some((_, m, _)) = local(app).into_iter().find(|(_, m, _)| m.id == id) else {
        return;
    };
    let part = part(id);
    let Ok((_, to)) = writable(app, share) else {
        eprintln!("halosd: what is left in {part} on the share couldn't be deleted");
        return;
    };
    let mut folders = std::collections::BTreeSet::from([part.clone()]);
    for f in &m.files {
        let path = join(&part, &f.path);
        let _ = to.remove(&path);
        let mut at = path.as_str();
        while let Some((up, _)) = at.rsplit_once('/').filter(|(up, _)| up.len() > part.len()) {
            folders.insert(up.to_owned());
            at = up;
        }
    }
    let _ = to.remove(&format!("{part}/{NOTE}"));
    // The deepest first.
    for f in folders.iter().rev() {
        let _ = to.remove_folder(f);
    }
}

// ---- Routes ----------------------------------------------------------------------------------------

type Json_ = Answer<Json<Value>>;

#[derive(Deserialize)]
pub struct Several {
    models: Vec<String>,
}

/// Before anybody confirms: may halOS write there, and is there room.
pub async fn check(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(share): UrlPath<String>,
    Body(w): Body<Several>,
) -> Json_ {
    blocking(move || {
        shares::find(&app, &share)?;
        let (s, to) = writable(&app, &share).map_err(bad)?;
        let index = copies::index(&to).map_err(bad)?;
        let mut total = 0;
        for id in &w.models {
            let (m, _, from) = pick(&app, id).map_err(bad)?;
            let sizes = sizes(&m, &from).map_err(bad)?;
            fits(&s, &m, &sizes).map_err(bad)?;
            let files: Vec<_> = m
                .files
                .iter()
                .zip(&sizes)
                .map(|(f, n)| (f.path.clone(), *n))
                .collect();
            if index.holds(&files) {
                return refuse(
                    StatusCode::CONFLICT,
                    format!("{} is there already.", m.name),
                );
            }
            total += sizes.iter().sum::<u64>();
        }
        room(&to, total).map_err(bad)?;
        Ok(Json(json!({ "size": total, "free": to.free().ok() })))
    })
    .await
}

#[derive(Deserialize)]
pub struct One {
    model: String,
}

pub async fn begin(
    State(app): State<Shared>,
    _: Admin,
    UrlPath(share): UrlPath<String>,
    Body(w): Body<One>,
) -> Json_ {
    blocking(move || {
        let s = shares::find(&app, &share)?;
        if !s.write {
            return refuse(
                StatusCode::FORBIDDEN,
                format!("{} is read only for halOS.", s.name()),
            );
        }
        let (m, _, _) = pick(&app, &w.model).map_err(bad)?;
        let what = What::Send {
            share,
            model: w.model,
        };
        let job = app.jobs.add(&app, what, m.name)?;
        Ok(Json(json!({ "job": job })))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Stops once this much is copied.
    struct Until(std::sync::atomic::AtomicI64, i64);
    impl Watch for Until {
        fn moved(&self, n: i64) {
            self.0.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        }
        fn stop(&self) -> bool {
            self.0.load(std::sync::atomic::Ordering::Relaxed) >= self.1
        }
    }

    #[test]
    fn a_copy_goes_on_only_from_what_is_the_same() {
        let dir = std::env::temp_dir().join(format!("halos-send-{}", std::process::id()));
        fs::create_dir_all(dir.join("share")).unwrap();
        let data: Vec<u8> = (0..3_500_000u32).map(|n| (n / 7) as u8).collect();
        fs::write(dir.join("model"), &data).unwrap();
        let to = Mounted::of_folder(&dir.join("share"));
        let run = |until: i64| {
            let mut from = File::open(dir.join("model")).unwrap();
            copy(&mut from, &to, "model", &Until(0.into(), until))
        };
        assert!(run(1).is_err());
        assert_eq!(
            fs::metadata(dir.join("share/model")).unwrap().len(),
            1 << 20
        );
        assert_eq!(run(i64::MAX).unwrap(), hex(&Sha256::digest(&data)));
        // Something else with that name, shorter or the same length, is written over.
        for other in [vec![1u8; 2_000_000], vec![1u8; data.len()]] {
            fs::write(dir.join("share/model"), other).unwrap();
            assert_eq!(run(i64::MAX).unwrap(), hex(&Sha256::digest(&data)));
            assert!(fs::read(dir.join("share/model")).unwrap() == data);
        }
        // Never through a link.
        std::os::unix::fs::symlink(dir.join("model"), dir.join("share/link")).unwrap();
        assert!(to.file_to_write("link").is_err());
        std::mem::forget(to);
        fs::remove_dir_all(dir).unwrap();
    }
}
