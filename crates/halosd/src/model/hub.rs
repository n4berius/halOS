//! Hugging Face: looks for models, lists their files, and works out what an engine needs of them.

use std::collections::BTreeMap;
use std::io::Read;

use anyhow::{Context, Result, anyhow, bail, ensure};
use halos::engine::{
    Engine, Format, Model, ModelFile, READS_IMAGES, REFUSALS_REMOVED, Source, refusals_removed,
};
use halos::system::hex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::family::Families;

const GIB: u64 = 1 << 30;
/// Files smaller than this without a published hash are read once more to learn it.
const SMALL: u64 = 64 << 20;

pub struct Hub {
    base: String,
    token: Option<String>,
    agent: ureq::Agent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub name: String,
    /// "read", "write" or "fineGrained".
    pub role: String,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub size: u64,
    /// Only large files have a published one.
    pub sha256: Option<String>,
}

/// One repository at one commit.
#[derive(Debug, Clone)]
pub struct Tree {
    pub repo: String,
    pub commit: String,
    pub files: BTreeMap<String, Entry>,
    /// The other site that gave this list, when Hugging Face couldn't be asked.
    pub mirror: Option<&'static str>,
    /// A folder of a share instead.
    pub on_share: Option<(std::sync::Arc<crate::shares::Mounted>, String)>,
    /// Its name, its tags or its model card's title say that it no longer refuses.
    pub refusals_removed: bool,
}

impl Tree {
    /// What to say about where a model with these files is from.
    pub fn about(&self) -> String {
        match self.mirror {
            Some(site) => format!(
                "From {site}, which lists it as {}. Hugging Face couldn't confirm that these are \
                 its files.",
                self.repo
            ),
            None => format!("From {} on Hugging Face.", self.repo),
        }
    }
}

/// Which other site gave the list of an added model's files, by what `Tree::about` wrote of it.
pub fn mirror_of(about: &str) -> Option<&'static str> {
    let from = |site| {
        about
            .strip_prefix("From ")?
            .strip_prefix(site)?
            .strip_prefix(',')
    };
    if from("OpenFace").is_some() {
        Some("openface")
    } else if from("Pirate Face").is_some() {
        Some("pirateface")
    } else {
        None
    }
}

/// A file somebody can pick to run, with everything that has to come with it.
pub struct Variant {
    pub name: String,
    pub format: Format,
    /// (path in the model's folder, repository, path there, size)
    parts: Vec<(String, Option<String>, String, u64)>,
    main: String,
    family: Option<String>,
    pub size: u64,
}

impl Variant {
    pub fn files(&self) -> Vec<&str> {
        self.parts.iter().map(|p| p.0.as_str()).collect()
    }

    /// The files that are there themselves, not somewhere else: path and size.
    pub fn own(&self) -> Vec<(String, u64)> {
        let own = self.parts.iter().filter(|p| p.1.is_none());
        own.map(|p| (p.0.clone(), p.3)).collect()
    }

    pub fn main(&self) -> &str {
        &self.main
    }
}

pub fn is_repo(repo: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with('.')
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    };
    repo.split_once('/')
        .is_some_and(|(a, b)| part(a) && part(b))
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => (b as char).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// A large file's hash, as a list of files gives it. Without access to a gated repository the
/// list is still open, and has stars in the place of every hash.
fn published(oid: &Value) -> Option<String> {
    oid.as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
}

impl Hub {
    pub fn new(base: &str, token: Option<String>) -> Hub {
        Hub {
            base: base.trim_end_matches('/').into(),
            token,
            agent: halos::model::agent(),
        }
    }

    fn get(
        &self,
        url: &str,
        range: Option<&str>,
        repo: &str,
    ) -> Result<ureq::http::Response<ureq::Body>> {
        let mut r = self.agent.get(url);
        if let Some(t) = &self.token {
            r = r.header("Authorization", format!("Bearer {t}"));
        }
        if let Some(x) = range {
            r = r.header("Range", x);
        }
        r.call().map_err(|e| self.explain(e, repo))
    }

    /// What went wrong, for somebody who only pressed Download.
    pub fn explain(&self, e: ureq::Error, repo: &str) -> anyhow::Error {
        match e {
            ureq::Error::StatusCode(401 | 403) if self.token.is_none() => anyhow!(
                "the model {repo} isn't open to everyone, or doesn't exist. Sign in to Hugging Face, accept the \
                 terms on huggingface.co/{repo}, then add your token under Users and keys"
            ),
            // It says this for models that are open to everyone, too.
            ureq::Error::StatusCode(401) => anyhow!(
                "Hugging Face no longer accepts your token. Replace or remove it under Users and keys"
            ),
            ureq::Error::StatusCode(403) => anyhow!(
                "your Hugging Face account has no access to {repo} yet. Accept the terms on \
                 huggingface.co/{repo} with the account the token is from, then try again. Some makers \
                 approve each request by hand. A fine-grained token also needs read access to gated \
                 repositories"
            ),
            ureq::Error::StatusCode(404) => anyhow!("there is no {repo} on Hugging Face"),
            ureq::Error::StatusCode(429) if self.token.is_none() => anyhow!(
                "Hugging Face asks to slow down. Try again in a few minutes. Its limits are higher \
                 with a token, which you can add under Users and keys"
            ),
            ureq::Error::StatusCode(429) => {
                anyhow!("Hugging Face asks to slow down. Try again in a few minutes")
            }
            ureq::Error::StatusCode(c) => anyhow!("Hugging Face answered with error {c}"),
            e => anyhow!("Hugging Face can't be reached. Check the internet connection ({e})"),
        }
    }

