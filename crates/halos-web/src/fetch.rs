//! Fetches one address, and follows its redirects itself, so that each one is checked like the
//! first. No cookies, no sign-ins, no proxy.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail, ensure};
use futures_util::StreamExt;
use reqwest::dns::{Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, CONTENT_TYPE, LOCATION, USER_AGENT};
use reqwest::{Client, Url, redirect};
use texting_robots::Robot;

use crate::net::{self, Rules};

const MOST_REDIRECTS: usize = 5;
/// The most that is taken of one page or PDF, after unpacking.
const LARGEST: usize = 8 << 20;
const LARGEST_ROBOTS: usize = 500 << 10;
/// How long what a site's robots.txt says is kept.
const ROBOTS_LAST: Duration = Duration::from_secs(3600);
const MOST_SITES: usize = 500;
/// Requests to one site are at least this far apart, or as far as it asks, up to the second.
const APART: Duration = Duration::from_secs(1);
const FARTHEST_APART: Duration = Duration::from_secs(10);
/// The longest a request waits for its turn at a busy site.
const LONGEST_WAIT: Duration = Duration::from_secs(15);

pub fn agent() -> String {
    format!(
        "halOS/{} (+https://github.com/n4berius/halOS)",
        env!("CARGO_PKG_VERSION")
    )
}

/// Looks names up, and passes on only addresses that may be reached. The connection goes to one
/// of these, so a name can't give another answer in between.
struct Checked(Rules);

impl Resolve for Checked {
    fn resolve(&self, name: Name) -> Resolving {
        let rules = self.0;
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str().to_owned(), 0)).await?;
            let own = net::own_networks();
            let good: Vec<SocketAddr> = found.filter(|a| rules.address(a.ip(), &own)).collect();
            if good.is_empty() {
                return Err(net::REFUSED.into());
            }
            Ok(Box::new(good.into_iter()) as Box<dyn Iterator<Item = SocketAddr> + Send>)
        })
    }
}

/// What a site said about being read.
#[derive(Clone)]
enum Said {
    Anything,
    Nothing,
    This(Arc<Robot>),
}

pub struct Fetcher {
    http: Client,
    rules: Rules,
    robots: Mutex<HashMap<String, (Instant, Said)>>,
    turns: Mutex<HashMap<String, Instant>>,
}

pub struct Page {
    /// Where it was found, after redirects.
    pub url: Url,
    pub kind: String,
    pub body: Vec<u8>,
}

struct Got {
    status: u16,
    location: Option<String>,
    kind: String,
    body: Vec<u8>,
}

/// The sentence at the root of a failed request.
fn why(e: reqwest::Error) -> anyhow::Error {
    if e.is_timeout() {
        return anyhow!("The site took too long to answer.");
    }
    let mut at: &dyn std::error::Error = &e;
    while let Some(next) = at.source() {
        at = next;
    }
    if at.to_string() == net::REFUSED {
        anyhow!(net::REFUSED)
    } else {
        anyhow!("The site can't be reached.")
    }
}

