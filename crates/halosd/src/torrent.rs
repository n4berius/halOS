//! Downloads from Pirate Face and OpenFace, which hand out torrents instead of files.
//!
//! Neither site is trusted: halOS takes a file only when its hash is the one it expected, gives the
//! downloader nothing but a torrent it has rewritten, and runs it under an account of its own.
//! With a VPN set up, everything here goes through it and nothing else (see vpn.rs).

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::net::IpAddr;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use halos::engine::refusals_removed;
use halos::model::Watch;
use halos::system::{self, ENGINE_ID, as_owner, as_user, hex};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::app::Env;
use crate::hub::{Entry, Tree, is_repo};

/// The account the downloader runs as. It owns nothing but what it is downloading.
const ACCOUNT: u32 = 971;
const MOST: u64 = 64 << 20;

/// Licences that let anybody pass the files on, with no terms to accept first.
const OPEN: [&str; 9] = [
    "apache-2.0",
    "mit",
    "bsd-2-clause",
    "bsd-3-clause",
    "cc0-1.0",
    "cc-by-4.0",
    "openmdw-1.1",
    "unlicense",
    "wtfpl",
];

/// Where models are downloaded from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(clippy::enum_variant_names)] // Their names.
pub enum Site {
    #[default]
    HuggingFace,
    PirateFace,
    OpenFace,
}

impl Site {
    pub fn name(self) -> &'static str {
        match self {
            Site::HuggingFace => "Hugging Face",
            Site::PirateFace => "Pirate Face",
            Site::OpenFace => "OpenFace",
        }
    }
}

/// How this download reaches the internet.
pub struct Net {
    /// The network namespace that has only the VPN in it.
    pub tunnel: Option<&'static str>,
    /// Working on halOS: no other account to switch to, and stand-ins without https.
    pub dev: bool,
}

impl Net {
    fn command(&self, program: &str) -> Command {
        if self.dev {
            return Command::new(program);
        }
        let mut c = match self.tunnel {
            Some(ns) => {
                let mut c = Command::new("ip");
                c.args(["netns", "exec", ns, "setpriv"]);
                c
            }
            None => Command::new("setpriv"),
        };
        c.arg(format!("--reuid={ACCOUNT}"))
            .arg(format!("--regid={ACCOUNT}"))
            .args(["--clear-groups", "--no-new-privs", "--", program])
            .env_clear()
            .env("PATH", "/usr/bin:/usr/sbin");
        c
    }

    fn protocols(&self) -> &'static str {
        if self.dev { "=http,https" } else { "=https" }
    }

    /// A page of one of the sites. None when it isn't there.
    fn get(&self, site: Site, url: &str) -> Result<Option<Vec<u8>>> {
        self.get_unless(site, url, &["404"])
    }

    /// The same, with all the answers that mean it isn't there.
    fn get_unless(&self, site: Site, url: &str, gone: &[&str]) -> Result<Option<Vec<u8>>> {
        let mut child = self
            .command("curl")
            .args(["--silent", "--location", "--max-time", "60", "--retry", "2"])
            .args(["--proto", self.protocols(), "--user-agent", "halos"])
            .args(["--max-filesize", &MOST.to_string()])
            .args(["--write-out", "%{stderr}%{http_code}"])
            .arg("--")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("curl didn't start")?;
        let mut body = Vec::new();
        let out = child.stdout.take().context("no output")?;
        out.take(MOST + 1).read_to_end(&mut body)?;
        let done = child.wait_with_output()?;
        ensure!(
            body.len() as u64 <= MOST,
            "{}'s answer is too large",
            site.name()
        );
        let code = String::from_utf8_lossy(&done.stderr);
        match code.trim() {
            "200" if done.status.success() => Ok(Some(body)),
            c if gone.contains(&c) => Ok(None),
            "000" => bail!(
                "{} can't be reached. Check the internet connection{}",
                site.name(),
                if self.tunnel.is_some() {
                    " and the VPN"
                } else {
                    ""
                }
            ),
            c => bail!("{} answered with error {c}", site.name()),
        }
    }
}

/// What a site says about one model.
pub struct Listing {
    pub site: Site,
    pub repo: String,
    pub revision: String,
    pub files: BTreeMap<String, Entry>,
    pub refusals_removed: bool,
    torrent: String,
}

