//! What the machine's electricity cost, and what each model's tokens cost: for the numbers beside them,
//! limits in credits and whether the machine paid for itself. Prices are public ones, found by the model's name, or the admin's own.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, App, bad, blocking, lock, now, refuse};
use crate::auth::{Admin, Someone};
use crate::usage::{self, Named};
use crate::{Body, Shared};

/// A public list that needs no account. halOS sends nothing but the request for it.
pub const LIST: &str = "https://openrouter.ai/api/v1/models";
/// The European Central Bank's rates of each working day. No account either.
pub const RATES: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";
const DAY_S: u64 = 86400;

/// US dollars for a million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    /// For input that the service still knew. None: as much as other input.
    #[serde(default)]
    pub cached: Option<f64>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub currency: String,
    /// What a US dollar costs in that currency, if the admin wrote it. 1: halOS takes the rate it
    /// read.
    pub per_dollar: f64,
    /// In that currency.
    pub per_kwh: Option<f64>,
    /// What the rest of the machine uses all the time, beside the chip. 0: nobody measured it, and
    /// the page takes a usual number.
    pub extra_watts: f64,
    /// What the machine cost, in that currency. None: the page doesn't show whether it paid for
    /// itself.
    pub paid: Option<f64>,
    /// By the model's id, in US dollars.
    pub prices: BTreeMap<String, Price>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            currency: "USD".into(),
            per_dollar: 1.0,
            per_kwh: None,
            extra_watts: 0.0,
            paid: None,
            prices: BTreeMap::new(),
        }
    }
}

impl Settings {
    fn check(&self) -> Result<()> {
        let code = &self.currency;
        ensure!(
            code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()),
            "choose a currency"
        );
        let within = |v: f64, most: f64| (0.0..=most).contains(&v);
        ensure!(
            self.per_dollar > 0.0 && within(self.per_dollar, 1e7),
            "write what one US dollar costs in {code}"
        );
        ensure!(
            self.per_kwh.is_none_or(|p| within(p, 1e6)),
            "write the price of a kilowatt hour"
        );
        ensure!(
            within(self.extra_watts, 2000.0),
            "the rest of the machine can't use that much power"
        );
        ensure!(
            self.paid.is_none_or(|p| p > 0.0 && within(p, 1e9)),
            "write what the machine cost"
        );
        for p in self.prices.values() {
            ensure!(
                within(p.input, 1e5)
                    && within(p.output, 1e5)
                    && p.cached.is_none_or(|c| within(c, 1e5)),
                "write the price of a million tokens"
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Listed {
    id: String,
    /// The model on Hugging Face, if it says so.
    #[serde(default)]
    repo: String,
    price: Price,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct List {
    at: u64,
    models: Vec<Listed>,
    /// What a repository was made from, as Hugging Face says. Empty: it doesn't say.
    bases: BTreeMap<String, String>,
    /// What a US dollar costs, by currency.
    rates: BTreeMap<String, f64>,
}

#[derive(Default)]
pub struct Costs {
    list: Mutex<Option<List>>,
    error: Mutex<String>,
}

// ---- Finding a price -------------------------------------------------------------------------------

/// The parts of a model's name: "peonist-ai/halogen-qwen4-35b-a3b-ht5" is qwen4, 35b, a3b.
pub fn parts(name: &str) -> Vec<String> {
    let name = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let format = |p: &str| {
        let number = |s: Option<&str>| {
            s.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        };
        ["halogen", "hgn", "loom", "gguf"].contains(&p) || number(p.strip_prefix("ht"))
    };
    name.split(|c: char| !c.is_alphanumeric() && c != '.')
        .filter(|p| !p.is_empty() && !format(p))
        .map(str::to_owned)
        .collect()
}

/// Billions of weights: all of them, and those in use at a time if that is another number.
pub fn size(parts: &[String]) -> (Option<f64>, Option<f64>) {
    let read = |p: &str| {
        let (n, by) = match p.strip_suffix('t') {
            Some(n) => (n, 1000.0),
            None => (p.strip_suffix('b')?, 1.0),
        };
        let digits = n.starts_with(|c: char| c.is_ascii_digit());
        n.parse::<f64>().ok().filter(|_| digits).map(|n| n * by)
    };
    let all = parts.iter().find_map(|p| read(p));
    let active = parts.iter().find_map(|p| read(p.strip_prefix('a')?));
    (all, active)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum How {
    /// The admin wrote it.
    Yours,
    /// The same model.
    Same,
    /// One whose name is a part of this one's.
    Name,
    /// What this one was made from, or one whose name is a part of that one's.
    Base,
    /// One of about the same size.
    Size,
}

/// The longest known name inside this one. A name of one word says too little, and another size is
/// another model.
fn by_name<'a>(list: &'a [Listed], name: &str) -> Option<(&'a Listed, bool)> {
    let ours = parts(name);
    let (all, active) = size(&ours);
    let mut best: Option<(usize, bool, &Listed)> = None;
    for l in list {
        let theirs = parts(&l.id);
        if theirs == ours && !ours.is_empty() {
            return Some((l, true));
        }
        let sizes = size(&theirs);
        if theirs.len() < 2
            || (all.is_some() && sizes.0 != all)
            || (active.is_some() && sizes.1 != active)
        {
            continue;
        }
        let Some(at) = ours.windows(theirs.len()).position(|w| w == theirs) else {
            continue;
        };
        let found = (theirs.len(), at == 0, l);
        if best.is_none_or(|b| (found.0, found.1) > (b.0, b.1)) {
            best = Some(found);
        }
    }
    best.map(|b| (b.2, false))
}

fn by_size<'a>(list: &'a [Listed], name: &str) -> Option<&'a Listed> {
    let (all, active) = size(&parts(name));
    let all = all?;
    let far = |a: f64, b: f64| (a / b).ln().abs();
    list.iter()
        .filter_map(|l| {
            let (a, act) = size(&parts(&l.id));
            let a = a.filter(|a| far(all, *a) <= std::f64::consts::LN_2)?;
            // How many weights work at a time decides most of the price.
            let how_active = match (active, act) {
                (Some(x), Some(y)) => far(x, y),
                (None, None) => 0.0,
                _ => 1.0,
            };
            Some((far(all, a) + how_active, l))
        })
        .filter(|(d, _)| *d <= 1.2)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, l)| l)
}

