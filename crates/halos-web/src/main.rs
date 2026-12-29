//! `halos-web` reads web pages for halosd, apart from it: it runs as a user of its own, sees none
//! of halOS's files, and the system keeps it away from the local network (see its unit file).
//!
//! halosd asks over a socket, one line of JSON each way.

mod fetch;
mod net;
mod text;

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;

const SOCKET: &str = "/run/halos-web/web.sock";
/// Pages worked on at once.
const AT_ONCE: usize = 4;
/// The longest one page takes, redirects and waiting included.
const PATIENCE: Duration = Duration::from_secs(45);

#[derive(Deserialize)]
struct Asked {
    url: String,
    #[serde(default)]
    offset: usize,
}

async fn read(fetcher: &fetch::Fetcher, asked: Asked) -> Result<Value> {
    let url = reqwest::Url::parse(asked.url.trim())
        .map_err(|_| anyhow!("Give the whole address, such as https://example.org/page."))?;
    let page = fetcher.page(url).await?;
    let at = page.url.to_string();
    let found = at.clone();
    // A file made to be hard to read must not take the service with it.
    let t = tokio::task::spawn_blocking(move || text::read(&page.kind, &page.body, &found))
        .await
        .map_err(|_| anyhow!("That page can't be read."))??;
    let (part, more) = text::part(&t.text, asked.offset);
    Ok(json!({ "url": at, "title": t.title, "text": part, "more": more }))
}

async fn serve(fetcher: &fetch::Fetcher, stream: UnixStream) -> Result<()> {
    let (from, mut to) = stream.into_split();
    let mut line = String::new();
    BufReader::new(from.take(16 << 10))
        .read_line(&mut line)
        .await?;
    let answer = match serde_json::from_str(&line) {
        Ok(asked) => match tokio::time::timeout(PATIENCE, read(fetcher, asked)).await {
            Ok(Ok(page)) => page,
            Ok(Err(e)) => json!({ "error": e.to_string() }),
            Err(_) => json!({ "error": "Reading that page took too long." }),
        },
        Err(_) => json!({ "error": "halOS asked in a way that can't be read." }),
    };
    to.write_all(format!("{answer}\n").as_bytes()).await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let path = std::env::var_os("HALOS_WEB_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| SOCKET.into());
    // For tests only: one local address that may be read, where their pretend site is.
    let test = match std::env::var("HALOS_WEB_TEST_ALLOW") {
        Ok(a) => Some(a.parse().context("HALOS_WEB_TEST_ALLOW")?),
        Err(_) => None,
    };
    let fetcher = Arc::new(fetch::Fetcher::new(net::Rules { test })?);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)
        .with_context(|| format!("couldn't listen at {}", path.display()))?;
    // Only halosd, which is root, gets in.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let room = Arc::new(Semaphore::new(AT_ONCE));
    loop {
        let (stream, _) = listener.accept().await?;
        let turn = room.clone().acquire_owned().await?;
        let fetcher = fetcher.clone();
        tokio::spawn(async move {
            if let Err(e) = serve(&fetcher, stream).await {
                eprintln!("halos-web: {e:#}");
            }
            drop(turn);
        });
    }
}