impl Fetcher {
    pub fn new(rules: Rules) -> Result<Fetcher> {
        let http = Client::builder()
            .no_proxy()
            .redirect(redirect::Policy::none())
            .referer(false)
            .dns_resolver(Checked(rules))
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Fetcher {
            http,
            rules,
            robots: Default::default(),
            turns: Default::default(),
        })
    }

    /// One request, without following. `most`: what is read of the body; `cut`: whether more
    /// than that is dropped instead of refused.
    async fn once(&self, url: &Url, most: usize, cut: bool) -> Result<Got> {
        self.rules.url(url)?;
        let r = self
            .http
            .get(url.clone())
            .header(USER_AGENT, agent())
            .header(
                ACCEPT,
                "text/html,application/xhtml+xml,text/plain,application/pdf;q=0.9,*/*;q=0.5",
            )
            .send()
            .await
            .map_err(why)?;
        let header = |n| {
            let v: Option<&reqwest::header::HeaderValue> = r.headers().get(n);
            v.and_then(|v| v.to_str().ok()).map(str::to_owned)
        };
        let (status, location) = (r.status().as_u16(), header(LOCATION));
        let kind = header(CONTENT_TYPE).unwrap_or_default().to_lowercase();
        let mut body = Vec::new();
        let mut parts = r.bytes_stream();
        while let Some(part) = parts.next().await {
            let part = part.map_err(why)?;
            if body.len() + part.len() > most {
                ensure!(cut, "That page is too large to read.");
                body.extend_from_slice(&part[..most - body.len()]);
                break;
            }
            body.extend_from_slice(&part);
        }
        Ok(Got {
            status,
            location,
            kind,
            body,
        })
    }

    /// The robots.txt of a site: none there means anything may be read; a site that can't say
    /// is left alone.
    async fn said(&self, url: &Url) -> Said {
        let site = url.origin().ascii_serialization();
        if let Some((at, said)) = lock(&self.robots).get(&site)
            && at.elapsed() < ROBOTS_LAST
        {
            return said.clone();
        }
        let said = self.ask_robots(url).await;
        let mut all = lock(&self.robots);
        if all.len() >= MOST_SITES {
            all.clear();
        }
        all.insert(site, (Instant::now(), said.clone()));
        said
    }

    async fn ask_robots(&self, url: &Url) -> Said {
        let Ok(mut at) = url.join("/robots.txt") else {
            return Said::Nothing;
        };
        for _ in 0..=MOST_REDIRECTS {
            let Ok(got) = self.once(&at, LARGEST_ROBOTS, true).await else {
                return Said::Nothing;
            };
            match got.status {
                200..=299 => {
                    return match Robot::new("halOS", &got.body) {
                        Ok(r) => Said::This(Arc::new(r)),
                        Err(_) => Said::Anything,
                    };
                }
                300..=399 => match got.location.and_then(|l| at.join(&l).ok()) {
                    Some(next) => at = next,
                    None => return Said::Anything,
                },
                429 | 500.. => return Said::Nothing,
                _ => return Said::Anything,
            }
        }
        Said::Anything
    }

    /// Waits for this request's turn at a site.
    async fn turn(&self, url: &Url, asked: Option<f32>) -> Result<()> {
        let apart = asked
            .and_then(|s| Duration::try_from_secs_f32(s).ok())
            .unwrap_or_default()
            .clamp(APART, FARTHEST_APART);
        let host = url.host_str().unwrap_or_default().to_owned();
        let wait = {
            let mut turns = lock(&self.turns);
            let now = Instant::now();
            turns.retain(|_, next| *next > now);
            let next = turns.get(&host).copied().unwrap_or(now);
            ensure!(
                next - now <= LONGEST_WAIT,
                "Too many pages of this site are being read at once. Try again shortly."
            );
            turns.insert(host, next + apart);
            next - now
        };
        tokio::time::sleep(wait).await;
        Ok(())
    }

    pub async fn page(&self, mut url: Url) -> Result<Page> {
        for _ in 0..=MOST_REDIRECTS {
            url.set_fragment(None);
            // Before robots.txt, so that a refused address is told as that.
            self.rules.url(&url)?;
            let delay = match self.said(&url).await {
                Said::Anything => None,
                Said::This(r) if r.allowed(url.as_str()) => r.delay,
                Said::This(_) => bail!("This site asks programs not to read this page."),
                Said::Nothing => {
                    // Say why, if the address itself is the trouble.
                    self.once(&url, 0, true).await?;
                    bail!("The site can't say whether it may be read, so halOS leaves it.")
                }
            };
            self.turn(&url, delay).await?;
            let got = self.once(&url, LARGEST, false).await?;
            match got.status {
                200..=299 => {
                    return Ok(Page {
                        url,
                        kind: got.kind,
                        body: got.body,
                    });
                }
                301 | 302 | 303 | 307 | 308 => {
                    let next = got.location.and_then(|l| url.join(&l).ok());
                    url = next.ok_or_else(|| anyhow!("The site sent halOS nowhere."))?;
                }
                401 | 403 => bail!("The site doesn't let halOS read this page."),
                429 => bail!("The site says it is asked too often. Try again later."),
                s => bail!("The site answered with error {s}."),
            }
        }
        bail!("The site sends halOS in circles.")
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