fn find<'a>(list: &'a List, m: &Named) -> Option<(&'a Listed, How)> {
    let l = &list.models;
    let same_repo = |repo: &str| {
        let mut all = l.iter();
        all.find(|x| !repo.is_empty() && x.repo.eq_ignore_ascii_case(repo))
    };
    if let Some(x) = same_repo(&m.repo) {
        return Some((x, How::Same));
    }
    let mut close = None;
    for name in [&m.repo, &m.name] {
        match by_name(l, name) {
            Some((x, true)) => return Some((x, How::Same)),
            Some((x, false)) if close.is_none() => close = Some(x),
            _ => {}
        }
    }
    if let Some(x) = close {
        return Some((x, How::Name));
    }
    let base = list.bases.get(&m.repo).filter(|b| !b.is_empty());
    if let Some(b) = base
        && let Some(x) = same_repo(b).or_else(|| by_name(l, b).map(|x| x.0))
    {
        return Some((x, How::Base));
    }
    let names = [Some(&m.repo), Some(&m.name), base];
    let x = names.into_iter().flatten().find_map(|n| by_size(l, n))?;
    Some((x, How::Size))
}

/// For a model without a price, so that a limit in credits still ends somewhere. About what a model
/// for a machine like this costs.
const USUAL: Price = Price {
    input: 0.2,
    output: 0.8,
    cached: None,
};

/// The admin's price or the closest public one, as on the page. None: there is none.
pub fn known(app: &App, m: &Named) -> Option<Price> {
    if let Ok(Some(p)) = app.web(|w| w.costs.prices.get(&m.id).copied()) {
        return Some(p);
    }
    // No service sells the small models by this kind of token.
    if m.id == crate::gateway::HELPERS {
        return None;
    }
    find(&list(app), m).map(|(l, _)| l.price)
}

/// The same, or else the usual one, and then false.
pub fn price(app: &App, m: &Named) -> (Price, bool) {
    known(app, m).map_or((USUAL, false), |p| (p, true))
}