    /// Whose token this is. Fails when Hugging Face doesn't accept it.
    pub fn account(&self) -> Result<Account> {
        let url = format!("{}/api/whoami-v2", self.base);
        let token = self.token.as_deref().unwrap_or_default();
        let answer = self
            .agent
            .get(&url)
            .header("Authorization", format!("Bearer {token}"))
            .call();
        let text = match answer {
            Ok(mut r) => r.body_mut().read_to_string()?,
            Err(ureq::Error::StatusCode(401 | 403)) => {
                bail!("Hugging Face doesn't accept this token. Copy it again, or create a new one")
            }
            Err(e) => {
                return Err(self
                    .explain(e, "that page")
                    .context("the token couldn't be checked, so it wasn't saved"));
            }
        };
        let v: Value = serde_json::from_str(&text).context("Hugging Face's answer is damaged")?;
        Ok(Account {
            name: v["name"].as_str().unwrap_or_default().to_owned(),
            role: v["auth"]["accessToken"]["role"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        })
    }

    fn json(&self, url: &str, repo: &str) -> Result<(Value, Option<String>)> {
        let mut r = self.get(url, None, repo)?;
        let next = r
            .headers()
            .get("link")
            .and_then(|l| l.to_str().ok())
            .and_then(|l| {
                l.split(',')
                    .find(|p| p.contains("rel=\"next\""))?
                    .split_once('<')?
                    .1
                    .split_once('>')
            })
            .map(|(u, _)| u.to_owned())
            // Only pages of the same site get the token.
            .filter(|u| u.starts_with(&format!("{}/", self.base)));
        let text = r
            .body_mut()
            .with_config()
            .limit(64 << 20)
            .read_to_string()?;
        Ok((serde_json::from_str(&text)?, next))
    }

    /// The model that this one was made from. Empty: its page doesn't say.
    pub fn made_from(&self, repo: &str) -> Result<String> {
        ensure!(is_repo(repo), "write the model as owner/name");
        let (info, _) = self.json(&format!("{}/api/models/{repo}", self.base), repo)?;
        let card = &info["cardData"]["base_model"];
        let said = card.as_str().or(card[0].as_str());
        // Such as base_model:quantized:owner/name.
        let tags = info["tags"].as_array().into_iter().flatten();
        let tag = tags.filter_map(Value::as_str).find_map(|t| {
            let rest = t.strip_prefix("base_model:")?;
            rest.rsplit(':').next()
        });
        Ok(said.or(tag).unwrap_or_default().to_owned())
    }

    /// The files of a repository, at the newest commit or a given one.
    pub fn tree(&self, repo: &str, commit: Option<&str>) -> Result<Tree> {
        ensure!(is_repo(repo), "write the model as owner/name");
        let mut removed = refusals_removed(repo);
        let newest = commit.is_none();
        let commit = match commit {
            Some(c) => c.to_owned(),
            None => {
                let (info, _) = self.json(&format!("{}/api/models/{repo}", self.base), repo)?;
                // Among them the model it was made from.
                removed |= refusals_removed(&info["tags"].to_string())
                    || refusals_removed(&info["cardData"]["base_model"].to_string());
                info["sha"].as_str().context("no commit")?.to_owned()
            }
        };
        let mut files = BTreeMap::new();
        let mut next = Some(format!(
            "{}/api/models/{repo}/tree/{commit}?recursive=true",
            self.base
        ));
        while let Some(url) = next {
            let (page, more) = self.json(&url, repo)?;
            for f in page.as_array().context("no file list")? {
                if f["type"] == "file"
                    && let Some(path) = f["path"].as_str()
                {
                    files.insert(
                        path.to_owned(),
                        Entry {
                            size: f["size"].as_u64().unwrap_or(0),
                            sha256: published(&f["lfs"]["oid"]),
                        },
                    );
                }
            }
            ensure!(files.len() < 20000, "{repo} has too many files");
            next = more;
        }
        let mut t = Tree {
            repo: repo.into(),
            commit,
            files,
            mirror: None,
            on_share: None,
            refusals_removed: removed,
        };
        if newest && !removed && t.files.contains_key("README.md") {
            // Only its title: a card's text also names other models. One that can't be read says
            // nothing, and a download that needs access fails with a reason later.
            let card = self.read(&t, "README.md", 1 << 20).unwrap_or_default();
            t.refusals_removed =
                title(&String::from_utf8_lossy(&card)).is_some_and(refusals_removed);
        }
        Ok(t)
    }

    /// The start of a file. A connection that breaks is tried again; a refusal is not.
    pub fn read(&self, t: &Tree, path: &str, most: u64) -> Result<Vec<u8>> {
        if let Some((share, folder)) = &t.on_share {
            return share.read(&format!("{folder}/{path}"), most);
        }
        let url = format!("{}/{}/resolve/{}/{path}", self.base, t.repo, t.commit);
        let range = format!("bytes=0-{}", most - 1);
        let mut tries = 0;
        loop {
            let mut out = Vec::new();
            let r = self.get(&url, (most < 1024).then_some(&range), &t.repo)?;
            match r.into_body().into_reader().take(most).read_to_end(&mut out) {
                Ok(_) => return Ok(out),
                Err(e) if tries == 3 => return Err(e).context("the connection keeps breaking"),
                Err(_) => tries += 1,
            }
            std::thread::sleep(std::time::Duration::from_secs(tries));
        }
    }

    /// A file of a package to read from its start, where it is or where its maker took it from.
    /// Only as much is fetched as is read.
    fn start_of(&self, t: &Tree, f: &ModelFile) -> Result<Box<dyn Read>> {
        if f.from.is_none()
            && let Some((share, folder)) = &t.on_share
        {
            let start = share.read(&format!("{folder}/{}", f.path), 64 << 20)?;
            return Ok(Box::new(std::io::Cursor::new(start)));
        }
        let (repo, revision, path) = match &f.from {
            Some(s) => (&s.repo, &s.revision, &s.path),
            None => (&t.repo, &t.commit, &f.path),
        };
        let url = format!("{}/{repo}/resolve/{revision}/{path}", self.base);
        let answer = self.get(&url, None, repo)?;
        Ok(Box::new(answer.into_body().into_reader()))
    }

    /// The hash of any file of a repository.
    pub fn sha256(&self, t: &Tree, path: &str) -> Result<String> {
        let f = t
            .files
            .get(path)
            .with_context(|| format!("{} has no {path}", t.repo))?;
        if let Some(s) = &f.sha256 {
            return Ok(s.clone());
        }
        ensure!(f.size <= SMALL, "{path} has no published hash");
        Ok(hex(&Sha256::digest(self.read(t, path, SMALL)?)))
    }

    /// The name a Halogen file carries inside: bytes 40 to 104.
    fn inner_name(&self, t: &Tree, path: &str) -> Result<Option<String>> {
        let head = self.read(t, path, 104)?;
        if head.len() < 104 || &head[..4] != b"HGN1" {
            return Ok(None);
        }
        let name = head[40..].split(|b| *b == 0).next().unwrap_or_default();
        Ok(Some(String::from_utf8_lossy(name).into_owned()))
    }

    pub fn search(
        &self,
        engines: &[std::sync::Arc<Engine>],
        families: &Families,
        q: &str,
    ) -> Result<Vec<Value>> {
        let q = q.trim();
        if q.is_empty() {
            self.find(engines, families, "filter=halogen")
        } else {
            self.find(engines, families, &format!("search={}", enc(q)))
        }
    }

    /// What one maker published that runs here.
    pub fn by(
        &self,
        engines: &[std::sync::Arc<Engine>],
        families: &Families,
        maker: &str,
    ) -> Result<Vec<Value>> {
        let mut all = self.find(engines, families, &format!("author={}", enc(maker)))?;
        all.retain(|m| m["runs"] == true);
        Ok(all)
    }

    /// The most downloaded chat models of ggml-org, the team behind llama.cpp, that should fit a
    /// machine with this much memory. Those the engine file has are under Recommended already.
    pub fn popular(
        &self,
        engines: &[std::sync::Arc<Engine>],
        families: &Families,
        memory_gib: u64,
    ) -> Result<Vec<Value>> {
        let Some(e) = engines.iter().find(|e| e.gguf.is_some()) else {
            return Ok(Vec::new());
        };
        let url = format!(
            "{}/api/models?author=ggml-org&sort=downloads&direction=-1&limit=100{}",
            self.base,
            fields()
        );
        let (found, _) = self.json(&url, "that page")?;
        let hits = found
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| chats(m) && should_fit(m["gguf"]["total"].as_u64(), memory_gib))
            .filter(|m| e.all_models().all(|own| m["id"] != own.repo.as_str()))
            .filter_map(|m| hit(engines, families, m))
            // Not suggested while the engine can't run it. A search still finds it.
            .filter(|h| h["engine"] == e.id.as_str() && h["cant_run"].is_null())
            .take(POPULAR)
            .collect();
        Ok(hits)
    }

