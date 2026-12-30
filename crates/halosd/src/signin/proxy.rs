//! Reverse proxies in front of halOS.
//!
//! A proxy says in request headers who its visitor is, and whether that one used https. Anybody can
//! write those headers, so they count only when the request comes from an address an admin listed.
//! Everything else reads who is asking from `Visitor`, which this puts right before it gets there.

use std::net::IpAddr;

use axum::Extension;
use axum::Json;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use halos::system::ADMIN;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use webauthn_rs::prelude::Url;

use crate::app::{Answer, App, bad, blocking, refuse};
use crate::auth::{Admin, Someone, local_name};
use crate::visitor::Visitor;
use crate::{Body, Shared, https};

const MOST: usize = 20;
const XFF: &str = "x-forwarded-for";
const XFH: &str = "x-forwarded-host";
const XFP: &str = "x-forwarded-proto";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The proxies that are believed, each an address or a range such as 10.0.0.0/24.
    addresses: Vec<String>,
    /// They write the Forwarded header (RFC 7239) and not the X-Forwarded ones. Only one kind is
    /// read: a proxy that writes one passes the other on as its visitor sent it.
    standard: bool,
    /// The https address people open at the proxy, for passkeys. Empty: none.
    address: String,
}

impl Settings {
    pub fn lists(&self, a: IpAddr) -> bool {
        self.addresses
            .iter()
            .filter_map(|r| range(r).ok())
            .any(|r| r.holds(a))
    }
}

/// What this request looked like before the proxy's headers were read. For the settings page.
#[derive(Debug, Clone, Copy)]
pub struct Seen {
    peer: IpAddr,
    headers: bool,
    listed: bool,
}

impl Seen {
    /// Passed on by a proxy that isn't listed, so that its address stands for all behind it.
    pub fn behind_another(&self) -> bool {
        self.headers && !self.listed
    }
}

struct Range {
    start: IpAddr,
    length: u32,
}

impl Range {
    fn holds(&self, a: IpAddr) -> bool {
        let (a, bits) = number(a.to_canonical());
        let (start, of) = number(self.start);
        bits == of && (a ^ start).checked_shr(bits - self.length).unwrap_or(0) == 0
    }
}

fn number(a: IpAddr) -> (u128, u32) {
    match a {
        IpAddr::V4(a) => (u32::from(a).into(), 32),
        IpAddr::V6(a) => (a.into(), 128),
    }
}

/// A range so wide that anybody is in it would let anybody say who they are.
fn range(text: &str) -> anyhow::Result<Range> {
    let text = text.trim();
    let (address, length) = text
        .split_once('/')
        .map_or((text, None), |(a, l)| (a, Some(l)));
    let start: IpAddr = address
        .parse::<IpAddr>()
        .map_err(|_| anyhow::anyhow!("{text} isn't an IP address, such as 192.168.1.5"))?
        .to_canonical();
    let (_, bits) = number(start);
    let length = match length {
        None => bits,
        Some(l) => l
            .parse()
            .ok()
            .filter(|l| *l <= bits)
            .ok_or_else(|| anyhow::anyhow!("{text} has no valid number after the /"))?,
    };
    let least = if bits == 32 { 8 } else { 16 };
    anyhow::ensure!(
        length >= least && !start.is_unspecified(),
        "{text} is too wide. List only the addresses of your proxy"
    );
    Ok(Range { start, length })
}

/// The address in one entry of a chain: it can have a port, and IPv6 can be in brackets.
fn address(entry: &str) -> Option<IpAddr> {
    let entry = entry.trim();
    if let Ok(a) = entry.parse::<IpAddr>() {
        return Some(a);
    }
    if let Ok(a) = entry.parse::<std::net::SocketAddr>() {
        return Some(a.ip());
    }
    entry.strip_prefix('[')?.strip_suffix(']')?.parse().ok()
}

/// All the headers of one name, as the one list they are. None: one of them isn't text.
fn joined(headers: &HeaderMap, name: &str) -> Option<String> {
    let all: Option<Vec<_>> = headers
        .get_all(name)
        .iter()
        .map(|v| v.to_str().ok())
        .collect();
    Some(all?.join(","))
}

