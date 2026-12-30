//! Puts a text record at a DNS provider, which proves to Let's Encrypt that the name is the user's,
//! and takes it away again. Only that record is touched.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};

pub type Credentials = BTreeMap<String, String>;

pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    /// Where and how the user gets the credentials.
    pub help: &'static str,
    pub link: &'static str,
    /// Key, label, and whether it is a secret.
    pub fields: &'static [(&'static str, &'static str, bool)],
    /// How long its servers take to answer with a new record.
    pub wait: Duration,
    base: &'static str,
}

const TOKEN: &[(&str, &str, bool)] = &[("token", "API token", true)];

pub const PROVIDERS: &[Provider] = &[
    Provider {
        id: "cloudflare",
        name: "Cloudflare",
        help: "Create an API token with the template \"Edit zone DNS\", for the domain you use here.",
        link: "https://dash.cloudflare.com/profile/api-tokens",
        fields: TOKEN,
        wait: Duration::from_secs(20),
        base: "https://api.cloudflare.com/client/v4",
    },
    Provider {
        id: "porkbun",
        name: "Porkbun",
        help: "Create an API key, then turn on \"API Access\" in the settings of your domain.",
        link: "https://porkbun.com/account/api",
        fields: &[("key", "API key", true), ("secret", "Secret API key", true)],
        wait: Duration::from_secs(60),
        base: "https://api.porkbun.com/api/json/v3",
    },
    Provider {
        id: "namecheap",
        name: "Namecheap",
        help: "Turn on API access under Profile, Tools, and allow your network's public address there. Namecheap offers it only to accounts with enough domains, balance or purchases.",
        link: "https://ap.www.namecheap.com/settings/tools/apiaccess/",
        fields: &[("user", "User name", false), ("key", "API key", true)],
        wait: Duration::from_secs(120),
        base: "https://api.namecheap.com/xml.response",
    },
    Provider {
        id: "hetzner",
        name: "Hetzner",
        help: "Create an API token with read and write access in the Cloud Console project that has your DNS zone.",
        link: "https://console.hetzner.com/projects",
        fields: TOKEN,
        wait: Duration::from_secs(30),
        base: "https://api.hetzner.cloud/v1",
    },
    Provider {
        id: "digitalocean",
        name: "DigitalOcean",
        help: "Create a personal access token that can read, create and delete domain records.",
        link: "https://cloud.digitalocean.com/account/api/tokens",
        fields: TOKEN,
        wait: Duration::from_secs(30),
        base: "https://api.digitalocean.com/v2",
    },
    Provider {
        id: "desec",
        name: "deSEC",
        help: "Create a token under Token Management.",
        link: "https://desec.io/tokens",
        fields: TOKEN,
        wait: Duration::from_secs(80),
        base: "https://desec.io/api/v1",
    },
    Provider {
        id: "duckdns",
        name: "DuckDNS",
        help: "Free names that end in duckdns.org. Your token is at the top of the page once you sign in.",
        link: "https://www.duckdns.org",
        fields: &[("token", "Token", true)],
        wait: Duration::from_secs(60),
        base: "https://www.duckdns.org/update",
    },
];

pub fn find(id: &str) -> Result<&'static Provider> {
    PROVIDERS
        .iter()
        .find(|p| p.id == id)
        .context("halOS doesn't know that DNS provider")
}

/// A record that was made, with what it takes to remove it.
pub struct Record {
    zone: String,
    id: String,
}

pub struct Api<'a> {
    p: &'static Provider,
    c: &'a Credentials,
    base: String,
    agent: ureq::Agent,
}

/// "a.b.example.org" gives itself, "b.example.org" and "example.org".
fn zones(name: &str) -> impl Iterator<Item = &str> {
    let dots = name.match_indices('.').map(|(i, _)| i + 1);
    std::iter::once(0)
        .chain(dots)
        .map(|i| &name[i..])
        .filter(|z| z.contains('.'))
}

/// The record's name inside the zone.
fn inside<'a>(name: &'a str, zone: &str) -> &'a str {
    name.strip_suffix(zone)
        .map_or(name, |n| n.trim_end_matches('.'))
}