/// What reading and writing cost, in millionths of a dollar. A price for a million tokens is that
/// many of them for one.
pub fn split(p: Price, s: &usage::Sum) -> (u64, u64) {
    let cached = s.cached.min(s.input);
    let read = (s.input - cached) as f64 * p.input + cached as f64 * p.cached.unwrap_or(p.input);
    (
        read.round() as u64,
        (s.output as f64 * p.output).round() as u64,
    )
}

/// What a request counts against a limit in credits, in millionths of a dollar.
pub fn worth(app: &App, m: &Named, s: &usage::Sum) -> u64 {
    let (input, output) = split(price(app, m).0, s);
    input.saturating_add(output)
}

// ---- Prices beside the models ----------------------------------------------------------------------

fn quote(list: &List, own: &BTreeMap<String, Price>, m: &Named) -> Value {
    if let Some(p) = own.get(&m.id) {
        return json!({ "input": p.input, "output": p.output, "like": "", "how": How::Yours });
    }
    match find(list, m) {
        Some((l, how)) => {
            json!({ "input": l.price.input, "output": l.price.output, "like": l.id, "how": how })
        }
        None => Value::Null,
    }
}

/// Puts a "price" into each model of a list, by its "id", "name" and "repo".
pub fn tag<'a>(app: &App, models: impl IntoIterator<Item = &'a mut Value>) {
    let own = app.web(|w| w.costs.prices.clone()).unwrap_or_default();
    let list = list(app);
    for m in models {
        let text = |k: &str| m[k].as_str().unwrap_or_default().to_owned();
        let named = Named {
            id: text("id"),
            name: text("name"),
            repo: text("repo"),
        };
        // Sounds and the small models on the NPU aren't counted in tokens.
        let priced = m["makes"].is_null() && m["kind"] != "npu";
        m["price"] = if priced {
            quote(&list, &own, &named)
        } else {
            Value::Null
        };
    }
}

// ---- Currencies ------------------------------------------------------------------------------------

/// What a US dollar costs, by currency: the ECB says it in euros.
fn read_rates(xml: &str) -> BTreeMap<String, f64> {
    let after = |part: &str, name: &str| {
        let (_, rest) = part.split_once(name)?;
        let quote = rest.chars().next().filter(|c| ['\'', '"'].contains(c))?;
        rest[1..].split(quote).next().map(str::to_owned)
    };
    let mut per_euro: BTreeMap<String, f64> = xml
        .split("<Cube ")
        .filter_map(|c| {
            let code = after(c, "currency=")?;
            let rate: f64 = after(c, "rate=")?.parse().ok()?;
            (code.len() == 3 && rate.is_finite() && rate > 0.0).then_some((code, rate))
        })
        .collect();
    let Some(&dollar) = per_euro.get("USD") else {
        return BTreeMap::new();
    };
    per_euro.insert("EUR".into(), 1.0);
    let six = |n: f64| (n * 1e6).round() / 1e6;
    per_euro
        .into_iter()
        .map(|(c, r)| (c, six(r / dollar)))
        .collect()
}

/// The rates for everyone: those halOS read, and the admin's own for halOS's currency.
fn rates(list: &List, s: &Settings) -> BTreeMap<String, f64> {
    let mut all = list.rates.clone();
    if s.per_dollar != 1.0 {
        all.insert(s.currency.clone(), s.per_dollar);
    }
    all.insert("USD".into(), 1.0);
    all
}

/// Which currency this person sees, and what a dollar costs in it.
pub async fn money(State(app): State<Shared>, Someone(me): Someone) -> Answer<Json<Value>> {
    blocking(move || {
        let (s, own) = app.web(|w| (w.costs.clone(), w.currencies.get(&me.name).cloned()))?;
        let list = list(&app);
        let mut auto = list.rates.clone();
        auto.insert("USD".into(), 1.0);
        Ok(Json(
            json!({ "default": s.currency, "own": own, "rates": rates(&list, &s), "read": auto }),
        ))
    })
    .await
}

#[derive(Deserialize)]
pub struct Chosen {
    /// None: halOS's currency.
    currency: Option<String>,
}

