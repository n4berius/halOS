//! A machine on a network without internet. halOS Nexus then passes on what halOS downloads:
//! halOS's updates, the containers of engines and add-ons, and the engine files.
//!
//! Only where things come from changes. Every check of them stays on this machine: the signature of
//! halOS and of each engine file, and the digest of each container. The settings for containers point
//! podman and bootc at a door on this machine only, which asks Nexus over the link's certificates.
//! There is no way around it to the internet: without Nexus, a download fails.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::{Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};

use super::{lock, tls};
use crate::Shared;
use crate::app::App;

/// Where podman, bootc and halosd itself ask, on this machine only.
pub const PORT: u16 = 8742;
/// The registries that halOS and what it runs come from.
const REGISTRIES: [&str; 2] = ["ghcr.io", "docker.io"];

/// The port where Nexus passes downloads on, while it does. None: this machine downloads itself.
fn port(app: &App) -> Option<u16> {
    let k = lock(&app.pool.kept);
    k.lead.as_ref().filter(|l| l.nexus).and_then(|l| l.closed)
}

/// Whether halOS Nexus passes on what this machine downloads.
pub fn is_closed(app: &App) -> bool {
    port(app).is_some()
}

fn door() -> String {
    std::env::var("HALOS_LISTEN_NEXUS").unwrap_or_else(|_| format!("127.0.0.1:{PORT}"))
}

/// Where the engine files are asked for, while Nexus passes them on.
pub fn engine_feed(app: &App) -> Option<String> {
    is_closed(app).then(|| format!("http://{}/engines", door()))
}

fn containers(app: &App) -> PathBuf {
    if app.env.dev() {
        app.env.secure.join("containers")
    } else {
        "/etc/containers".into()
    }
}

/// The two settings files, and what goes in them.
fn settings(dir: &Path, door: &str) -> [(PathBuf, String); 2] {
    const HEAD: &str = "# Written by halOS while halOS Nexus passes downloads on. Don't edit it.\n";
    // A new place for each registry, not a mirror: a mirror falls back to the registry itself.
    let places: String = REGISTRIES
        .iter()
        .map(|r| {
            format!("[[registry]]\nprefix = \"{r}\"\nlocation = \"{door}/{r}\"\ninsecure = true\n")
        })
        .collect();
    // Where the approvals of halOS versions are looked for. /etc/containers/policy.json, which
    // demands one, names ghcr.io/n4berius/halos and stays as it is.
    let approvals =
        format!("docker:\n  {door}/ghcr.io/n4berius/halos:\n    use-sigstore-attachments: true\n");
    [
        (
            dir.join("registries.conf.d/50-halos-nexus.conf"),
            format!("{HEAD}{places}"),
        ),
        (
            dir.join("registries.d/halos-nexus.yaml"),
            format!("{HEAD}{approvals}"),
        ),
    ]
}

/// Writes the settings for containers, or takes them away.
pub fn write(app: &App, on: bool) -> Result<()> {
    for (file, text) in settings(&containers(app), &door()) {
        if on {
            halos::system::write_file(&file, text.as_bytes(), 0o644)?;
        } else if let Err(e) = std::fs::remove_file(&file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(e).with_context(|| format!("can't remove {}", file.display()));
        }
    }
    Ok(())
}

/// Puts the settings files as they should be, once what is kept has been read.
pub fn sync(app: &App) {
    if let Err(e) = write(app, is_closed(app)) {
        eprintln!("halosd: downloads through halOS Nexus: {e:#}");
    }
}

/// Listens on this machine only. It refuses everything while Nexus passes nothing on.
pub async fn listen(app: Shared) -> Result<()> {
    let door = door();
    let l = tokio::net::TcpListener::bind(&door)
        .await
        .with_context(|| format!("can't listen on {door}"))?;
    let routes = Router::new().fallback(pass).with_state(app);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(l, routes).await {
            eprintln!("halosd: downloads through halOS Nexus stopped: {e:#}");
        }
    });
    Ok(())
}

/// Whether this is something Nexus passes on: a question to a registry, or an engine file.
fn asks_for_a_download(method: &Method, path: &str) -> bool {
    (method == Method::GET || method == Method::HEAD)
        && (path.starts_with("/v2/") || path.starts_with("/engines/"))
        && !path.split('/').any(|p| p == ".." || p == ".")
        && !path.contains('%')
}

fn no(status: StatusCode, why: &'static str) -> Response {
    (status, why).into_response()
}

/// Asks Nexus, and hands its answer on as it comes.
async fn pass(State(app): State<Shared>, req: Request) -> Response {
    // Without the body, which nothing here has.
    let (req, _) = req.into_parts();
    if !asks_for_a_download(&req.method, req.uri.path()) {
        return no(StatusCode::NOT_FOUND, "no such thing");
    }
    match ask(&app, &req).await {
        Ok(r) => r,
        Err(e) => {
            eprintln!("halosd: halOS Nexus: {e:#}");
            no(StatusCode::BAD_GATEWAY, "halOS Nexus doesn't answer")
        }
    }
}

async fn ask(app: &Shared, req: &Parts) -> Result<Response> {
    let (me, lead) = {
        let k = lock(&app.pool.kept);
        (k.identity.clone(), k.lead.clone())
    };
    let (Some(me), Some(lead)) = (me, lead.filter(|l| l.nexus && l.closed.is_some())) else {
        return Ok(no(StatusCode::FORBIDDEN, "halOS Nexus passes nothing on"));
    };
    // Only the path goes on. What podman and bootc ask needs no query, so one is dropped.
    let to = std::net::SocketAddr::new(lead.address, lead.closed.unwrap_or_default());
    // The very Nexus that was paired with, and nobody else at its address.
    let client = tls::client(&me, tls::Pin::to(&lead.cert))?;
    let mut ask = client
        .request(
            req.method.clone(),
            format!("https://{to}{}", req.uri.path()),
        )
        // For the whole of an answer, a layer of several GB included.
        .timeout(Duration::from_secs(6 * 3600));
    for name in [header::ACCEPT, header::RANGE] {
        for value in req.headers.get_all(&name) {
            ask = ask.header(&name, value);
        }
    }
    let r = ask.send().await?;
    let status = r.status();
    let mut headers = HeaderMap::new();
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::HeaderName::from_static("docker-content-digest"),
    ] {
        if let Some(value) = r.headers().get(&name) {
            headers.insert(name, value.clone());
        }
    }
    let body = axum::body::Body::from_stream(r.bytes_stream());
    Ok((status, headers, body).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_downloads_are_passed_on() {
        let get = |p| asks_for_a_download(&Method::GET, p);
        assert!(get("/v2/") && get("/v2/ghcr.io/a/b/blobs/sha256:00"));
        assert!(get("/engines/halogen.json.sig"));
        assert!(!get("/api/models") && !get("/engines/../x") && !get("/v2/%2e%2e/x"));
        assert!(!asks_for_a_download(
            &Method::POST,
            "/v2/ghcr.io/a/b/blobs/uploads/"
        ));
    }

    #[test]
    fn the_settings_give_containers_no_other_way() {
        let [(_, places), (_, approvals)] = settings(Path::new("/x"), "127.0.0.1:8742");
        for r in REGISTRIES {
            assert!(places.contains(&format!("location = \"127.0.0.1:8742/{r}\"")));
        }
        assert!(!places.contains("mirror"));
        assert!(approvals.contains("127.0.0.1:8742/ghcr.io/n4berius/halos:"));
    }
}