    fn find(
        &self,
        engines: &[std::sync::Arc<Engine>],
        families: &Families,
        query: &str,
    ) -> Result<Vec<Value>> {
        let url = format!(
            "{}/api/models?{query}&sort=downloads&direction=-1&limit=100{}",
            self.base,
            fields()
        );
        let (found, _) = self.json(&url, "that page")?;
        let hits: Vec<Value> = found
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| hit(engines, families, m))
            .collect();
        Ok(hits)
    }

    /// The adapters made on a model, the most downloaded first. Those in GGUF are often tagged as
    /// copies of another adapter, not as made on the model, so they are looked for by its name too.
    pub fn adapters_of(&self, base: &str, gguf: bool, q: &str) -> Result<Vec<Value>> {
        let made_on = format!("filter={}", enc(&format!("base_model:adapter:{base}")));
        let queries = if gguf {
            let name = base.rsplit('/').next().unwrap_or(base);
            let named = enc(format!("{name} {q}").trim());
            vec![
                format!("{made_on}&filter=gguf&search={}", enc(q)),
                format!("filter=lora&filter=gguf&search={named}"),
            ]
        } else {
            vec![format!("{made_on}&search={}", enc(q))]
        };
        let mut hits: Vec<Value> = Vec::new();
        for query in queries {
            let url = format!(
                "{}/api/models?{query}&sort=downloads&direction=-1&limit=50",
                self.base
            );
            let (found, _) = self.json(&url, "that page")?;
            for m in found.as_array().into_iter().flatten() {
                let Some(repo) = m["id"].as_str() else {
                    continue;
                };
                let tags = m["tags"].as_array().into_iter().flatten();
                // Halogen reads PEFT's folders, not GGUF files.
                let other = !gguf && tags.into_iter().any(|t| t == "gguf");
                if other || hits.iter().any(|h| h["repo"] == repo) {
                    continue;
                }
                hits.push(json!({
                    "repo": repo,
                    "downloads": m["downloads"].as_u64().unwrap_or(0),
                    "refusals_removed": refusals_removed(repo) || refusals_removed(&m["tags"].to_string()),
                    "gated": m["gated"] != false && !m["gated"].is_null(),
                }));
            }
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h["downloads"].as_u64()));
        Ok(hits)
    }

    /// What of this repository an engine can run.
    pub fn variants(&self, e: &Engine, t: &Tree) -> Result<Vec<Variant>> {
        if e.gguf.is_some() {
            return self.gguf_variants(t);
        }
        // An engine with no variable for a model of the user's, such as Tessera, runs only its own.
        if checkpoint_env(e).is_none() {
            return Ok(Vec::new());
        }
        if t.files.contains_key("model.json")
            && let Some(v) = self.loom(t)?
        {
            return Ok(vec![v]);
        }
        let mut out = Vec::new();
        let mut trees: BTreeMap<String, Tree> = BTreeMap::new();
        for (path, f) in t.files.iter().filter(|(p, _)| p.ends_with(".hgn")) {
            let Some(name) = self.inner_name(t, path)? else {
                continue;
            };
            if ["ngram", "vision", "drafter", "-mtp"]
                .iter()
                .any(|c| name.contains(c))
            {
                continue;
            }
            // The engine file's own model of the same family says which files belong with it.
            let Some(like) = e
                .models
                .iter()
                .find(|m| m.format == Format::Native && name.starts_with(&m.id))
            else {
                continue;
            };
            let Some((_, own)) = e.checkpoint(like) else {
                continue;
            };
            let mut parts = vec![(path.clone(), None, path.clone(), f.size)];
            let own_table = format!("{}-ngram.hgn", path.trim_end_matches(".hgn"));
            if let Some(x) = t.files.get(&own_table) {
                parts.push((own_table.clone(), None, own_table.clone(), x.size));
            }
            for c in like.files.iter().filter(|c| c.path != own) {
                if parts.iter().any(|p| p.0 == c.path) {
                    continue;
                }
                if let Some(x) = t.files.get(&c.path) {
                    parts.push((c.path.clone(), None, c.path.clone(), x.size));
                    continue;
                }
                if !trees.contains_key(&like.repo) {
                    trees.insert(
                        like.repo.clone(),
                        self.tree(&like.repo, Some(&like.revision))?,
                    );
                }
                let size = trees[&like.repo].files.get(&c.path).map_or(0, |x| x.size);
                parts.push((c.path.clone(), Some(like.id.clone()), c.path.clone(), size));
            }
            out.push(Variant {
                name: path.trim_end_matches(".hgn").into(),
                format: Format::Native,
                size: parts.iter().map(|p| p.3).sum(),
                parts,
                main: path.clone(),
                family: Some(like.id.clone()),
            });
        }
        Ok(out)
    }

    fn gguf_variants(&self, t: &Tree) -> Result<Vec<Variant>> {
        // A Loom package has GGUF files too, which don't run by themselves.
        if t.files.contains_key("model.json") {
            let card: Value = serde_json::from_slice(&self.read(t, "model.json", 4 << 20)?)
                .context("its model.json is damaged")?;
            if !card["loom_version"].is_null() || !card["programs"].is_null() {
                return Ok(vec![]);
            }
        }
        let size = |p: &str| t.files.get(p).map_or(0, |f| f.size);
        let variants = crate::gguf::sets(t.files.keys()).into_iter().map(|s| {
            let parts: Vec<_> = s
                .parts
                .iter()
                .chain(&s.images)
                .map(|p| (p.clone(), None, p.clone(), size(p)))
                .collect();
            Variant {
                name: s.name,
                format: Format::Native,
                size: parts.iter().map(|p| p.3).sum(),
                main: s.parts[0].clone(),
                parts,
                family: None,
            }
        });
        Ok(variants.collect())
    }

    /// Why the engine can't load this version of a model, from the start of its file. None also when
    /// that can't be read: then nothing is claimed.
    pub fn cant_run(&self, e: &Engine, t: &Tree, v: &Variant) -> Option<String> {
        e.gguf.as_ref().filter(|g| !g.architectures.is_empty())?;
        let start = self.read(t, &v.main, TYPE_BYTES).ok()?;
        e.cant_run(&crate::gguf::architecture(&start)?)
    }

    /// A GGUF model, for an engine that runs those.
    fn gguf_model(
        &self,
        e: &Engine,
        t: &Tree,
        v: &Variant,
        id: &str,
        read: &dyn Fn(&str) -> Result<Vec<u8>>,
    ) -> Result<Model> {
        let g = e.gguf.as_ref().context("not a GGUF engine")?;
        let mut files = Vec::new();
        for (path, _, there, _) in &v.parts {
            files.push(ModelFile {
                path: path.clone(),
                sha256: self.sha256(t, there)?,
                from: None,
                convert: None,
            });
        }
        let images = v
            .parts
            .iter()
            .map(|p| p.0.as_str())
            .find(|p| p.to_lowercase().contains("mmproj"));
        let short = t.repo.split('/').next_back().unwrap_or(&t.repo);
        let short = short
            .strip_suffix("-GGUF")
            .or_else(|| short.strip_suffix("-gguf"))
            .unwrap_or(short);
        let mut env = BTreeMap::from([
            (g.model.clone(), format!("{{dir}}/{}", v.main)),
            (g.name.clone(), short.to_owned()),
        ]);
        if let Some(p) = images {
            env.insert(g.images.clone(), format!("{{dir}}/{p}"));
        }
        // The header says it; a file that can't be read now is still worth downloading.
        let header = read(&v.main).ok().and_then(|b| crate::gguf::header(&b));
        let gib = (v.size as f64 / GIB as f64 * 10.0).round() / 10.0;
        let removed = t.refusals_removed || refusals_removed(&v.name);
        let mut tags = Vec::new();
        if images.is_some() {
            tags.push(READS_IMAGES.into());
        }
        if removed {
            tags.push(REFUSALS_REMOVED.into());
        }
        let m = Model {
            borrowed: false,
            id: id.into(),
            name: format!("{short} · {}", quant(&v.name, short)),
            about: t.about(),
            min_memory_gib: 0,
            download_gib: v.size.div_ceil(GIB),
            repo: t.repo.clone(),
            revision: t.commit.clone(),
            env,
            memory_defaults: vec![],
            needs: vec![],
            format: Format::Native,
            memory: Some(crate::gguf::memory(gib, header.as_ref())),
            speed: String::new(),
            reach: None,
            tags,
            files,
        };
        m.check(e)
            .context("this model has files that halOS doesn't trust")?;
        Ok(m)
    }

    fn loom(&self, t: &Tree) -> Result<Option<Variant>> {
        let card: Value = serde_json::from_slice(&self.read(t, "model.json", 4 << 20)?)
            .context("its model.json is damaged")?;
        if card["loom_version"].is_null() && card["programs"].is_null() {
            return Ok(None);
        }
        let skip = |p: &str| {
            p.starts_with('.')
                || p.contains("/.")
                || p.ends_with(".md")
                || p.ends_with(".png")
                || p.ends_with(".jpg")
        };
        let mut parts: Vec<_> = t
            .files
            .iter()
            .filter(|(p, _)| !skip(p))
            .map(|(p, f)| (p.clone(), None, p.clone(), f.size))
            .collect();
        // Weights that stay where their maker published them: the lock file pins each one.
        let lock: Value = if t.files.contains_key("model.json.lock") {
            serde_json::from_slice(&self.read(t, "model.json.lock", 4 << 20)?)
                .context("its model.json.lock is damaged")?
        } else {
            Value::Null
        };
        let mut wanted = Vec::new();
        placed(&card["variants"], &mut wanted);
        for (path, origin) in wanted {
            if t.files.contains_key(&path) || parts.iter().any(|p| p.0 == path) {
                continue;
            }
            let pin = lock["files"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|f| f["origin"] == origin.as_str())
                .with_context(|| format!("the package doesn't pin {origin}"))?;
            parts.push((
                path,
                Some(origin),
                String::new(),
                pin["size"].as_u64().unwrap_or(0),
            ));
        }
        let there = |path: &String| parts.iter().any(|p| &p.0 == path);
        let presets = preset_files(&card);
        if !presets.is_empty() && !presets.iter().any(|files| files.iter().all(there)) {
            bail!(
                "this package's weights have to be converted on a computer first, which halOS \
                 can't do"
            );
        }
        Ok(Some(Variant {
            name: "Loom package".into(),
            format: Format::Loom,
            size: parts.iter().map(|p| p.3).sum(),
            parts,
            main: String::new(),
            family: None,
        }))
    }

    /// Everything halOS needs to download this variant and run it.
    pub fn model(&self, e: &Engine, t: &Tree, v: &Variant, id: &str) -> Result<Model> {
        self.model_with(e, t, v, id, &|path| self.read(t, path, 4 << 20))
    }

    /// The same, with another way to read a small file of it.
    pub fn model_with(
        &self,
        e: &Engine,
        t: &Tree,
        v: &Variant,
        id: &str,
        read: &dyn Fn(&str) -> Result<Vec<u8>>,
    ) -> Result<Model> {
        if e.gguf.is_some() {
            return self.gguf_model(e, t, v, id, read);
        }
        let lock: Value = if v.format == Format::Loom && t.files.contains_key("model.json.lock") {
            serde_json::from_slice(&read("model.json.lock")?)?
        } else {
            Value::Null
        };
        let like = v.family.as_deref().and_then(|f| e.model(f).ok());
        let mut files = Vec::new();
        for (path, from, there, _) in &v.parts {
            files.push(match from {
                None => ModelFile {
                    path: path.clone(),
                    sha256: self.sha256(t, there)?,
                    from: None,
                    convert: None,
                },
                Some(origin) if v.format == Format::Loom => pinned(&lock, path, origin)?,
                Some(_) => {
                    let like = like.context("no family")?;
                    let f = like
                        .files
                        .iter()
                        .find(|f| f.path == *there)
                        .context("no file")?;
                    ModelFile {
                        path: path.clone(),
                        sha256: f.sha256.clone(),
                        from: Some(f.from.clone().unwrap_or(Source {
                            repo: like.repo.clone(),
                            revision: like.revision.clone(),
                            path: f.path.clone(),
                            github: false,
                        })),
                        convert: None,
                    }
                }
            });
        }
        let env = checkpoint_env(e).context("this engine takes no other models")?;
        let main_size = t.files.get(&v.main).map_or(0, |f| f.size);
        let gib = |n: u64| (n as f64 / GIB as f64 * 10.0).round() / 10.0;
        let memory = match like.and_then(|l| Some((l, l.memory.clone()?))) {
            // Files of one family differ in how small the weights are, not in how they run.
            Some((_, mut m)) => {
                let real = gib(main_size);
                if real > m.weights_gib * 0.5 {
                    m.weights_gib = real;
                }
                Some(m)
            }
            None if v.format == Format::Loom => {
                let sizes: Vec<_> = v.parts.iter().map(|p| (p.0.as_str(), p.3)).collect();
                let size = crate::loom::in_memory(&sizes, |path| {
                    let f = files.iter().find(|f| f.path == path)?;
                    self.start_of(t, f).ok()
                });
                Some(crate::loom::loom_memory(gib(size)))
            }
            None => None,
        };
        let short = t.repo.split('/').next_back().unwrap_or(&t.repo);
        let name = match (v.format, v.main.as_str()) {
            (Format::Loom, _) | (_, "model.hgn") => short.to_owned(),
            _ => format!("{short} · {}", v.name),
        };
        let removed = t.refusals_removed || refusals_removed(&v.name);
        let m = Model {
            borrowed: false,
            id: id.into(),
            name,
            about: t.about(),
            min_memory_gib: 0,
            download_gib: v.size.div_ceil(GIB),
            repo: t.repo.clone(),
            revision: t.commit.clone(),
            env: BTreeMap::from([(
                env,
                if v.format == Format::Loom {
                    "{dir}".into()
                } else {
                    format!("{{dir}}/{}", v.main)
                },
            )]),
            memory_defaults: like.map(|l| l.memory_defaults.clone()).unwrap_or_default(),
            needs: vec![],
            format: v.format,
            memory,
            speed: String::new(),
            reach: None,
            tags: removed
                .then(|| REFUSALS_REMOVED.into())
                .into_iter()
                .collect(),
            files,
        };
        m.check(e)
            .context("this package has files that halOS doesn't trust")?;
        Ok(m)
    }

    /// The model the engine file already has for this file, if it is one of those.
    pub fn known<'a>(&self, e: &'a Engine, t: &Tree, v: &Variant) -> Option<&'a Model> {
        e.models.iter().find(|m| {
            m.repo == t.repo
                && match v.format {
                    Format::Native => e.checkpoint(m).is_some_and(|c| c.1 == v.main),
                    Format::Loom => m.format == Format::Loom,
                }
        })
    }
}