pub async fn choose_money(
    State(app): State<Shared>,
    Someone(me): Someone,
    Body(c): Body<Chosen>,
) -> Answer<Json<Value>> {
    if let Some(code) = &c.currency
        && !(code.len() == 3 && code.bytes().all(|b| b.is_ascii_uppercase()))
    {
        return refuse(StatusCode::BAD_REQUEST, "Choose a currency.");
    }
    app.change_web(|w| {
        match c.currency {
            Some(code) => w.currencies.insert(me.name.clone(), code),
            None => w.currencies.remove(&me.name),
        };
        Ok(Json(json!({})))
    })
}

// ---- The list --------------------------------------------------------------------------------------

/// Models that write text, for money. Batches and other variants have a colon in their name.
fn read_list(v: &Value) -> Result<Vec<Listed>> {
    let all = v["data"].as_array().context("no list")?;
    let models: Vec<Listed> = all
        .iter()
        .filter_map(|m| {
            let id = m["id"].as_str()?;
            let million = |k: &str| {
                let p: f64 = m["pricing"][k].as_str()?.parse().ok()?;
                // Without the traces of binary fractions.
                (p.is_finite() && p >= 0.0).then_some((p * 1e12).round() / 1e6)
            };
            let price = Price {
                input: million("prompt")?,
                output: million("completion")?,
                cached: million("input_cache_read"),
            };
            let out = &m["architecture"]["output_modalities"];
            let text = out.as_array().is_none_or(|o| o.iter().any(|x| x == "text"));
            (text && !id.contains([':', '~']) && price.input + price.output > 0.0).then(|| Listed {
                id: id.to_owned(),
                repo: m["hugging_face_id"].as_str().unwrap_or_default().to_owned(),
                price,
            })
        })
        .collect();
    ensure!(!models.is_empty(), "the list of prices is empty");
    Ok(models)
}

fn file(app: &App) -> PathBuf {
    app.env.secure.with_file_name("prices.json")
}

/// The list as it was last read. Prices aren't secret.
fn list(app: &App) -> List {
    let mut kept = lock(&app.costs.list);
    kept.get_or_insert_with(|| {
        std::fs::read(file(app))
            .ok()
            .and_then(|t| serde_json::from_slice(&t).ok())
            .unwrap_or_default()
    })
    .clone()
}

fn text_of(url: &str) -> Result<String> {
    let mut r = halos::model::agent().get(url).call()?;
    let text = r.body_mut().with_config().limit(32 << 20);
    Ok(text.read_to_string()?)
}

fn look(app: &Shared) -> Result<()> {
    let text = text_of(&app.env.prices)?;
    let mut l = List {
        at: now(),
        models: read_list(&serde_json::from_str(&text)?)?,
        bases: list(app).bases,
        rates: list(app).rates,
    };
    // Without them the prices are still of use, and the last rates stay.
    match text_of(&app.env.rates) {
        Ok(xml) => {
            let read = read_rates(&xml);
            if !read.is_empty() {
                l.rates = read;
            }
        }
        Err(e) => eprintln!("halosd: the exchange rates couldn't be read: {e:#}"),
    }
    let hub = crate::models::hub(app);
    for (m, _) in usage::spent(app, None)?.models {
        let online = crate::hub::is_repo(&m.repo) && !m.repo.starts_with(crate::copies::FROM_SHARE);
        let known = find(&l, &m).is_some_and(|(_, how)| how != How::Size);
        if online
            && !known
            && !l.bases.contains_key(&m.repo)
            && let Ok(b) = hub.made_from(&m.repo)
        {
            l.bases.insert(m.repo, b);
        }
    }
    halos::system::write_file(&file(app), &serde_json::to_vec(&l)?, 0o644)?;
    *lock(&app.costs.list) = Some(l);
    Ok(())
}

/// Once a day, and once more if that failed when somebody looks at the page.
pub fn look_again(app: &Shared) {
    let result = look(app).context("the price list couldn't be read");
    *lock(&app.costs.error) = match result {
        Ok(()) => String::new(),
        Err(e) => {
            eprintln!("halosd: {e:#}");
            crate::app::sentence(&e)
        }
    };
}

// ---- Routes ----------------------------------------------------------------------------------------