impl Listing {
    /// Stands in for Hugging Face's list of files when that can't be had.
    pub fn tree(&self) -> Tree {
        Tree {
            repo: self.repo.clone(),
            commit: self.revision.clone(),
            files: self.files.clone(),
            mirror: None,
            on_share: None,
            refusals_removed: self.refusals_removed,
        }
    }

    /// The torrent, checked and rewritten.
    pub fn torrent(&self, net: &Net) -> Result<Torrent> {
        let bytes = net
            .get(self.site, &self.torrent)?
            .with_context(|| format!("{} has no torrent for {}", self.site.name(), self.repo))?;
        Torrent::read(&bytes, net.dev).with_context(|| {
            format!(
                "{}'s torrent for {} is damaged",
                self.site.name(),
                self.repo
            )
        })
    }
}

/// Whether a torrent may send this machine there: not to itself, and not into the home network.
fn public(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if let Ok(a) = host.parse::<IpAddr>() {
        return match a.to_canonical() {
            IpAddr::V4(a) => {
                !(a.is_private() || a.is_loopback() || a.is_link_local() || a.is_unspecified())
            }
            IpAddr::V6(a) => {
                !(a.is_loopback() || a.is_unique_local() || a.is_unspecified())
                    && !a.is_unicast_link_local()
            }
        };
    }
    // A name without a dot is one of this network, and so are these endings. Other ways to write
    // an address, such as 0x7f000001 or 127.1, have no real ending either.
    let last = host.rsplit('.').next().unwrap_or_default();
    host.contains('.')
        && !["localhost", "local", "lan", "home", "internal", "arpa"].contains(&last)
        && last.starts_with(|c: char| c.is_ascii_alphabetic())
}

fn sha(v: &Value) -> Option<String> {
    let s = v.as_str()?.to_lowercase();
    (s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).then_some(s)
}

/// Asks a site about a model, and refuses what halOS doesn't take from it.
pub fn listing(env: &Env, net: &Net, site: Site, repo: &str) -> Result<Listing> {
    ensure!(is_repo(repo), "write the model as owner/name");
    let name = site.name();
    let missing = || anyhow!("{name} doesn't have {repo}. Set Download from to Hugging Face");
    let base = match site {
        Site::PirateFace => &env.pirate_face,
        Site::OpenFace => &env.open_face,
        Site::HuggingFace => bail!("Hugging Face hands out no torrents"),
    };
    let url = match site {
        Site::OpenFace => format!("{base}/api/v1/repos/model/{repo}"),
        _ => format!("{base}/api/models/{repo}"),
    };
    let body = net.get(site, &url)?.ok_or_else(missing)?;
    let v: Value =
        serde_json::from_slice(&body).with_context(|| format!("{name}'s answer is damaged"))?;
    // OpenFace also carries models that need terms accepted, and doesn't say which. Hugging Face
    // does, asked the same way as everything here. When it can't be reached, nothing is known.
    if site == Site::OpenFace {
        let there = format!("{}/api/models/{repo}", env.hugging_face);
        // Without a token, Hugging Face answers 401 for what it doesn't show to everyone.
        match net.get_unless(site, &there, &["401", "403", "404"]) {
            Ok(Some(b)) if gated(&b) => {
                return Err(not_open(
                    site,
                    repo,
                    "its maker asks you to accept terms first",
                ));
            }
            Ok(None) => return Err(not_open(site, repo, "it was removed where it came from")),
            _ => {}
        }
    }
    match site {
        Site::OpenFace => open_face(base, repo, &v),
        _ => pirate_face(base, repo, &v),
    }?
    .ok_or_else(missing)
}

/// What Hugging Face says about a model: whether its maker asks for terms to be accepted.
fn gated(info: &[u8]) -> bool {
    serde_json::from_slice::<Value>(info)
        .is_ok_and(|v| v["gated"] != false && !v["gated"].is_null())
}

fn not_open(site: Site, repo: &str, why: &str) -> anyhow::Error {
    anyhow!(
        "{repo} can't be downloaded from {}: {why}. Set Download from to Hugging Face",
        site.name()
    )
}

