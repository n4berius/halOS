//! Downloads models: resumes after a break, and keeps a file only when its hash is right.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};

use crate::engine::{Engine, Model, ModelFile};
use crate::system::{self, MODELS, hex};

pub const HUGGING_FACE: &str = "https://huggingface.co";
pub const GITHUB: &str = "https://raw.githubusercontent.com";
const TRIES: u32 = 8;

/// NPU models share one folder, which the engine sees as /models/npu.
pub fn folder(engine: &Engine, model: &Model) -> PathBuf {
    folder_in(Path::new(MODELS), engine, model)
}

pub fn folder_in(models: &Path, engine: &Engine, model: &Model) -> PathBuf {
    if engine.is_npu_model(&model.id) {
        models.join("npu").join(&model.id)
    } else {
        models.join(&model.id)
    }
}

/// What an engine keeps over a restart. On the disk for models: it can be as large as one.
pub fn cache_dir(models: &Path, engine: &str) -> PathBuf {
    models.join(".cache").join(engine)
}

/// Makes the folder, or deletes it with all that is in it once the user turned it off: it holds
/// what people wrote. Only while the engine doesn't run.
///
/// The engine's account can write in `models`, so it gets no say in where any of this leads: a
/// link in the way is removed, and what is changed is what was opened.
pub fn prepare_cache(models: &Path, engine: &str, on: bool) -> Result<()> {
    fn no_link(path: &Path) -> std::io::Result<()> {
        match fs::symlink_metadata(path) {
            Ok(m) if !m.is_dir() => fs::remove_file(path),
            _ => Ok(()),
        }
    }
    let all = models.join(".cache");
    no_link(&all)?;
    if !on && !all.exists() {
        return Ok(());
    }
    fs::create_dir_all(&all)?;
    let held = system::open_folder(&all)?;
    let dir = system::within(&held).join(engine);
    no_link(&dir)?;
    if on {
        match fs::create_dir(&dir) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        let dir = system::open_folder(&dir)?;
        let owner = fs::metadata(models)?;
        fchown(&dir, Some(owner.uid()), Some(owner.gid()))?;
        dir.set_permissions(fs::Permissions::from_mode(0o700))?;
    } else if dir.exists() {
        fs::remove_dir_all(&dir).context("the saved conversations couldn't be deleted")?;
    }
    Ok(())
}

/// How whoever asked for a download follows it, and stops it.
pub trait Watch: Sync {
    /// This many more bytes of the file are here. Negative when a file starts over.
    fn moved(&self, _bytes: i64) {}
    /// Asked often. The download ends with an error, and continues from there the next time.
    fn stop(&self) -> bool {
        false
    }
}

/// Nobody watches.
pub struct Alone;
impl Watch for Alone {}

/// The commit a finished download came from. Written last, so a half-finished one never counts.
pub fn marker(dir: &Path) -> PathBuf {
    dir.join(".halos-complete")
}

pub fn is_downloaded(engine: &Engine, model: &Model) -> bool {
    is_here(&folder(engine, model), model)
}

/// Whether the engine can run it: the version its file names, or one that was whole before an update
/// of the engine named a newer one. So an update never leaves the engine without its model.
pub fn is_here(dir: &Path, model: &Model) -> bool {
    marker(dir).is_file() && model.files.iter().all(|f| dir.join(&f.path).is_file())
}

pub fn is_complete(dir: &Path, model: &Model) -> bool {
    fs::read_to_string(marker(dir)).is_ok_and(|r| r.trim() == model.revision)
}

pub fn free_bytes(path: &Path) -> Result<u64> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
    // SAFETY: c is a valid C string and st is large enough for the call to fill.
    let st = unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        st
    };
    Ok(st.f_bavail * st.f_frsize)
}