pub async fn get(
    State(app): State<Shared>,
    _: Admin,
    Query(q): Query<usage::Ask>,
) -> Answer<Json<Value>> {
    blocking(move || {
        let s = app.web(|w| w.costs.clone())?;
        usage::price_old(&app);
        let spent = usage::spent(&app, usage::days(&q.range))?;
        let list = list(&app);
        let row = |m: &Named, u: usage::Sum, priced_as: &Named| {
            let price = match s.prices.get(&m.id) {
                Some(p) => json!({ "price": p, "like": "", "how": How::Yours }),
                None => match find(&list, priced_as) {
                    Some((l, how)) => json!({ "price": l.price, "like": l.id, "how": how }),
                    None => Value::Null,
                },
            };
            json!({ "id": m.id, "name": m.name, "repo": m.repo, "input": u.input, "cached": u.cached,
                    "output": u.output, "requests": u.requests, "input_cost": u.input_cost,
                    "output_cost": u.output_cost, "price": price })
        };
        let mut known = usage::Sum::default();
        let mut models = Vec::new();
        let mut most: Option<(u64, Named)> = None;
        let audio = halos::audio::engine();
        let images = halos::images::engine();
        for (m, u) in &spent.models {
            known.add(*u);
            // A sound or a picture is counted as a request with no tokens, so it has no price.
            if u.requests == 0 || audio.model(&m.id).is_ok() || images.model(&m.id).is_ok() {
                continue;
            }
            let n = u.tokens();
            if most.as_ref().is_none_or(|x| n > x.0) && m.id != crate::gateway::HELPERS {
                most = Some((n, m.clone()));
            }
            // Helpers are many small models, and no service sells them by this kind of token.
            models.push(if m.id == crate::gateway::HELPERS {
                row(m, *u, &Named::default())
            } else {
                row(m, *u, m)
            });
        }
        // Those that haven't answered yet have a price too.
        let conf = app.config()?;
        for e in app.engines() {
            for m in e.all_models() {
                let spent = models.iter().any(|x| x["id"] == m.id.as_str());
                if !spent
                    && m.makes().is_none()
                    && !e.is_npu_model(&m.id)
                    && crate::models::installed(&app, &e, m)
                    && conf.current().is_none_or(|id| id == e.id)
                {
                    let named = Named {
                        id: m.id.clone(),
                        name: m.name.clone(),
                        repo: m.repo.clone(),
                    };
                    models.push(row(&named, usage::Sum::default(), &named));
                }
            }
        }
        // Counted before halOS noted the model. The price is that of the one that runs, or ran most.
        let before = spent.total.less(known);
        if before.requests > 0 {
            let like = crate::engines::chosen(&app).or(most.map(|m| m.1)).unwrap_or_default();
            let none = Named::default();
            models.push(row(&none, before, &like));
        }
        let sensor = halos::power::status().watts.is_some() || app.env.dev();
        Ok(Json(json!({
            "settings": s, "since": spent.since, "models": models,
            "power_since": spent.power_since, "energy": spent.energy, "sensor": sensor, "days": spent.by_day,
            "list": { "at": list.at, "models": list.models.len(), "error": *lock(&app.costs.error) },
        })))
    })
    .await
}

pub async fn set(
    State(app): State<Shared>,
    _: Admin,
    Body(s): Body<Settings>,
) -> Answer<Json<Value>> {
    s.check().map_err(bad)?;
    if s.prices.len() > 1000 {
        return refuse(StatusCode::BAD_REQUEST, "These are too many prices.");
    }
    app.change_web(|w| {
        w.costs = s;
        Ok(Json(json!({})))
    })
}

pub async fn read_again(State(app): State<Shared>, _: Admin) -> Answer<Json<Value>> {
    blocking(move || {
        look_again(&app);
        let e = lock(&app.costs.error).clone();
        if !e.is_empty() {
            return refuse(StatusCode::BAD_GATEWAY, e);
        }
        Ok(Json(json!({})))
    })
    .await
}