/// How many popular models are offered.
const POPULAR: usize = 10;

/// What a list of repositories says about each. Asking for any means naming all.
fn fields() -> String {
    let fields = [
        "downloads",
        "lastModified",
        "tags",
        "gated",
        "gguf",
        "pipeline_tag",
    ];
    fields
        .iter()
        .map(|f| format!("&expand%5B%5D={f}"))
        .collect()
}

/// How much of a GGUF file says what type of model it is.
pub const TYPE_BYTES: u64 = 64 << 10;

/// One repository of a list that Hugging Face answered with.
fn hit(engines: &[std::sync::Arc<Engine>], families: &Families, m: &Value) -> Option<Value> {
    let repo = m["id"].as_str()?;
    let engine = looks_right(engines, repo, &m["tags"]);
    Some(json!({
        "repo": repo,
        "downloads": m["downloads"].as_u64().unwrap_or(0),
        "updated": m["lastModified"].as_str().unwrap_or_default(),
        "runs": engine.is_some(),
        "engine": engine,
        // Hugging Face takes this from one of the repository's files, which may be a helper.
        "cant_run": m["gguf"]["architecture"].as_str().filter(|a| *a != "clip").and_then(|a| {
            engines.iter().find(|e| Some(&e.id) == engine.as_ref())?.cant_run(a)
        }),
        "family": families.of_repo(repo, &m["tags"]),
        "refusals_removed": refusals_removed(repo) || refusals_removed(&m["tags"].to_string()),
        "gated": m["gated"] != false && !m["gated"].is_null(),
        "images": m["pipeline_tag"] == "image-text-to-text",
        // For crate::facts, which takes it out again.
        "header": m["gguf"]["total"].as_u64(),
    }))
}