pub fn bytes_in(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => bytes_in(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}

pub fn pull(engine: &Engine, model: &Model, base: &str) -> Result<()> {
    for id in &model.needs {
        let other = engine.npu_model(id)?;
        if !is_downloaded(engine, other) {
            pull_into(other, base, &folder(engine, other))?;
        }
    }
    pull_into(model, base, &folder(engine, model))
}

fn pull_into(model: &Model, base: &str, dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    let need = (model.download_gib << 30).saturating_sub(bytes_in(dir));
    let free = free_bytes(dir)?;
    ensure!(
        free > need + (2 << 30),
        "not enough space: {} needs {} GiB more and {} GiB is free",
        model.name,
        need >> 30,
        free >> 30
    );
    // The folder doesn't count as complete while anything in it may change.
    let _ = fs::remove_file(marker(dir));
    let agent = agent();
    for (i, f) in model.files.iter().enumerate() {
        println!("{} of {}: {}", i + 1, model.files.len(), f.path);
        let url = url(base, model, f);
        fetch(&agent, &url, None, f, &dir.join(&f.path), &Alone).with_context(|| f.path.clone())?;
    }
    fs::write(marker(dir), &model.revision)?;
    println!("{} is ready", model.name);
    Ok(())
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .user_agent("halos")
        // Hugging Face sends some requests on to another address of its own, which wants the token
        // too. The hosts that store the files never get it.
        .redirect_auth_headers(ureq::config::RedirectAuthHeaders::SameHost)
        .build()
        .into()
}

pub fn url(base: &str, model: &Model, f: &ModelFile) -> String {
    let (repo, revision, path) = match &f.from {
        Some(s) if s.github => {
            return format!("{GITHUB}/{}/{}/{}", s.repo, s.revision, s.path);
        }
        Some(s) => (&s.repo, &s.revision, &s.path),
        None => (&model.repo, &model.revision, &f.path),
    };
    format!("{base}/{repo}/resolve/{revision}/{path}")
}

pub fn sha256_of(path: &Path) -> Result<String> {
    Ok(hex(&hash_file(path)?.finalize()))
}

fn hash_file(path: &Path) -> Result<Sha256> {
    let mut h = Sha256::new();
    let mut f = File::open(path)?;
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            return Ok(h);
        }
        h.update(&buf[..n]);
    }
}