/// Splits where the mark isn't between quotes.
fn split(text: &str, mark: char) -> Vec<&str> {
    let (mut parts, mut start, mut quoted, mut escaped) = (Vec::new(), 0, false, false);
    for (at, c) in text.char_indices() {
        if escaped {
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        } else if c == mark && !quoted {
            parts.push(&text[start..at]);
            start = at + 1;
        }
    }
    parts.push(&text[start..]);
    parts
}

/// Ends between quotes, so it can't be read.
fn open_quote(text: &str) -> bool {
    let (mut quoted, mut escaped) = (false, false);
    for c in text.chars() {
        if escaped {
            escaped = false;
        } else if quoted && c == '\\' {
            escaped = true;
        } else if c == '"' {
            quoted = !quoted;
        }
    }
    quoted
}

/// What one proxy said about the request it got.
#[derive(Default)]
struct Hop<'a> {
    from: &'a str,
    proto: &'a str,
    host: &'a str,
}

fn hop(element: &str) -> Hop<'_> {
    let mut h = Hop::default();
    for pair in split(element, ';') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        match key.trim().to_ascii_lowercase().as_str() {
            "for" => h.from = value,
            "proto" => h.proto = value,
            "host" => h.host = value,
            _ => {}
        }
    }
    h
}

/// Who the visitor is, and how they reached the first proxy.
#[derive(Debug, Default, PartialEq)]
struct Told {
    /// None: the headers don't say.
    client: Option<IpAddr>,
    https: bool,
    host: Option<String>,
}

/// Each proxy adds the address it got the request from to the end of the list. So the list is read
/// from the end, past the proxies that are listed. The first other address is the visitor: what
/// stands before it is only what that visitor claimed.
fn visitor_of<'a>(
    s: &Settings,
    chain: impl DoubleEndedIterator<Item = &'a str>,
) -> Option<(IpAddr, usize)> {
    let mut found = None;
    for (back, entry) in chain.rev().enumerate() {
        let a = address(entry)?.to_canonical();
        found = Some((a, back));
        if !s.lists(a) {
            break;
        }
    }
    found
}

fn told(s: &Settings, headers: &HeaderMap) -> Told {
    let https = |proto: &str| proto.trim().eq_ignore_ascii_case("https");
    let host = |h: &str| {
        let h = h.trim().to_ascii_lowercase();
        let fine = |c: char| c.is_ascii_alphanumeric() || ".-_:[]".contains(c);
        (!h.is_empty() && h.len() <= 255 && h.chars().all(fine)).then_some(h)
    };
    if s.standard {
        let Some(all) = joined(headers, header::FORWARDED.as_str()) else {
            return Told::default();
        };
        // A quote that isn't closed would hide what a proxy added behind it.
        let lines = headers.get_all(header::FORWARDED).iter();
        if lines.filter_map(|v| v.to_str().ok()).any(open_quote) {
            return Told::default();
        }
        let hops: Vec<_> = split(&all, ',').into_iter().map(hop).collect();
        let Some((client, back)) = visitor_of(s, hops.iter().map(|h| h.from)) else {
            return Told::default();
        };
        // The proxy that the visitor reached wrote this one.
        let first = &hops[hops.len() - 1 - back];
        return Told {
            client: Some(client),
            https: https(first.proto),
            host: host(first.host),
        };
    }
    let first = |name| {
        let all = joined(headers, name)?;
        Some(all.split(',').next()?.to_owned())
    };
    let chain = joined(headers, XFF).unwrap_or_default();
    Told {
        client: visitor_of(s, chain.split(',')).map(|c| c.0),
        https: first(XFP).is_some_and(|p| https(&p)),
        host: first(XFH).and_then(|h| host(&h)),
    }
}

fn forwards(headers: &HeaderMap) -> bool {
    [XFF, XFH, XFP, "x-real-ip", "forwarded"]
        .iter()
        .any(|h| headers.contains_key(HeaderName::from_static(h)))
}

/// Puts the visitor, the name and the sign-in cookie right for a request that came through a proxy.
pub async fn through(State(app): State<Shared>, mut req: Request, next: Next) -> Response {
    let secure = read_request(&app, &mut req);
    let mut r = next.run(req).await;
    if secure {
        https::secure_cookie_of(&mut r);
    }
    r
}