/// Whether it is a model to talk to, not one for speech, search or ranking.
fn chats(m: &Value) -> bool {
    let talks = m["tags"]
        .as_array()
        .is_some_and(|a| a.iter().any(|t| t == "conversational"));
    let kind = m["pipeline_tag"].as_str();
    talks
        && matches!(
            kind,
            None | Some("text-generation" | "image-text-to-text" | "any-to-any")
        )
}

/// A guess from the number of parameters alone, before any file is chosen: at 4 bits a weight and
/// a little over, three quarters of the memory is left to the weights. Very small models are for
/// trying things out, and are left out.
fn should_fit(parameters: Option<u64>, memory_gib: u64) -> bool {
    parameters
        .is_some_and(|p| p >= 3_000_000_000 && p as f64 * 0.6 <= (memory_gib * GIB) as f64 * 0.75)
}

/// The part of a file's name that says how small its weights are, without the model's name again.
fn quant<'a>(file: &'a str, model: &str) -> &'a str {
    let rest = file
        .get(..model.len())
        .filter(|start| start.eq_ignore_ascii_case(model))
        .map(|_| file[model.len()..].trim_start_matches(['-', '_', '.']));
    rest.filter(|r| !r.is_empty()).unwrap_or(file)
}

/// The first heading of a model card.
pub fn title(card: &str) -> Option<&str> {
    card.lines().find_map(|l| l.trim().strip_prefix("# "))
}