/// What the provider says went wrong. They all put it somewhere else.
fn message(v: &Value) -> Option<String> {
    [
        &v["errors"][0]["message"],
        &v["error"]["message"],
        &v["message"],
        &v["detail"],
        &v["records"][0],
        &v["non_field_errors"][0],
    ]
    .into_iter()
    .find_map(|m| Some(m.as_str()?.chars().take(200).collect()))
}

fn id_of(v: &Value) -> Result<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        _ => bail!("the DNS provider's answer has no record number"),
    }
}

impl<'a> Api<'a> {
    pub fn new(p: &'static Provider, c: &'a Credentials) -> Api<'a> {
        // The tests put stand-ins of all providers at one address.
        let base = match std::env::var("HALOS_DNS_API") {
            Ok(b) if !b.is_empty() => format!("{b}/{}", p.id),
            _ => p.base.into(),
        };
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .user_agent("halos")
            .build()
            .into();
        Api { p, c, base, agent }
    }

    fn secret(&self, key: &str) -> &str {
        self.c.get(key).map_or("", String::as_str)
    }

    /// The status and the JSON of the answer. A refused key is an error at once.
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<(u16, Value)> {
        let auth = match self.p.id {
            "desec" => format!("Token {}", self.secret("token")),
            "porkbun" => String::new(),
            _ => format!("Bearer {}", self.secret("token")),
        };
        let mut req = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base))
            .header("Accept", "application/json")
            .header("Content-Type", "application/json");
        if !auth.is_empty() {
            req = req.header("Authorization", auth);
        }
        let text = body.map_or(String::new(), |b| b.to_string());
        let mut r = self
            .agent
            .run(req.body(text)?)
            .with_context(|| format!("{} can't be reached", self.p.name))?;
        let status = r.status().as_u16();
        let text = r.body_mut().read_to_string().unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or_default();
        if matches!(status, 401 | 403) {
            let why = message(&v).map_or(String::new(), |m| format!(" It says: {m}"));
            bail!(
                "{} refused the key. Check it, and what it may change.{why}",
                self.p.name
            );
        }
        Ok((status, v))
    }

    fn must(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let (status, v) = self.call(method, path, body)?;
        ensure!(
            status / 100 == 2,
            "{} answered {status}{}",
            self.p.name,
            message(&v).map_or(String::new(), |m| format!(": {m}"))
        );
        Ok(v)
    }

    fn porkbun(&self, path: &str, mut body: Value) -> Result<Value> {
        body["apikey"] = json!(self.secret("key"));
        body["secretapikey"] = json!(self.secret("secret"));
        let v = self.must("POST", path, Some(body))?;
        ensure!(
            v["status"] == "SUCCESS",
            "Porkbun says: {}",
            message(&v).unwrap_or_else(|| "no".into())
        );
        Ok(v)
    }

    /// The first of the possible zones that the provider has.
    fn zone<T>(&self, name: &str, ask: impl Fn(&str) -> Result<Option<T>>) -> Result<(String, T)> {
        for z in zones(name) {
            if let Some(t) = ask(z)? {
                return Ok((z.to_owned(), t));
            }
        }
        bail!(
            "{} doesn't have this domain, or the key isn't for it",
            self.p.name
        )
    }

    /// Makes a text record. `name` is the whole name, such as _acme-challenge.halos.example.org.
    pub fn add(&self, name: &str, value: &str) -> Result<Record> {
        let quoted = format!("\"{value}\"");
        let there = |path: String| -> Result<Option<()>> {
            let (status, v) = self.call("GET", &path, None)?;
            match status {
                200 => Ok(Some(())),
                404 => Ok(None),
                _ => bail!(
                    "{} answered {status}{}",
                    self.p.name,
                    message(&v).map_or(String::new(), |m| format!(": {m}"))
                ),
            }
        };
        match self.p.id {
            "cloudflare" => {
                let (_, zone) = self.zone(name, |z| {
                    let v = self.must("GET", &format!("/zones?name={z}"), None)?;
                    Ok(v["result"][0]["id"].as_str().map(str::to_owned))
                })?;
                let body = json!({ "type": "TXT", "name": name, "content": quoted, "ttl": 120 });
                let v = self.must("POST", &format!("/zones/{zone}/dns_records"), Some(body))?;
                let id = id_of(&v["result"]["id"])?;
                Ok(Record { zone, id })
            }
            "porkbun" => {
                // It answers the same to a wrong key and to a domain it doesn't have.
                self.porkbun("/ping", json!({}))?;
                let (zone, _) = self.zone(name, |z| {
                    Ok(self
                        .porkbun(&format!("/dns/retrieve/{z}"), json!({}))
                        .ok()
                        .map(|_| ()))
                })?;
                let body = json!({ "type": "TXT", "name": inside(name, &zone), "content": value, "ttl": "300" });
                let v = self.porkbun(&format!("/dns/create/{zone}"), body)?;
                let id = id_of(&v["id"])?;
                Ok(Record { zone, id })
            }
            "digitalocean" => {
                let (zone, _) = self.zone(name, |z| there(format!("/domains/{z}")))?;
                let body =
                    json!({ "type": "TXT", "name": inside(name, &zone), "data": value, "ttl": 30 });
                let v = self.must("POST", &format!("/domains/{zone}/records"), Some(body))?;
                let id = id_of(&v["domain_record"]["id"])?;
                Ok(Record { zone, id })
            }
            "hetzner" => {
                let (zone, _) = self.zone(name, |z| there(format!("/zones/{z}")))?;
                let path = format!(
                    "/zones/{zone}/rrsets/{}/TXT/actions/add_records",
                    inside(name, &zone)
                );
                let body = json!({ "ttl": 60, "records": [{ "value": quoted }] });
                self.must("POST", &path, Some(body))?;
                Ok(Record { zone, id: quoted })
            }
            "desec" => {
                let v = self.must("GET", &format!("/domains/?owns_qname={name}"), None)?;
                let zone = v[0]["name"]
                    .as_str()
                    .context("deSEC doesn't have this domain, or the token isn't for it")?
                    .to_owned();
                self.desec(name, &zone, |all| all.push(quoted.clone()))?;
                Ok(Record { zone, id: quoted })
            }
            "duckdns" => {
                let labels: Vec<_> = name.split('.').collect();
                ensure!(
                    labels.len() >= 4 && name.ends_with(".duckdns.org"),
                    "DuckDNS only has names that end in duckdns.org"
                );
                let zone = labels[labels.len() - 3].to_owned();
                self.duckdns(&zone, value)?;
                Ok(Record {
                    zone,
                    id: String::new(),
                })
            }
            "namecheap" => {
                let mut why = None;
                for zone in zones(name).filter(|z| *z != name) {
                    match self.namecheap_hosts(zone) {
                        Ok(mut hosts) => {
                            hosts.records.push(Host {
                                name: inside(name, zone).into(),
                                kind: "TXT".into(),
                                address: value.into(),
                                mx: "10".into(),
                                ttl: "60".into(),
                            });
                            self.namecheap_save(zone, &hosts)?;
                            return Ok(Record {
                                zone: zone.into(),
                                id: value.into(),
                            });
                        }
                        // The last one tried is the shortest, so the likeliest to be the domain.
                        Err(e) => why = Some(e),
                    }
                }
                Err(why.context("this name has no domain")?)
            }
            _ => bail!("halOS doesn't know that DNS provider"),
        }
    }

    pub fn remove(&self, name: &str, r: &Record) -> Result<()> {
        let (zone, id) = (&r.zone, &r.id);
        match self.p.id {
            "cloudflare" => {
                self.must("DELETE", &format!("/zones/{zone}/dns_records/{id}"), None)?;
            }
            "porkbun" => {
                self.porkbun(&format!("/dns/delete/{zone}/{id}"), json!({}))?;
            }
            "digitalocean" => {
                self.must("DELETE", &format!("/domains/{zone}/records/{id}"), None)?;
            }
            "hetzner" => {
                let path = format!(
                    "/zones/{zone}/rrsets/{}/TXT/actions/remove_records",
                    inside(name, zone)
                );
                self.must("POST", &path, Some(json!({ "records": [{ "value": id }] })))?;
            }
            "desec" => self.desec(name, zone, |all| all.retain(|x| x != id))?,
            "duckdns" => self.duckdns(zone, "")?,
            "namecheap" => {
                let mut hosts = self.namecheap_hosts(zone)?;
                hosts
                    .records
                    .retain(|h| !(h.kind == "TXT" && h.address == *id));
                self.namecheap_save(zone, &hosts)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// deSEC keeps all text records of a name together. None left removes them.
    fn desec(&self, name: &str, zone: &str, change: impl Fn(&mut Vec<String>)) -> Result<()> {
        let sub = inside(name, zone);
        let path = format!("/domains/{zone}/rrsets/{sub}/TXT/");
        let (status, v) = self.call("GET", &path, None)?;
        let mut all: Vec<String> = serde_json::from_value(v["records"].clone()).unwrap_or_default();
        change(&mut all);
        if status == 404 {
            if !all.is_empty() {
                let body = json!({ "subname": sub, "type": "TXT", "ttl": 3600, "records": all });
                self.must("POST", &format!("/domains/{zone}/rrsets/"), Some(body))?;
            }
            return Ok(());
        }
        ensure!(status == 200, "deSEC answered {status}");
        self.must("PATCH", &path, Some(json!({ "records": all })))?;
        Ok(())
    }

    fn duckdns(&self, domain: &str, value: &str) -> Result<()> {
        let clear = if value.is_empty() { "true" } else { "false" };
        let text = self
            .agent
            .get(&self.base)
            .query("domains", domain)
            .query("token", self.secret("token"))
            .query("txt", value)
            .query("clear", clear)
            .call()
            // The address has the token in it, so the error isn't shown as it is.
            .ok()
            .and_then(|mut r| r.body_mut().read_to_string().ok())
            .context("DuckDNS can't be reached")?;
        ensure!(
            text.trim() == "OK",
            "DuckDNS refused it. Check the token and the name"
        );
        Ok(())
    }

    // Namecheap can only replace all records of a domain at once, so everything it has is read
    // first and sent back with one more or one less.

    fn namecheap(&self, command: &str, zone: &str, more: Vec<(String, String)>) -> Result<String> {
        let ip_from = if self.base.starts_with("http://") {
            format!("{}/getip", self.base)
        } else {
            "https://dynamicdns.park-your-domain.com/getip".into()
        };
        let ip = self
            .agent
            .get(ip_from)
            .call()
            .ok()
            .and_then(|mut r| r.body_mut().read_to_string().ok())
            .context("Namecheap can't be reached")?;
        let (sld, tld) = zone.split_once('.').context("this name has no domain")?;
        let user = self.secret("user");
        let mut form: Vec<(String, String)> = [
            ("ApiUser", user),
            ("UserName", user),
            ("ApiKey", self.secret("key")),
            ("ClientIp", ip.trim()),
            ("Command", command),
            ("SLD", sld),
            ("TLD", tld),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        form.extend(more);
        let text = self
            .agent
            .post(&self.base)
            .send_form(form.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .ok()
            .and_then(|mut r| r.body_mut().read_to_string().ok())
            .context("Namecheap can't be reached")?;
        if !text.contains("Status=\"OK\"") {
            let why = tags(&text, "Error")
                .next()
                .and_then(|(_, rest)| rest.split('<').next().map(plain))
                .unwrap_or_else(|| "it gave no reason".into());
            bail!(
                "Namecheap says: {why} (this network's address is {})",
                ip.trim()
            );
        }
        Ok(text)
    }

    fn namecheap_hosts(&self, zone: &str) -> Result<Hosts> {
        let text = self.namecheap("namecheap.domains.dns.getHosts", zone, vec![])?;
        let (result, _) = tags(&text, "DomainDNSGetHostsResult")
            .next()
            .context("Namecheap's answer can't be read")?;
        ensure!(
            attribute(result, "IsUsingOurDNS").as_deref() != Some("false"),
            "this domain uses the DNS of another provider. Choose that one instead"
        );
        let records = tags(&text, "host")
            .map(|(t, _)| {
                let get = |k| attribute(t, k).with_context(|| format!("a record has no {k}"));
                Ok(Host {
                    name: get("Name")?,
                    kind: get("Type")?,
                    address: get("Address")?,
                    mx: attribute(t, "MXPref").unwrap_or_else(|| "10".into()),
                    ttl: attribute(t, "TTL").unwrap_or_else(|| "1800".into()),
                })
            })
            .collect::<Result<Vec<_>>>()
            .context("Namecheap's list of records can't be read, so nothing was changed")?;
        Ok(Hosts {
            records,
            email: attribute(result, "EmailType"),
        })
    }

    fn namecheap_save(&self, zone: &str, hosts: &Hosts) -> Result<()> {
        let mut form = Vec::new();
        if let Some(e) = hosts.email.as_ref().filter(|e| !e.is_empty()) {
            form.push(("EmailType".to_owned(), e.clone()));
        }
        for (i, h) in hosts.records.iter().enumerate() {
            let n = i + 1;
            form.push((format!("HostName{n}"), h.name.clone()));
            form.push((format!("RecordType{n}"), h.kind.clone()));
            form.push((format!("Address{n}"), h.address.clone()));
            form.push((format!("MXPref{n}"), h.mx.clone()));
            form.push((format!("TTL{n}"), h.ttl.clone()));
        }
        let text = self.namecheap("namecheap.domains.dns.setHosts", zone, form)?;
        ensure!(
            text.contains("IsSuccess=\"true\""),
            "Namecheap didn't save the record"
        );
        Ok(())
    }
}

struct Hosts {
    records: Vec<Host>,
    /// How the domain gets its mail. Left out, Namecheap would reset it.
    email: Option<String>,
}

struct Host {
    name: String,
    kind: String,
    address: String,
    mx: String,
    ttl: String,
}

/// Every tag of this name: what is inside its angle brackets, and the text after it.
fn tags<'a>(xml: &'a str, name: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> {
    xml.split('<').skip(1).filter_map(move |part| {
        let rest = part.strip_prefix(name)?;
        if !rest.starts_with([' ', '/', '>', '\n', '\r', '\t']) {
            return None;
        }
        rest.split_once('>')
    })
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let at = tag.match_indices(name).find(|(i, _)| {
        tag[..*i].ends_with(char::is_whitespace) && tag[i + name.len()..].starts_with("=\"")
    })?;
    let value = &tag[at.0 + name.len() + 2..];
    Some(plain(&value[..value.find('"')?]))
}

fn plain(xml: &str) -> String {
    xml.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_looked_for_from_the_longest_zone_to_the_shortest() {
        let all: Vec<_> = zones("_acme-challenge.halos.example.org").collect();
        assert_eq!(all[1..], ["halos.example.org", "example.org"]);
        assert_eq!(inside("_a.halos.example.org", "example.org"), "_a.halos");
        assert_eq!(inside("example.org", "example.org"), "");
    }

    #[test]
    fn namecheap_records_are_read_whole() {
        let xml = r#"<ApiResponse Status="OK"><DomainDNSGetHostsResult Domain="e.org" EmailType="FWD" IsUsingOurDNS="true">
            <host HostId="1" Name="@" Type="TXT" Address="v=spf1 a:&quot;x&quot; &amp;lt; ~all" MXPref="10" TTL="1800" />
            <hostile Name="no" /></DomainDNSGetHostsResult></ApiResponse>"#;
        let hosts: Vec<_> = tags(xml, "host").collect();
        assert_eq!(hosts.len(), 1);
        assert_eq!(attribute(hosts[0].0, "Name").unwrap(), "@");
        assert_eq!(attribute(hosts[0].0, "Id"), None);
        assert_eq!(
            attribute(hosts[0].0, "Address").unwrap(),
            "v=spf1 a:\"x\" &lt; ~all"
        );
        let (result, _) = tags(xml, "DomainDNSGetHostsResult").next().unwrap();
        assert_eq!(attribute(result, "EmailType").unwrap(), "FWD");
    }
}