/// Downloads one file, or the rest of it, and keeps it only when its hash is right. The token goes
/// to the site itself, not to where it sends the download.
pub fn fetch(
    agent: &ureq::Agent,
    url: &str,
    token: Option<&str>,
    file: &ModelFile,
    to: &Path,
    watch: &dyn Watch,
) -> Result<()> {
    if to.exists() {
        if hex(&hash_file(to)?.finalize()) == file.sha256 {
            watch.moved(fs::metadata(to)?.len() as i64);
            println!("  already here");
            return Ok(());
        }
        fs::remove_file(to)?;
    }
    fs::create_dir_all(to.parent().context("no folder")?)?;
    let part = to.with_file_name(format!(
        "{}.part",
        to.file_name().context("no name")?.to_string_lossy()
    ));
    let mut hash = if part.exists() {
        hash_file(&part)?
    } else {
        Sha256::new()
    };
    watch.moved(fs::metadata(&part).map_or(0, |m| m.len()) as i64);
    let mut failures = 0;
    loop {
        ensure!(!watch.stop(), "stopped");
        let before = fs::metadata(&part).map_or(0, |m| m.len());
        match fetch_rest(agent, url, token, &part, &mut hash, watch) {
            Ok(()) => break,
            Err(e) => {
                let refused = matches!(
                    e.downcast_ref(),
                    Some(ureq::Error::StatusCode(401 | 403 | 404))
                );
                if refused || watch.stop() {
                    return Err(e);
                }
                let after = fs::metadata(&part).map_or(0, |m| m.len());
                failures = if after > before { 1 } else { failures + 1 };
                if failures >= TRIES {
                    return Err(e);
                }
                eprintln!("  stopped ({e:#}), trying again");
                let wait = Duration::from_secs(if cfg!(test) { 0 } else { 1 << failures });
                let end = Instant::now() + wait;
                while Instant::now() < end && !watch.stop() {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
    }
    let got = hex(&hash.finalize());
    if got != file.sha256 {
        watch.moved(-(fs::metadata(&part)?.len() as i64));
        fs::remove_file(&part)?;
        bail!("the download doesn't match its published hash, so it was deleted");
    }
    fs::rename(&part, to)?;
    Ok(())
}

/// Downloads from where the file stops to its end.
fn fetch_rest(
    agent: &ureq::Agent,
    url: &str,
    token: Option<&str>,
    part: &Path,
    hash: &mut Sha256,
    watch: &dyn Watch,
) -> Result<()> {
    let have = fs::metadata(part).map_or(0, |m| m.len());
    let mut req = agent.get(url);
    if have > 0 {
        req = req.header("Range", format!("bytes={have}-"));
    }
    if let Some(t) = token {
        req = req.header("Authorization", format!("Bearer {t}"));
    }
    let res = match req.call() {
        // Nothing is left to send: the whole file is here already.
        Err(ureq::Error::StatusCode(416)) if have > 0 => return Ok(()),
        r => r?,
    };
    let mut out = OpenOptions::new().create(true).append(true).open(part)?;
    let mut done = have;
    if have > 0 && res.status() != 206 {
        // The server sent the file from the start.
        watch.moved(-(have as i64));
        out.set_len(0)?;
        *hash = Sha256::new();
        done = 0;
    }
    let total = res.body().content_length().map(|n| n + done);
    let mut body = res.into_body().into_reader();
    let mut buf = vec![0; 1 << 20];
    let mut shown = Instant::now();
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n])?;
        hash.update(&buf[..n]);
        done += n as u64;
        watch.moved(n as i64);
        ensure!(!watch.stop(), "stopped");
        if shown.elapsed() > Duration::from_secs(10) {
            shown = Instant::now();
            match total {
                Some(t) => println!("  {}% of {} MiB", done * 100 / t.max(1), t >> 20),
                None => println!("  {} MiB", done >> 20),
            }
        }
    }
    if let Some(t) = total {
        ensure!(done == t, "the connection closed early");
    }
    out.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    const DATA: &[u8] = b"0123456789abcdefghij";

    /// Serves DATA, but hangs up halfway through the first answer.
    fn server() -> (String, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        std::thread::spawn(move || {
            for (n, s) in l.incoming().enumerate() {
                let mut s = s.unwrap();
                let mut from = 0;
                let mut head = String::new();
                for line in BufReader::new(s.try_clone().unwrap()).lines() {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(r) = line.to_lowercase().strip_prefix("range: bytes=") {
                        from = r.trim_end_matches('-').parse().unwrap();
                    }
                    head += &line;
                    head += "\n";
                }
                seen.lock().unwrap().push(head);
                let body = &DATA[from..];
                let status = if from > 0 { "206 Partial" } else { "200 OK" };
                write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                let end = if n == 0 { body.len() / 2 } else { body.len() };
                s.write_all(&body[..end]).unwrap();
            }
        });
        (base, log)
    }

    fn model(sha256: &str) -> Model {
        Model {
            borrowed: false,
            id: "m".into(),
            name: "M".into(),
            about: String::new(),
            min_memory_gib: 0,
            download_gib: 0,
            repo: "a/b".into(),
            revision: "c0ffee".into(),
            env: Default::default(),
            memory_defaults: vec![],
            needs: vec![],
            format: Default::default(),
            memory: None,
            speed: String::new(),
            reach: None,
            tags: vec![],
            files: vec![ModelFile {
                path: "sub/f.bin".into(),
                sha256: sha256.into(),
                from: None,
                convert: None,
            }],
        }
    }

    fn temp() -> PathBuf {
        std::env::temp_dir().join(format!("halos-m-{}", crate::system::random_hex(6).unwrap()))
    }

    #[test]
    fn a_broken_download_resumes_and_is_checked() {
        let (base, log) = server();
        let dir = temp();
        let m = model(&hex(&Sha256::digest(DATA)));
        pull_into(&m, &base, &dir).unwrap();
        assert_eq!(fs::read(dir.join("sub/f.bin")).unwrap(), DATA);
        assert_eq!(fs::read_to_string(marker(&dir)).unwrap(), "c0ffee");
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 2);
        assert!(log[0].starts_with("GET /a/b/resolve/c0ffee/sub/f.bin "));
        assert!(log[1].to_lowercase().contains("range: bytes=10-"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_token_stays_with_the_site_it_is_for() {
        let (store, stored) = server();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let site = format!("http://localhost:{}/f", l.local_addr().unwrap().port());
        let asked = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let head: Vec<String> = BufReader::new(s.try_clone().unwrap())
                .lines()
                .map(|l| l.unwrap().to_lowercase())
                .take_while(|l| !l.is_empty())
                .collect();
            write!(s, "HTTP/1.1 302 Found\r\nLocation: {store}/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            head.join("\n")
        });
        let answer = agent()
            .get(&site)
            .header("Authorization", "Bearer hf_secret")
            .call();
        assert!(answer.is_ok(), "{answer:?}");
        assert!(asked.join().unwrap().contains("hf_secret"));
        let stored = stored.lock().unwrap();
        assert!(
            stored.len() == 1 && !stored[0].contains("hf_secret"),
            "{stored:?}"
        );
    }

    #[test]
    fn a_wrong_file_is_not_kept() {
        let (base, _) = server();
        let dir = temp();
        assert!(pull_into(&model(&"0".repeat(64)), &base, &dir).is_err());
        assert!(!dir.join("sub/f.bin").exists() && !dir.join("sub/f.bin.part").exists());
        assert!(!marker(&dir).exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