/// The variable an engine for Halogen's own files takes a model of the user's in. Loom packages
/// run on such an engine only.
pub fn checkpoint_env(e: &Engine) -> Option<String> {
    let own = e.gguf.is_none();
    // Halogen's files are .hgn. Another engine that names a file, such as a GGUF, isn't one.
    let mut files = e.models.iter().filter_map(|m| e.checkpoint(m));
    files.find(|c| own && c.1.ends_with(".hgn")).map(|c| c.0)
}

/// Every { path, origin } in a Loom package's card.
fn placed(v: &Value, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(o) => {
            if let (Some(p), Some(from)) = (
                o.get("path").and_then(Value::as_str),
                o.get("origin").and_then(Value::as_str),
            ) {
                out.push((p.into(), from.into()));
            }
            o.values().for_each(|v| placed(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| placed(v, out)),
        _ => {}
    }
}

/// The weight files of each preset of a package.
fn preset_files(card: &Value) -> Vec<Vec<String>> {
    let presets = card["presets"].as_object();
    let files = |preset: &Value| -> Vec<String> {
        let of = |k: &str| preset[k].as_str().unwrap_or_default();
        let groups = &card["variants"][of("variant")]["services"][of("service")]["parameters"];
        groups
            .as_object()
            .into_iter()
            .flatten()
            .flat_map(|g| g.1["files"].as_array().into_iter().flatten())
            .filter_map(|f| f["path"].as_str().map(str::to_owned))
            .collect()
    };
    presets
        .into_iter()
        .flatten()
        .map(|p| files(p.1))
        .filter(|f| !f.is_empty())
        .collect()
}

/// Where a Loom package's "@name/file" is, and its hash.
fn pinned(lock: &Value, path: &str, origin: &str) -> Result<ModelFile> {
    let (name, file) = origin
        .strip_prefix('@')
        .and_then(|o| o.split_once('/'))
        .context("bad origin")?;
    let o = &lock["origins"][name];
    let pin = lock["files"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| f["origin"] == origin);
    let revision = o["resolved"]["revision"]
        .as_str()
        .or(o["requested"]["revision"].as_str());
    let (Some(repo), Some(revision), Some(sha)) = (
        o["requested"]["repository"].as_str(),
        revision,
        pin.and_then(|p| p["sha256"].as_str()),
    ) else {
        bail!("the package doesn't say where {origin} comes from");
    };
    Ok(ModelFile {
        path: path.into(),
        sha256: sha.into(),
        from: Some(Source {
            repo: repo.into(),
            revision: revision.into(),
            path: file.into(),
            github: false,
        }),
        convert: None,
    })
}

/// The engine that seems to run it. Only the list of files tells for sure.
fn looks_right(engines: &[std::sync::Arc<Engine>], repo: &str, tags: &Value) -> Option<String> {
    let name = repo.to_lowercase();
    let tag = |t: &str| tags.as_array().is_some_and(|a| a.iter().any(|x| x == t));
    if let Some(e) = engines
        .iter()
        .find(|e| e.all_models().any(|m| m.repo == repo))
    {
        return Some(e.id.clone());
    }
    if tag("gguf") || name.contains("gguf") {
        // Loom packages are tagged so too, and are Halogen's.
        if !(tag("loom") || name.ends_with("-loom")) {
            return engines
                .iter()
                .find(|e| e.gguf.is_some())
                .map(|e| e.id.clone());
        }
    }
    let fits = tag("halogen")
        || tag("loom")
        || name.contains("halogen")
        || name.ends_with("-hgn")
        || name.ends_with("-loom");
    let e = engines
        .iter()
        .find(|e| fits && checkpoint_env(e).is_some())?;
    Some(e.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stars_in_a_list_are_no_hash() {
        let hash = "ab".repeat(32);
        assert_eq!(published(&json!(hash)), Some(hash));
        assert_eq!(published(&json!("*".repeat(64))), None);
        assert_eq!(published(&Value::Null), None);
    }

    #[test]
    fn only_halogen_takes_halogen_files() {
        let engines =
            halos::engine::load_all(
                &[concat!(env!("CARGO_MANIFEST_DIR"), "/../../engines").into()],
            );
        let takes: Vec<_> = engines
            .iter()
            .filter(|e| checkpoint_env(e).is_some())
            .map(|e| e.id.as_str())
            .collect();
        assert_eq!(takes, ["halogen"]);
        // A new engine that isn't proven never comes before one that is.
        assert_eq!(engines[0].id, "halogen");
        assert!(engines.is_sorted_by_key(|e| e.experimental));
    }

    #[test]
    fn a_model_from_another_site_is_known_by_what_was_written_of_it() {
        let mut tree = Tree {
            repo: "maker/model".into(),
            commit: String::new(),
            files: BTreeMap::new(),
            mirror: None,
            on_share: None,
            refusals_removed: false,
        };
        assert_eq!(mirror_of(&tree.about()), None);
        for (site, source) in [("OpenFace", "openface"), ("Pirate Face", "pirateface")] {
            tree.mirror = Some(site);
            assert_eq!(mirror_of(&tree.about()), Some(source));
        }
    }

    #[test]
    fn a_loom_package_says_where_its_weights_are() {
        let card = json!({ "gguf": { "model": { "files": [
            { "path": "parameter/a.gguf", "format": "gguf", "origin": "@checkpoint/sub/a.gguf" } ] } } });
        let mut found = vec![];
        placed(&card, &mut found);
        assert_eq!(
            found,
            [("parameter/a.gguf".into(), "@checkpoint/sub/a.gguf".into())]
        );
        let lock = json!({ "origins": { "checkpoint": { "requested": { "repository": "o/r", "revision": "main" },
            "resolved": { "revision": "c0" } } }, "files": [{ "origin": "@checkpoint/sub/a.gguf", "size": 1, "sha256": "aa" }] });
        let f = pinned(&lock, "parameter/a.gguf", "@checkpoint/sub/a.gguf").unwrap();
        let s = f.from.unwrap();
        assert_eq!(
            (s.repo.as_str(), s.revision.as_str(), s.path.as_str()),
            ("o/r", "c0", "sub/a.gguf")
        );
        assert!(pinned(&lock, "x", "@other/x").is_err());
    }

    #[test]
    fn popular_models_are_for_chat_and_fit() {
        // gpt-oss 120B, and a model of 750 billion parameters.
        assert!(should_fit(Some(116_829_156_672), 128));
        assert!(!should_fit(Some(116_829_156_672), 64));
        assert!(!should_fit(Some(748_500_000_000), 192));
        assert!(!should_fit(Some(999_885_952), 128));
        assert!(!should_fit(None, 128));
        let m = |tags: &[&str], kind: Option<&str>| json!({ "tags": tags, "pipeline_tag": kind });
        assert!(chats(&m(&["gguf", "conversational"], None)));
        assert!(chats(&m(&["conversational"], Some("image-text-to-text"))));
        assert!(!chats(&m(&["gguf"], Some("feature-extraction"))));
        assert!(!chats(&m(
            &["conversational"],
            Some("automatic-speech-recognition")
        )));
    }

    #[test]
    fn repository_names() {
        assert!(is_repo("a/b-c.d_e"));
        for bad in ["a", "a/", "/b", "a/../b", "a/b/c", "a/b?x", "a/.b"] {
            assert!(!is_repo(bad), "{bad}");
        }
        assert_eq!(enc("a b&c"), "a%20b%26c");
    }
}