fn pirate_face(base: &str, repo: &str, v: &Value) -> Result<Option<Listing>> {
    let (row, torrent) = (&v["modelRow"], &v["torrent"]);
    let snapshot = &row["snapshot"];
    let Some(hash) = torrent["infohash"].as_str() else {
        return Ok(None);
    };
    let site = Site::PirateFace;
    if !row["delistedAt"].is_null() || row["accessDisabled"] != false || row["hfBacked"] != true {
        return Err(not_open(site, repo, "it was removed or closed"));
    }
    if snapshot["gated"] != false {
        return Err(not_open(
            site,
            repo,
            "its maker asks you to accept terms first",
        ));
    }
    if !row["license"].as_str().is_some_and(|l| OPEN.contains(&l)) {
        return Err(not_open(site, repo, "it doesn't have an open licence"));
    }
    ensure!(
        torrent["status"] == "approved",
        "Pirate Face hasn't approved this torrent yet"
    );
    ensure!(
        hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "Pirate Face's answer is damaged"
    );
    let files = snapshot["files"].as_array().into_iter().flatten();
    let files = files
        .filter_map(|f| {
            let size = f["size"].as_u64()?;
            let sha256 = sha(&f["sha256"]);
            Some((f["path"].as_str()?.to_owned(), Entry { size, sha256 }))
        })
        .collect();
    Ok(Some(Listing {
        site,
        repo: repo.into(),
        revision: torrent["revision"].as_str().context("no revision")?.into(),
        files,
        refusals_removed: refusals_removed(repo)
            || refusals_removed(&row["parentRepoId"].to_string()),
        torrent: format!("{base}/api/torrents/{hash}.torrent"),
    }))
}

fn open_face(base: &str, repo: &str, v: &Value) -> Result<Option<Listing>> {
    let m = &v["manifest"];
    let site = Site::OpenFace;
    if m["repo_id"] != repo || v["has_torrent_blob"] != true {
        return Ok(None);
    }
    if v["upstream_status"] != "alive" {
        return Err(not_open(
            site,
            repo,
            "it was removed or closed where it came from",
        ));
    }
    if !m["license"].as_str().is_some_and(|l| OPEN.contains(&l)) {
        return Err(not_open(site, repo, "it doesn't have an open licence"));
    }
    let files = m["files"].as_array().into_iter().flatten();
    let files = files
        .filter_map(|f| {
            let size = f["size_bytes"].as_u64()?;
            let sha256 = sha(&f["sha256"]);
            Some((f["path"].as_str()?.to_owned(), Entry { size, sha256 }))
        })
        .collect();
    Ok(Some(Listing {
        site,
        repo: repo.into(),
        revision: m["revision"].as_str().context("no revision")?.into(),
        files,
        refusals_removed: refusals_removed(repo) || refusals_removed(&m["tags"].to_string()),
        torrent: format!("{base}/api/v1/repos/model/{repo}/torrent"),
    }))
}

// ---- Torrent files -----------------------------------------------------------------------------

pub struct Torrent {
    /// Rewritten: the file list as it was, and only web addresses to fetch from.
    bytes: Vec<u8>,
    pub hash: String,
    /// In the order of the torrent: path and size.
    pub files: Vec<(String, u64)>,
}

