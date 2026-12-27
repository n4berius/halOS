//! Where models are downloaded from: the choice on the Get models page, and what it means for a
//! download. See torrent.rs for the two sites other than Hugging Face, and vpn.rs.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use halos::engine::Model;
use halos::model::{Watch, sha256_of};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, refuse};
use crate::auth::Admin;
use crate::hub::{Hub, Tree};
use crate::torrent::{self, Listing, Net, Site, Wanted};
use crate::vpn;
use crate::{Body, Shared};

fn chosen(app: &App) -> (Site, String) {
    app.web(|w| (w.download_from, w.vpn.clone()))
        .unwrap_or_default()
}

/// The way to the sites. With a VPN set up there is no other one: a tunnel that can't be made
/// is an error.
fn net(app: &App, profile: &str) -> Result<Net> {
    let dev = app.env.dev();
    let tunnel = if profile.is_empty() || dev {
        None
    } else {
        vpn::up(profile)?;
        Some(vpn::NAMESPACE)
    };
    Ok(Net { tunnel, dev })
}

fn ask(app: &App, repo: &str) -> Result<Option<(Net, Listing)>> {
    let (site, profile) = chosen(app);
    if site == Site::HuggingFace {
        return Ok(None);
    }
    let net = net(app, &profile)?;
    let listing = torrent::listing(&app.env, &net, site, repo)?;
    Ok(Some((net, listing)))
}

/// The files of a repository: from Hugging Face, or from the chosen site when that fails.
pub fn tree(app: &App, hub: &Hub, repo: &str) -> Result<Tree> {
    hub.tree(repo, None).or_else(|e| match ask(app, repo)? {
        Some((_, listing)) => Ok(Tree {
            mirror: Some(listing.site.name()),
            ..listing.tree()
        }),
        None => Err(e),
    })
}

/// How large a model is, by the chosen site. None when Hugging Face is the choice, or it can't say.
pub fn sizes(app: &App, m: &Model) -> Option<u64> {
    let mut total = 0;
    for (repo, files) in by_repo(m) {
        let (_, listing) = ask(app, &repo).ok()??;
        for f in files {
            total += listing.files.get(&f.0)?.size;
        }
    }
    Some(total)
}

/// What a torrent can bring: path in the repository, path in the model's folder and hash. Files
/// from GitHub and files that halOS converts come as ever.
fn by_repo(m: &Model) -> BTreeMap<String, Vec<(String, String, String)>> {
    let mut out: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for f in &m.files {
        if f.convert.is_some() || f.from.as_ref().is_some_and(|s| s.github) {
            continue;
        }
        let (repo, path) = match &f.from {
            Some(s) => (&s.repo, &s.path),
            None => (&m.repo, &f.path),
        };
        let file = (path.clone(), f.path.clone(), f.sha256.clone());
        out.entry(repo.clone()).or_default().push(file);
    }
    out
}

/// One download's way to a site other than Hugging Face.
pub struct Torrents {
    pub site: Site,
    net: Net,
}

impl Torrents {
    pub fn new(app: &App) -> Result<Option<Torrents>> {
        let (site, profile) = chosen(app);
        if site == Site::HuggingFace {
            return Ok(None);
        }
        let net = net(app, &profile)?;
        Ok(Some(Torrents { site, net }))
    }

    /// Brings the model's files that aren't here yet. Answers with those it brought.
    pub fn fetch(
        &mut self,
        app: &Shared,
        m: &Model,
        dir: &Path,
        watch: &dyn Watch,
    ) -> Result<HashSet<String>> {
        let mut done = HashSet::new();
        for (repo, files) in by_repo(m) {
            let files: Vec<_> = files
                .into_iter()
                .filter(|f| !sha256_of(&dir.join(&f.1)).is_ok_and(|h| h == f.2))
                .collect();
            if files.is_empty() {
                continue;
            }
            let listing = torrent::listing(&app.env, &self.net, self.site, &repo)?;
            // Hugging Face's sizes, or the site's own when it can't be asked. The free space was
            // checked against the same.
            let sizes = crate::jobs::sizes(&crate::models::hub(app), m).ok();
            let wanted = files
                .into_iter()
                .map(|(path, to, sha256)| {
                    let size = match &sizes {
                        Some(all) => all.get(&to).copied(),
                        None => listing.files.get(&path).map(|f| f.size),
                    };
                    Ok(Wanted {
                        size: size.with_context(|| {
                            format!(
                                "{} doesn't have {path}. Set Download from to Hugging Face",
                                self.site.name()
                            )
                        })?,
                        path,
                        sha256,
                        to: dir.join(to),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let t = listing.torrent(&self.net)?;
            torrent::fetch(
                &self.net,
                self.site,
                &t,
                &wanted,
                &app.env.models,
                dir,
                watch,
            )?;
            for w in wanted {
                let to =
                    w.to.strip_prefix(dir)
                        .context("outside the model's folder")?;
                done.insert(to.to_string_lossy().into_owned());
            }
        }
        Ok(done)
    }
}

/// The choice, and the VPN's server. The file itself has keys in it and never leaves halOS.
fn now(app: &App) -> Value {
    let (site, profile) = chosen(app);
    let server = vpn::read(&profile).ok().map(|p| p.endpoint);
    json!({ "from": site, "vpn": server })
}

pub async fn get(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    Ok(Json(now(&app)))
}

#[derive(Deserialize)]
pub struct Change {
    from: Option<Site>,
    /// The text of a WireGuard file. Empty: no VPN.
    vpn: Option<String>,
}

pub async fn change(
    State(app): State<Shared>,
    _: Admin,
    Body(b): Body<Change>,
) -> Answer<Json<Value>> {
    blocking(move || {
        if let Some(text) = b.vpn.as_deref().filter(|t| !t.trim().is_empty())
            && let Err(e) = vpn::read(text)
        {
            return refuse(StatusCode::BAD_REQUEST, crate::app::sentence(&e));
        }
        app.change_web(|w| {
            if let Some(from) = b.from {
                w.download_from = from;
            }
            if let Some(text) = &b.vpn {
                w.vpn = text.trim().to_owned();
            }
            Ok(())
        })
        .map_err(|f| bad(anyhow::anyhow!(f.1)))?;
        // A removed or replaced tunnel goes at once. The next download makes the new one.
        if b.vpn.is_some() && !app.env.dev() {
            vpn::down();
        }
        Ok(Json(now(&app)))
    })
    .await
}
