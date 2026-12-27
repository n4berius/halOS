//! Serves the web page and the model API, with bounds: an address holds only so many connections,
//! all together only so many, and a connection that asks for nothing is closed.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Request};
use axum::serve::Listener;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite};
use tower::ServiceExt;

use crate::app::lock;
use crate::visitor::Visitor;

/// How long a connection may take to say what it asks for, also between two requests. Longer than
/// reverse proxies keep a connection that has nothing to do.
const ASKS_WITHIN: Duration = Duration::from_secs(150);
/// Connections of one address at a time, and of all together, on one listener.
pub const WEB: Most = Most {
    each: 256,
    all: 8192,
};

#[derive(Clone, Copy)]
pub struct Most {
    pub each: usize,
    pub all: usize,
}

/// The connections that are open on one listener.
#[derive(Clone)]
pub struct Open {
    most: Most,
    counts: Arc<Mutex<Counts>>,
}

#[derive(Default)]
struct Counts {
    all: usize,
    by: HashMap<IpAddr, usize>,
}

/// The place of one connection, given back when it closes.
pub struct Place {
    counts: Arc<Mutex<Counts>>,
    from: IpAddr,
}

impl Open {
    pub fn new(most: Most) -> Open {
        Open {
            most,
            counts: Arc::default(),
        }
    }

    /// None: there are too many. `many` is for an address that stands for many visitors, such as a
    /// reverse proxy: only all together counts for it.
    pub fn place(&self, from: IpAddr, many: impl FnOnce() -> bool) -> Option<Place> {
        // One home shares the first half of an IPv6 address.
        let from = Visitor::of(from, None).from;
        let full = {
            let c = lock(&self.counts);
            if c.all >= self.most.all {
                return None;
            }
            c.by.get(&from).is_some_and(|n| *n >= self.most.each)
        };
        // Asked without the lock, since it can look at the settings.
        if full && !many() {
            return None;
        }
        let mut c = lock(&self.counts);
        c.all += 1;
        *c.by.entry(from).or_default() += 1;
        Some(Place {
            counts: self.counts.clone(),
            from,
        })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut c = lock(&self.counts);
        c.all -= 1;
        if let Some(n) = c.by.get_mut(&self.from) {
            *n -= 1;
            if *n == 0 {
                c.by.remove(&self.from);
            }
        }
    }
}

/// Serves `pages` on the listener. `visitor` says who a connection is from, and `many` whether an
/// address stands for many visitors.
pub async fn serve<L>(
    mut listener: L,
    pages: Router,
    visitor: impl Fn(&L::Io, SocketAddr) -> Visitor,
    many: impl Fn(IpAddr) -> bool,
) where
    L: Listener<Addr = SocketAddr>,
    L::Io: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let open = Open::new(WEB);
    loop {
        let (io, from) = listener.accept().await;
        let Some(place) = open.place(from.ip(), || many(from.ip().to_canonical())) else {
            continue;
        };
        let who = ConnectInfo(visitor(&io, from));
        let pages = pages.clone();
        let service = tower::service_fn(move |mut r: Request<Incoming>| {
            r.extensions_mut().insert(who);
            pages.clone().oneshot(r.map(Body::new))
        });
        tokio::spawn(async move {
            let _place = place;
            // An error is the visitor going away, or not asking in time.
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(ASKS_WITHIN)
                .serve_connection(TokioIo::new(io), TowerToHyperService::new(service))
                .with_upgrades()
                .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_has_only_so_many_places() {
        let open = Open::new(Most { each: 2, all: 4 });
        let [a, b, c]: [IpAddr; 3] =
            ["10.0.0.1", "10.0.0.2", "10.0.0.3"].map(|a| a.parse().unwrap());
        let first = open.place(a, || false).unwrap();
        let _second = open.place(a, || false).unwrap();
        assert!(open.place(a, || false).is_none());
        // A proxy stands for many, and has no bound of its own.
        let third = open.place(a, || true).unwrap();
        let _other = open.place(b, || false).unwrap();
        // All together have one.
        assert!(open.place(c, || true).is_none());
        drop((first, third));
        assert!(open.place(c, || false).is_some());
        assert!(open.place(a, || false).is_some());
    }

    #[test]
    fn one_home_shares_its_places() {
        let open = Open::new(Most { each: 1, all: 9 });
        let of = |a: &str| open.place(a.parse().unwrap(), || false);
        let _one = of("2001:db8:1:2::5").unwrap();
        assert!(of("2001:db8:1:2:aaaa::1").is_none());
        assert!(of("2001:db8:1:3::5").is_some());
    }
}