enum Item<'a> {
    Number(i64),
    Text(&'a [u8]),
    List(Vec<Item<'a>>),
    /// Each value with the bytes it was written as.
    Map(BTreeMap<&'a [u8], (Item<'a>, &'a [u8])>),
}

impl<'a> Item<'a> {
    fn read(b: &'a [u8], at: &mut usize, depth: u8) -> Result<Item<'a>> {
        ensure!(depth < 32, "nested too deeply");
        let next = |at: usize| b.get(at).copied().context("cut short");
        let until = |at: &mut usize, end: u8| -> Result<i64> {
            let start = *at;
            while next(*at)? != end {
                *at += 1;
            }
            let n = std::str::from_utf8(&b[start..*at])?.parse()?;
            *at += 1;
            Ok(n)
        };
        Ok(match next(*at)? {
            b'i' => {
                *at += 1;
                Item::Number(until(at, b'e')?)
            }
            b'l' => {
                *at += 1;
                let mut all = Vec::new();
                while next(*at)? != b'e' {
                    all.push(Item::read(b, at, depth + 1)?);
                }
                *at += 1;
                Item::List(all)
            }
            b'd' => {
                *at += 1;
                let mut all = BTreeMap::new();
                while next(*at)? != b'e' {
                    let Item::Text(k) = Item::read(b, at, depth + 1)? else {
                        bail!("a key that isn't text");
                    };
                    let start = *at;
                    let v = Item::read(b, at, depth + 1)?;
                    all.insert(k, (v, &b[start..*at]));
                }
                *at += 1;
                Item::Map(all)
            }
            _ => {
                let n = usize::try_from(until(at, b':')?)?;
                let end = at.checked_add(n).context("cut short")?;
                let text = b.get(*at..end).context("cut short")?;
                *at = end;
                Item::Text(text)
            }
        })
    }

    fn get(&self, key: &str) -> Option<&Item<'a>> {
        match self {
            Item::Map(m) => m.get(key.as_bytes()).map(|x| &x.0),
            _ => None,
        }
    }

    fn text(&self) -> Option<&'a str> {
        match self {
            Item::Text(t) => std::str::from_utf8(t).ok(),
            _ => None,
        }
    }

    fn list(&self) -> &[Item<'a>] {
        match self {
            Item::List(l) => l,
            _ => &[],
        }
    }

    fn size(&self) -> Option<u64> {
        match self.get("length") {
            Some(Item::Number(n)) => u64::try_from(*n).ok(),
            _ => None,
        }
    }
}

fn write_text(out: &mut Vec<u8>, t: &str) {
    out.extend_from_slice(format!("{}:{t}", t.len()).as_bytes());
}

impl Torrent {
    pub fn read(bytes: &[u8], dev: bool) -> Result<Torrent> {
        let top = Item::read(bytes, &mut 0, 0)?;
        let Item::Map(map) = &top else {
            bail!("not a torrent");
        };
        let (info, raw) = map.get(b"info".as_slice()).context("no file list")?;
        let files = match info.get("files") {
            Some(all) => all
                .list()
                .iter()
                .map(|f| {
                    let parts = f.get("path").map(Item::list).unwrap_or_default();
                    let path: Vec<&str> = parts.iter().filter_map(Item::text).collect();
                    ensure!(!path.is_empty() && path.len() == parts.len(), "a bad name");
                    Ok((path.join("/"), f.size().context("no size")?))
                })
                .collect::<Result<Vec<_>>>()?,
            None => {
                let name = info.get("name").and_then(Item::text).context("no name")?;
                vec![(name.to_owned(), info.size().context("no size")?)]
            }
        };
        ensure!(!files.is_empty() && files.len() < 20000, "too many files");

        // A torrent can name any address: only the web and the usual trackers are kept.
        let web = |u: &str| {
            (u.starts_with("https://") && (dev || public(u))) || (dev && u.starts_with("http://"))
        };
        let tracker = |u: &str| {
            ["udp://", "http://", "https://"]
                .iter()
                .any(|s| u.starts_with(s))
                && (dev || public(u))
        };
        let mut out = b"d".to_vec();
        let tiers = top.get("announce-list").map(Item::list).unwrap_or_default();
        let trackers: Vec<&str> = tiers
            .iter()
            .flat_map(Item::list)
            .chain(top.get("announce"))
            .filter_map(Item::text)
            .filter(|u| tracker(u))
            .collect();
        if !trackers.is_empty() {
            write_text(&mut out, "announce-list");
            out.push(b'l');
            for t in trackers {
                out.push(b'l');
                write_text(&mut out, t);
                out.push(b'e');
            }
            out.push(b'e');
        }
        write_text(&mut out, "info");
        out.extend_from_slice(raw);
        let seeds = top.get("url-list");
        let seeds: Vec<&str> = match seeds {
            Some(Item::List(l)) => l.iter().filter_map(Item::text).collect(),
            Some(t) => t.text().into_iter().collect(),
            None => vec![],
        };
        write_text(&mut out, "url-list");
        out.push(b'l');
        for s in seeds.into_iter().filter(|u| web(u)) {
            write_text(&mut out, s);
        }
        out.extend_from_slice(b"ee");

        Ok(Torrent {
            bytes: out,
            hash: hex(&Sha256::digest(raw))[..32].to_owned(),
            files,
        })
    }
}

// ---- The download ------------------------------------------------------------------------------

/// Gives a folder back to the models' account when it goes out of sight.
struct GiveBack<'a>(&'a Path, &'a Path);

impl Drop for GiveBack<'_> {
    fn drop(&mut self) {
        // Fails when the folder is gone by then, which is as good.
        let _ = system::give(self.0, self.1, ENGINE_ID, ENGINE_ID, &[]);
    }
}

/// A file halOS wants out of a torrent.
pub struct Wanted {
    /// Its path in the repository.
    pub path: String,
    pub sha256: String,
    /// What the free space was checked for. A torrent that says otherwise isn't started.
    pub size: u64,
    pub to: PathBuf,
}

