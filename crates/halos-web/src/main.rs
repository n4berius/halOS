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
use std::sync::mpsc::{self, RecvTimeoutError};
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
/// The longest the text of one page or PDF is worked out.
const PARSE: Duration = Duration::from_secs(20);

/// Does `work` on a thread of its own, and calls `stuck` if it isn't done in `limit`. A thread
/// can't be stopped, so the watch is a thread too: it stays when the one who asked has given up.
fn watched<T: Send + 'static>(
    limit: Duration,
    stuck: impl FnOnce() + Send + 'static,
    work: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    tokio::task::spawn_blocking(move || {
        let (done, wait) = mpsc::channel::<()>();
        std::thread::spawn(move || {
            if wait.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                stuck();
            }
        });
        let out = work();
        drop(done);
        out
    })
}

/// A file that never ends being read would keep its thread for good, and in time all of them. So
/// the service ends, and systemd starts a clean one.
fn give_up() {
    eprintln!("halos-web: working out a page's text didn't end; starting again");
    std::process::exit(1);
}

#[derive(Deserialize)]
struct Asked {
    url: String,
    #[serde(default)]
    offset: usize,
    /// All of the text at once, not a part: for documentation halOS keeps.
    #[serde(default)]
    whole: bool,
}

async fn read(fetcher: &fetch::Fetcher, asked: Asked) -> Result<Value> {
    let url = reqwest::Url::parse(asked.url.trim())
        .map_err(|_| anyhow!("Give the whole address, such as https://example.org/page."))?;
    let page = fetcher.page(url).await?;
    let at = page.url.to_string();
    let found = at.clone();
    // A file made to be hard to read must not take the service with it.
    let parse = move || text::read(&page.kind, &page.body, &found);
    let t = watched(PARSE, give_up, parse)
        .await
        .map_err(|_| anyhow!("That page can't be read."))??;
    if asked.whole {
        return Ok(json!({ "url": at, "title": t.title, "text": t.text }));
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_parse_that_never_ends_is_noticed_also_after_the_caller_left() {
        let (tell, told) = mpsc::channel();
        let (release, held) = mpsc::channel::<()>();
        let slow = watched(
            Duration::from_millis(50),
            move || tell.send(()).unwrap(),
            move || held.recv(),
        );
        drop(slow);
        told.recv_timeout(Duration::from_secs(5)).unwrap();
        release.send(()).unwrap();
    }

    #[tokio::test]
    async fn a_parse_that_ends_is_left_alone() {
        let (tell, told) = mpsc::channel();
        let quick = watched(Duration::from_secs(5), move || tell.send(()).unwrap(), || 1);
        assert_eq!(quick.await.unwrap(), 1);
        // The watch ends without calling, which drops its end.
        let left = told.recv_timeout(Duration::from_secs(2));
        assert_eq!(left, Err(RecvTimeoutError::Disconnected));
    }
}