/// True: the visitor used https at the proxy.
fn read_request(app: &App, req: &mut Request) -> bool {
    let Some(ConnectInfo(mut visitor)) = req.extensions().get::<ConnectInfo<Visitor>>().copied()
    else {
        return false;
    };
    let headers = forwards(req.headers());
    // While the settings are locked, no proxy is known.
    let settings = app.web(|w| w.proxy.clone()).unwrap_or_default();
    let listed = settings.lists(visitor.address);
    req.extensions_mut().insert(Seen {
        peer: visitor.address,
        headers,
        listed,
    });
    if !listed {
        // Somebody passes requests on, and may well pass on the whole internet from an address in
        // the local network.
        if headers {
            visitor.near = false;
            req.extensions_mut().insert(ConnectInfo(visitor));
        }
        return false;
    }
    let told = told(&settings, req.headers());
    let visitor = match told.client {
        Some(client) => Visitor::of(client, visitor.at),
        // A listed proxy that doesn't say who asks: nobody is taken for a neighbour.
        None => Visitor {
            near: false,
            ..visitor
        },
    };
    req.extensions_mut().insert(ConnectInfo(visitor));
    if let Some(host) = told.host
        && let Ok(host) = HeaderValue::from_str(&host)
    {
        let mut as_told = HeaderMap::new();
        as_told.insert(header::HOST, host.clone());
        // Never from a name on the internet to a local one: see local_name.
        if local_name(req.headers()) || !local_name(&as_told) {
            req.headers_mut().insert(header::HOST, host);
        }
    }
    told.https
}

/// The name and address for passkeys at the proxy.
pub fn site(app: &App) -> Option<(String, String)> {
    let address = app.web(|w| w.proxy.address.clone()).ok()?;
    let url = Url::parse(&address).ok()?;
    Some((url.host_str()?.to_owned(), address))
}

/// `https://name` or `https://name:port`, and nothing after it.
fn public_address(text: &str) -> anyhow::Result<String> {
    let text = text.trim().trim_end_matches('/');
    if text.is_empty() {
        return Ok(String::new());
    }
    let wrong =
        || anyhow::anyhow!("write the address as people open it, such as https://ai.example.org");
    let url = Url::parse(text).map_err(|_| wrong())?;
    let plain = url.scheme() == "https"
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    // Passkeys belong to names, not to addresses in numbers.
    let name = url.domain().filter(|d| d.contains('.')).ok_or_else(wrong)?;
    anyhow::ensure!(plain, wrong());
    Ok(match url.port() {
        Some(port) => format!("https://{name}:{port}"),
        None => format!("https://{name}"),
    })
}

fn show(app: &App, seen: Option<Seen>, visitor: Visitor) -> Answer<Value> {
    let s = app.web(|w| w.proxy.clone())?;
    Ok(json!({
        "addresses": s.addresses,
        "standard": s.standard,
        "address": s.address,
        // Of the request that asks, so that an admin sees what to list.
        "seen": seen.map(|seen| json!({
            "peer": seen.peer,
            "headers": seen.headers,
            "listed": seen.listed,
            "visitor": visitor.address,
        })),
    }))
}

pub async fn get(
    State(app): State<Shared>,
    _: Admin,
    ConnectInfo(visitor): ConnectInfo<Visitor>,
    seen: Option<Extension<Seen>>,
) -> Answer<Json<Value>> {
    blocking(move || Ok(Json(show(&app, seen.map(|s| s.0), visitor)?))).await
}