/// Downloads the files and puts each in its place, if its hash is the expected one. They are
/// gathered in a folder of their own, which stays after a break so that the download goes on.
pub fn fetch(
    net: &Net,
    site: Site,
    torrent: &Torrent,
    wanted: &[Wanted],
    owner: &Path,
    dir: &Path,
    watch: &dyn Watch,
) -> Result<()> {
    let mut picked = Vec::new();
    for w in wanted {
        let at = torrent.files.iter().position(|f| f.0 == w.path);
        let at = at.with_context(|| {
            format!(
                "{}'s torrent doesn't have {}. Set Download from to Hugging Face",
                site.name(),
                w.path
            )
        })?;
        ensure!(
            torrent.files[at].1 == w.size,
            "{}'s torrent has {} in another size. Set Download from to Hugging Face",
            site.name(),
            w.path
        );
        picked.push(at);
    }
    let staging = dir.join(format!(".torrent-{}", torrent.hash));
    as_owner(owner, || fs::create_dir_all(&staging))?;
    let file = staging.join("halos.torrent");
    let write = || {
        let _ = fs::remove_file(&file);
        fs::write(&file, &torrent.bytes)
    };
    if net.dev {
        write()?;
    } else {
        // Also what an earlier try brought: the account that downloads goes on with it. It writes
        // the list itself too, so that nothing of root's is written where that account can.
        system::give(dir, &staging, ACCOUNT, ACCOUNT, &[])?;
        as_user(ACCOUNT, ACCOUNT, write)?;
    }
    // However this ends, what the account that downloads leaves goes back to the models' account,
    // or it couldn't be deleted.
    let _back = (!net.dev).then(|| GiveBack(dir, &staging));
    // Every file gets a name of halOS's choosing: a torrent's own names are never used.
    let names = (1..=torrent.files.len()).map(|i| format!("--index-out={i}=f{i}"));
    let mut options = names.collect::<Vec<_>>().join("\n");
    let select = picked.iter().map(|i| (i + 1).to_string());
    options += &format!("\n--select-file={}", select.collect::<Vec<_>>().join(","));

    let mut c = net.command("aria2c");
    c.args(["--no-conf", "--quiet", "--summary-interval=0"])
        .args([
            "--continue=true",
            "--check-integrity=true",
            "--file-allocation=none",
        ])
        // Nothing is shared once it is here, and next to nothing on the way.
        .args(["--seed-time=0", "--max-overall-upload-limit=1K"])
        .args([
            "--bt-stop-timeout=600",
            "--follow-torrent=mem",
            "--auto-file-renaming=false",
        ])
        .args([
            "--allow-overwrite=true",
            "--enable-dht=true",
            "--enable-peer-exchange=true",
        ])
        .arg(format!(
            "--dht-file-path={}",
            staging.join("dht.dat").display()
        ))
        .arg(format!(
            "--dht-file-path6={}",
            staging.join("dht6.dat").display()
        ))
        .arg(format!("--dir={}", staging.display()));
    // Too many for the command line.
    for o in options.lines() {
        c.arg(o);
    }
    c.arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = c.spawn().context("aria2c didn't start")?;
    let total: u64 = picked.iter().map(|i| torrent.files[*i].1).sum();
    let mut told = 0;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if watch.stop() {
            let _ = child.kill();
            let _ = child.wait();
            watch.moved(-told);
            bail!("stopped");
        }
        // What is on the disk, not how long the files are: pieces arrive in any order.
        let here: u64 = picked
            .iter()
            .filter_map(|i| fs::symlink_metadata(staging.join(format!("f{}", i + 1))).ok())
            .map(|m| m.len().min(m.blocks() * 512))
            .sum();
        let here = here.min(total) as i64;
        watch.moved(here - told);
        told = here;
        std::thread::sleep(Duration::from_millis(500));
    };
    if !status.success() {
        watch.moved(-told);
    }
    ensure!(
        status.success(),
        "the download from {} stopped. Too few others may be sharing it right now. Try again, \
         or set Download from to Hugging Face",
        site.name()
    );
    // Done with the network: the files go back to the models' account, which moves them.
    if !net.dev {
        system::give(dir, &staging, ENGINE_ID, ENGINE_ID, &[])?;
    }
    as_owner(owner, || -> Result<()> {
        for (w, i) in wanted.iter().zip(picked) {
            let got = staging.join(format!("f{}", i + 1));
            let meta = fs::symlink_metadata(&got).context("a file didn't arrive")?;
            ensure!(meta.is_file(), "a file didn't arrive");
            if halos::model::sha256_of(&got)? != w.sha256 {
                let _ = fs::remove_dir_all(&staging);
                bail!(
                    "{} from {} isn't the file halOS expected, so it was deleted",
                    w.path,
                    site.name()
                );
            }
            if let Some(parent) = w.to.parent() {
                fs::create_dir_all(parent)?;
            }
            let _ = fs::remove_file(&w.to);
            fs::rename(&got, &w.to)?;
            watch.moved(meta.len() as i64);
        }
        Ok(())
    })?;
    // Only now, so that the bar doesn't fall back while the files are checked.
    watch.moved(-told);
    as_owner(owner, || fs::remove_dir_all(&staging))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TORRENT: &[u8] = b"d8:announce11:ftp://x/abc13:announce-listll20:udp://t.example:6969ee\
4:infod5:filesld6:lengthi3e4:pathl2:..6:passwdeed6:lengthi4e4:pathl5:a.hgneee4:name1:ne\
8:url-listl17:http://10.0.0.1/a19:https://web.exampleee";

    #[test]
    fn a_refusal_can_mean_that_a_model_is_gone() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut c in server.incoming().flatten().take(2) {
                let _ = c.read(&mut [0; 4096]);
                let answer = b"HTTP/1.1 401 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = std::io::Write::write_all(&mut c, answer);
            }
        });
        let net = Net {
            tunnel: None,
            dev: true,
        };
        assert!(net.get(Site::OpenFace, &url).is_err());
        let gone = net.get_unless(Site::OpenFace, &url, &["401", "403", "404"]);
        assert!(gone.unwrap().is_none());
    }

    #[test]
    fn a_torrent_cant_point_into_this_machine_or_network() {
        for yes in [
            "udp://tracker.example.org:6969/announce",
            "https://web.example.com/a",
            "http://203.0.113.9/announce",
            "udp://[2001:db8::1]:80",
        ] {
            assert!(public(yes), "{yes}");
        }
        for no in [
            "http://127.0.0.1:8000/x",
            "http://localhost/x",
            "udp://0x7f000001:1",
            "http://127.1/x",
            "http://2130706433/x",
            "udp://192.168.1.1:1900",
            "http://169.254.169.254/x",
            "http://[::1]/x",
            "http://[::ffff:10.0.0.1]/x",
            "udp://router:80",
            "http://nas.local/x",
            "not an address",
        ] {
            assert!(!public(no), "{no}");
        }
    }

    #[test]
    fn a_torrent_keeps_its_files_and_only_web_addresses() {
        let t = Torrent::read(TORRENT, false).unwrap();
        assert_eq!(t.files, [("../passwd".into(), 3), ("a.hgn".into(), 4)]);
        let out = String::from_utf8(t.bytes).unwrap();
        assert!(out.contains("udp://t.example") && out.contains("https://web.example"));
        assert!(!out.contains("10.0.0.1") && !out.contains("ftp://"));
    }

    #[test]
    fn damage_is_an_error_and_not_a_crash() {
        for n in 0..TORRENT.len() {
            assert!(Torrent::read(&TORRENT[..n], false).is_err(), "{n}");
        }
        assert!(Torrent::read(&[b'l'; 100_000], false).is_err());
        assert!(Torrent::read(b"d4:info99999999999999999999:e", false).is_err());
    }

    #[test]
    fn a_gated_model_is_told_apart() {
        assert!(gated(br#"{"gated":"auto"}"#));
        assert!(gated(br#"{"gated":true}"#));
        assert!(!gated(br#"{"gated":false}"#));
    }

    #[test]
    fn only_open_and_present_models_are_taken() {
        let v = |license: &str, gated: bool| {
            serde_json::json!({
                "modelRow": { "license": license, "delistedAt": null, "accessDisabled": false,
                    "hfBacked": true, "snapshot": { "gated": gated, "files": [] } },
                "torrent": { "infohash": "0".repeat(40), "status": "approved", "revision": "r" }
            })
        };
        let ask = |v| pirate_face("https://p", "a/b", &v);
        assert!(ask(v("apache-2.0", false)).unwrap().is_some());
        assert!(ask(v("apache-2.0", true)).is_err());
        assert!(ask(v("gemma", false)).is_err());
        assert!(
            ask(serde_json::json!({ "modelRow": null }))
                .unwrap()
                .is_none()
        );
    }
}