/// Whether it is time to read the list: a day has gone by. Models have their price in the lists
/// before they answer, too.
pub fn due(app: &Shared) {
    if app.env.open() && list(app).at + DAY_S <= now() {
        look_again(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(id: &str, repo: &str) -> Listed {
        let price = Price {
            input: 1.0,
            output: 2.0,
            cached: None,
        };
        Listed {
            id: id.into(),
            repo: repo.into(),
            price,
        }
    }

    fn named(repo: &str, name: &str) -> Named {
        Named {
            id: "x".into(),
            name: name.into(),
            repo: repo.into(),
        }
    }

    #[test]
    fn a_model_gets_the_price_of_the_one_it_is_named_after() {
        let mut list = List {
            models: vec![
                listed("qwen/qwen4-3b", ""),
                listed("qwen/qwen4-35b-a3b", "Qwen/Qwen4-35B-A3B"),
                listed("qwen/qwen4-max", ""),
                listed("qwen/qwen3.8-flash", ""),
                listed("qwen/qwen3.8-27b", ""),
                listed("openai/gpt-oss-120b", ""),
                listed("nvidia/nemotron-3-super-120b-a12b", ""),
                listed("qwen/qwen3.8-2.4t-a95b", ""),
            ],
            ..Default::default()
        };
        let like = |l: &List, repo: &str, name: &str| {
            find(l, &named(repo, name)).map(|(x, how)| (x.id.clone(), how))
        };
        let is = |id: &str, how| Some((id.to_owned(), how));
        let flash = is("qwen/qwen3.8-flash", How::Name);
        for (repo, name, want) in [
            (
                "peonist-ai/halogen-qwen4-35b-a3b-ht5",
                "Qwen4-35B-A3B ht5",
                is("qwen/qwen4-35b-a3b", How::Same),
            ),
            (
                "Qwen/Qwen4-35B-A3B",
                "",
                is("qwen/qwen4-35b-a3b", How::Same),
            ),
            (
                "someone/qwen4-35b-a3b-special",
                "",
                is("qwen/qwen4-35b-a3b", How::Name),
            ),
            (
                "someone/My-Qwen4-35B-A3B-abliterated",
                "",
                is("qwen/qwen4-35b-a3b", How::Name),
            ),
            (
                "peonist-ai/halogen-qwen3.8-flash-next",
                "Qwen3.8-Flash-Next",
                flash.clone(),
            ),
            ("_share/tune", "Qwen3.8 Flash tune", flash),
            // Another size is another model.
            ("someone/qwen4-3b-a3b", "", is("qwen/qwen4-3b", How::Size)),
            ("someone/qwen4-300b", "", None),
            // Nothing by that name: one of about the same size.
            (
                "m/NemoChonk-Nano-95B-A7B-Preview-Halogen-Loom",
                "",
                is("nvidia/nemotron-3-super-120b-a12b", How::Size),
            ),
            ("m/Other-110B", "", is("openai/gpt-oss-120b", How::Size)),
            ("m/no-size", "no size", None),
        ] {
            assert_eq!(like(&list, repo, name), want, "{repo}");
        }
        list.bases
            .insert("m/no-size".into(), "Qwen/Qwen3.8-27B".into());
        assert_eq!(
            like(&list, "m/no-size", ""),
            is("qwen/qwen3.8-27b", How::Base)
        );
    }

    #[test]
    fn rates_are_turned_into_dollars() {
        let xml = r#"<Cube><Cube time='2026-12-24'><Cube currency='USD' rate='1.25'/><Cube currency="GBP" rate="0.75"/><Cube currency='XXX' rate='0'/></Cube></Cube>"#;
        let r = read_rates(xml);
        assert_eq!((r["EUR"], r["GBP"], r.get("XXX")), (0.8, 0.6, None));
        assert!(read_rates("<html>").is_empty());
    }

    #[test]
    fn the_list_leaves_out_what_is_free_or_a_variant() {
        let m = |id: &str, prompt: &str| json!({ "id": id, "pricing": { "prompt": prompt, "completion": prompt } });
        let v = json!({ "data": [m("a/b", "0.00000002"), m("a/b:batch", "0.00000001"), m("a/free", "0"), m("auto", "-1"), m("a/endless", "1e999"), m("a/none", "NaN")] });
        let l = read_list(&v).unwrap();
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].id.as_str(), l[0].price.input), ("a/b", 0.02));
        assert!(read_list(&json!({ "error": "no" })).is_err());
    }
}