pub async fn set(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(mut w): Body<Settings>,
) -> Answer<Json<Value>> {
    // Whoever is listed here says who is asking, also for sign-ins as halos_admin.
    if me.name != ADMIN {
        return refuse(
            StatusCode::FORBIDDEN,
            "Only halos_admin can change the reverse proxy.",
        );
    }
    blocking(move || {
        w.addresses = w
            .addresses
            .iter()
            .map(|a| a.trim().to_owned())
            .filter(|a| !a.is_empty())
            .collect();
        if w.addresses.len() > MOST {
            return Err(bad(anyhow::anyhow!("that is more than {MOST} addresses")));
        }
        for a in &w.addresses {
            range(a).map_err(bad)?;
        }
        w.address = public_address(&w.address).map_err(bad)?;
        app.change_web(|web| {
            web.proxy = w;
            Ok(Json(json!({})))
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(addresses: &[&str]) -> Settings {
        Settings {
            addresses: addresses.iter().map(|a| a.to_string()).collect(),
            ..Default::default()
        }
    }

    fn headers(all: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (name, value) in all {
            h.append(*name, value.parse().unwrap());
        }
        h
    }

    fn client(s: &Settings, all: &[(&'static str, &str)]) -> Option<String> {
        told(s, &headers(all)).client.map(|a| a.to_string())
    }

    #[test]
    fn only_the_listed_are_in_a_range() {
        let s = listed(&["192.168.1.5", "10.1.0.0/16", "fd00:1::/64"]);
        for a in [
            "192.168.1.5",
            "::ffff:192.168.1.5",
            "10.1.200.3",
            "fd00:1::9",
        ] {
            assert!(s.lists(a.parse().unwrap()), "{a}");
        }
        for a in ["192.168.1.6", "10.2.0.1", "fd00:2::9", "127.0.0.1"] {
            assert!(!s.lists(a.parse().unwrap()), "{a}");
        }
        for wide in [
            "0.0.0.0/0",
            "::/0",
            "1.0.0.0/4",
            "0.0.0.0",
            "10.0.0.0/33",
            "proxy",
        ] {
            assert!(range(wide).is_err(), "{wide}");
        }
    }

    #[test]
    fn the_chain_is_read_from_the_end() {
        let s = listed(&["192.168.1.5", "10.0.0.2"]);
        // What the visitor wrote themself stands first and counts for nothing.
        let chain = [(XFF, "127.0.0.1, 203.0.113.7"), (XFF, "10.0.0.2")];
        assert_eq!(client(&s, &chain).as_deref(), Some("203.0.113.7"));
        assert_eq!(
            client(&s, &[(XFF, "[2001:db8::1]:4711")]).as_deref(),
            Some("2001:db8::1")
        );
        assert_eq!(
            client(&s, &[(XFF, "203.0.113.7:4711")]).as_deref(),
            Some("203.0.113.7")
        );
        // All listed: the first of them.
        assert_eq!(
            client(&s, &[(XFF, "10.0.0.2, 192.168.1.5")]).as_deref(),
            Some("10.0.0.2")
        );
        for unclear in ["", "unknown", "203.0.113.7, unknown", "203.0.113.7,"] {
            assert_eq!(client(&s, &[(XFF, unclear)]), None, "{unclear}");
        }
        // The other kind of header is the visitor's own.
        assert_eq!(client(&s, &[("forwarded", "for=127.0.0.1")]), None);
    }

    #[test]
    fn the_standard_header() {
        let s = Settings {
            standard: true,
            ..listed(&["10.0.0.2"])
        };
        let t = told(
            &s,
            &headers(&[(
                "forwarded",
                r#"for=127.0.0.1;host=evil, For="[2001:db8::7]:99";proto=https;host="ai.example.org:8443", for=10.0.0.2;proto=http"#,
            )]),
        );
        assert_eq!(t.client, "2001:db8::7".parse().ok());
        assert!(t.https);
        assert_eq!(t.host.as_deref(), Some("ai.example.org:8443"));
        assert_eq!(client(&s, &[(XFF, "127.0.0.1")]), None);
        assert_eq!(client(&s, &[("forwarded", "for=_hidden")]), None);
    }

    #[test]
    fn an_address_for_passkeys() {
        let read = |a| public_address(a).ok();
        assert_eq!(
            read(" https://AI.example.org/ ").as_deref(),
            Some("https://ai.example.org")
        );
        assert_eq!(
            read("https://ai.example.org:8443").as_deref(),
            Some("https://ai.example.org:8443")
        );
        assert_eq!(read("").as_deref(), Some(""));
        for wrong in [
            "http://ai.example.org",
            "ai.example.org",
            "https://192.168.1.5",
            "https://halos",
            "https://ai.example.org/halos",
            "https://a:b@ai.example.org",
        ] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_quote_that_is_not_closed_hides_nothing() {
        let settings = Settings {
            addresses: vec!["127.0.0.1".into()],
            standard: true,
            address: String::new(),
        };
        let said = |values: &[&str]| {
            let mut h = HeaderMap::new();
            for v in values {
                h.append(header::FORWARDED, v.parse().unwrap());
            }
            told(&settings, &h).client
        };
        let one = "203.0.113.7".parse().ok();
        assert_eq!(said(&["for=203.0.113.7"]), one);
        for junk in [
            &["for=192.168.1.77;x=\"", "for=203.0.113.7"][..],
            &["for=192.168.1.77;x=\", for=203.0.113.7"][..],
        ] {
            assert_eq!(said(junk), None, "{junk:?}");
        }
    }
}
