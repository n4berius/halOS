//! The most a key or a person may use: by the week as a rule, with a smaller amount for any 5 hours
//! on top. Tokens, or credits: what the tokens would cost in US dollars from an online
//! service. Nobody pays them. The presets are ready-made limits that an admin can change for everybody
//! who has them.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, ZonedDateTime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::{Answer, refuse};
use crate::auth::{Admin, Someone, Web};
use crate::{Body, Shared};

/// The most that a limit can be, so that no sum of a few runs over.
const LARGEST: u64 = 1_000_000_000_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    #[default]
    Tokens,
    /// Counted in millionths. A credit is a US dollar.
    Credits,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Every {
    Day,
    #[default]
    Week,
    Month,
    /// Once and for all.
    Total,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limit {
    pub unit: Unit,
    /// Up to 0.0.9 there were only tokens.
    #[serde(alias = "tokens")]
    pub most: u64,
    pub every: Every,
    /// The most of that in 5 hours.
    pub five_hours: Option<u64>,
    /// It comes from this preset and changes with it.
    pub preset: Option<String>,
}

impl Limit {
    /// As it is to be kept: right, and with the amounts of its preset.
    pub fn settled(self, plans: &Plans) -> Answer<Limit> {
        let l = match &self.preset {
            None => self,
            Some(name) => match plans.limit(name) {
                Some(l) => l,
                None => {
                    return refuse(
                        StatusCode::BAD_REQUEST,
                        format!("There is no preset {name}."),
                    );
                }
            },
        };
        amounts(l.most, l.five_hours)?;
        Ok(l)
    }

    /// An amount in words.
    pub fn amount(&self, n: u64) -> String {
        match self.unit {
            Unit::Tokens => format!("{n} tokens"),
            Unit::Credits => format!("{} credits", n as f64 / 1e6),
        }
    }
}

fn amounts(most: u64, five_hours: Option<u64>) -> Answer<()> {
    let bad = |why: &str| refuse(StatusCode::BAD_REQUEST, why);
    if !(1..=LARGEST).contains(&most) {
        return bad("Choose a limit above zero.");
    }
    if five_hours == Some(0) {
        return bad("Choose a 5-hour limit above zero, or none.");
    }
    if five_hours.is_some_and(|n| n > most) {
        return bad("The 5-hour limit can't be higher than the limit it is a part of.");
    }
    Ok(())
}

/// A limit in the settings. Up to 0.0.9 halOS can't read a week there, and somebody may go back to
/// it. So the part it knows says about the same in tokens and by the month, and it skips the rest.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Stored", into = "Stored")]
pub struct Saved(pub Limit);

#[derive(Serialize, Deserialize)]
struct Stored {
    tokens: u64,
    every: Every,
    /// Since 0.0.10.
    #[serde(default)]
    now: Option<Limit>,
}

impl From<Stored> for Saved {
    fn from(s: Stored) -> Saved {
        Saved(s.now.unwrap_or(Limit {
            most: s.tokens,
            every: s.every,
            ..Default::default()
        }))
    }
}

impl From<Saved> for Stored {
    fn from(Saved(l): Saved) -> Stored {
        let tokens = match l.unit {
            Unit::Tokens => l.most,
            // 2 million tokens for a dollar.
            Unit::Credits => l.most.saturating_mul(2),
        };
        let (tokens, every) = match l.every {
            Every::Week => (tokens.saturating_mul(4), Every::Month),
            e => (tokens, e),
        };
        Stored {
            tokens: tokens.min(LARGEST),
            every,
            now: Some(l),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub week: u64,
    pub five_hours: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    /// Both are kept, so that a change of the unit and back loses nothing.
    pub tokens: Size,
    pub credits: Size,
}

/// What counts for all limits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plans {
    /// What the presets are counted in.
    pub unit: Unit,
    /// The day a week starts on, 0 for Monday, at midnight.
    pub day: u8,
    /// Where it is midnight then, such as "Europe/Berlin". None until an admin saved a limit: UTC.
    pub zone: Option<String>,
    pub presets: Vec<Preset>,
    /// Higher presets go ahead when the engine is busy. Since 0.0.11.
    #[serde(default = "yes")]
    pub priority: bool,
}

fn yes() -> bool {
    true
}

impl Default for Plans {
    /// One machine reads some hundred to a few thousand tokens a second. Max is about what it can
    /// do for one person who keeps it busy.
    fn default() -> Plans {
        let preset = |name: &str, tokens: (u64, u64), cents: (u64, u64)| {
            let size = |(week, five): (u64, u64), by: u64| Size {
                week: week * by,
                five_hours: Some(five * by),
            };
            Preset {
                name: name.into(),
                tokens: size(tokens, 1_000_000),
                credits: size(cents, 10_000),
            }
        };
        Plans {
            unit: Unit::Tokens,
            day: 0,
            zone: None,
            priority: true,
            presets: vec![
                preset("Standard", (5, 1), (100, 25)),
                preset("Pro", (20, 4), (500, 100)),
                preset("Ultra", (50, 10), (1200, 300)),
                preset("Max", (100, 20), (2500, 500)),
            ],
        }
    }
}

impl Plans {
    fn limit(&self, name: &str) -> Option<Limit> {
        let p = self.presets.iter().find(|p| p.name == name)?;
        let size = match self.unit {
            Unit::Tokens => p.tokens,
            Unit::Credits => p.credits,
        };
        Some(Limit {
            unit: self.unit,
            most: size.week,
            every: Every::Week,
            five_hours: size.five_hours,
            preset: Some(p.name.clone()),
        })
    }

    /// How far ahead somebody with this limit goes: by the step of the preset. Without a limit it is
    /// the highest, and a limit without a preset is the lowest.
    pub fn rank(&self, limit: Option<&Limit>) -> u64 {
        let top = self.presets.len().saturating_sub(1);
        let step = match limit {
            _ if !self.priority => 0,
            None => top,
            Some(l) => {
                let mut all = self.presets.iter();
                all.position(|p| Some(&p.name) == l.preset.as_ref())
                    .unwrap_or(0)
            }
        };
        step as u64
    }

    fn check(&self) -> Answer<()> {
        let names =
            |p: &Plans| -> Vec<String> { p.presets.iter().map(|p| p.name.clone()).collect() };
        if names(self) != names(&Plans::default()) {
            return refuse(StatusCode::BAD_REQUEST, "The presets keep their names.");
        }
        for s in self.presets.iter().flat_map(|p| [p.tokens, p.credits]) {
            amounts(s.week, s.five_hours)?;
        }
        let known = |z: &String| TimeZone::get(z).is_ok();
        if self.day > 6 || !self.zone.as_ref().is_none_or(known) {
            return refuse(
                StatusCode::BAD_REQUEST,
                "Choose the day a week starts on, and a time zone that exists.",
            );
        }
        Ok(())
    }

    /// Everybody with a preset gets what it holds now.
    fn give_out(&self, w: &mut Web) {
        let keys = w.keys.iter_mut().filter_map(|k| k.limit.as_mut());
        for Saved(l) in w.limits.values_mut().chain(keys) {
            if let Some(new) = l.preset.as_ref().and_then(|name| self.limit(name)) {
                *l = new;
            }
        }
    }

    fn at(&self, at: u64) -> ZonedDateTime {
        let zone = self.zone.as_ref().and_then(|z| TimeZone::get(z).ok());
        Timestamp::from_second(at as i64)
            .unwrap_or_default()
            .to_zoned_datetime(zone.unwrap_or(TimeZone::UTC))
    }

    /// When the week that is going on began, and when the next one does: at midnight there, also
    /// when the clocks change in between.
    pub fn week(&self, at: u64) -> (u64, u64) {
        let here = self.at(at);
        let today = here.date();
        let gone = (today.weekday().to_monday_zero_offset() - self.day as i8).rem_euclid(7);
        let first = today.saturating_sub(i64::from(gone).days());
        let start = |d: Date| {
            let midnight = d.to_zoned_datetime(here.time_zone().clone());
            midnight.map_or(at, |z| z.timestamp().as_second().max(0) as u64)
        };
        (start(first), start(first.saturating_add(7.days())))
    }

    pub fn moment(&self, at: u64) -> String {
        let zone = self.zone.as_deref().unwrap_or("UTC").replace('_', " ");
        let at = self.at(at);
        format!("{} ({zone} time)", at.strftime("%A, %B %-d at %H:%M"))
    }
}

/// Also for people who aren't admins: they may limit a key of their own.
pub async fn get(State(app): State<Shared>, _: Someone) -> Answer<Json<Value>> {
    let plans = app.web(|w| w.plans.clone())?;
    let model = crate::engines::chosen(&app).unwrap_or_default();
    let (price, known) = crate::costs::price(&app, &model);
    Ok(Json(json!({
        "plans": plans, "model": { "name": model.name, "price": price, "known": known },
    })))
}

pub async fn set(State(app): State<Shared>, _: Admin, Body(p): Body<Plans>) -> Answer<Json<Value>> {
    p.check()?;
    app.change_web(|w| {
        p.give_out(w);
        w.plans = p;
        Ok(Json(json!({})))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> u64 {
        text.parse::<Timestamp>().unwrap().as_second() as u64
    }

    #[test]
    fn a_week_starts_at_midnight_of_the_admins_day() {
        let week = |day, zone: &str, now: &str| {
            let p = Plans {
                day,
                zone: Some(zone.into()),
                ..Default::default()
            };
            p.week(at(now))
        };
        let is = |a: &str, b: &str| (at(a), at(b));
        // A Thursday.
        let now = "2026-12-24T21:00:00Z";
        let monday = is("2026-12-21T00:00:00Z", "2026-12-28T00:00:00Z");
        assert_eq!(week(0, "UTC", now), monday);
        assert_eq!(Plans::default().week(at(now)), monday);
        assert_eq!(
            week(3, "UTC", now),
            is("2026-12-24T00:00:00Z", "2026-12-31T00:00:00Z")
        );
        assert_eq!(
            week(4, "America/New_York", now),
            is("2026-12-18T05:00:00Z", "2026-12-25T05:00:00Z")
        );
        // Still Sunday there.
        let late = week(0, "America/New_York", "2026-12-28T04:59:59Z");
        assert_eq!(late.1, at("2026-12-28T05:00:00Z"));
        // The clocks change on March 14, 2027.
        assert_eq!(
            week(0, "America/New_York", "2027-03-10T12:00:00Z"),
            is("2027-03-08T05:00:00Z", "2027-03-15T04:00:00Z")
        );
    }

    #[test]
    fn an_older_halos_can_read_every_limit() {
        #[derive(Debug, PartialEq, Deserialize)]
        #[serde(rename_all = "lowercase")]
        enum Old {
            Day,
            Month,
            Total,
        }
        #[derive(Deserialize)]
        struct OldLimit {
            tokens: u64,
            every: Old,
        }
        for (unit, every, old, tokens) in [
            (Unit::Tokens, Every::Day, Old::Day, 100),
            (Unit::Tokens, Every::Week, Old::Month, 400),
            (Unit::Tokens, Every::Month, Old::Month, 100),
            (Unit::Tokens, Every::Total, Old::Total, 100),
            (Unit::Credits, Every::Week, Old::Month, 800),
        ] {
            let l = Saved(Limit {
                unit,
                most: 100,
                every,
                five_hours: Some(7),
                preset: None,
            });
            let text = serde_json::to_string(&l).unwrap();
            assert_eq!(serde_json::from_str::<Saved>(&text).unwrap(), l);
            let o: OldLimit = serde_json::from_str(&text).unwrap();
            assert_eq!((o.every, o.tokens), (old, tokens), "{text}");
        }
        // What 0.0.7 to 0.0.9 wrote.
        let l: Saved = serde_json::from_str(r#"{"tokens":100,"every":"month"}"#).unwrap();
        assert_eq!((l.0.most, l.0.every), (100, Every::Month));
        assert_eq!((l.0.unit, l.0.five_hours), (Unit::Tokens, None));
    }

    #[test]
    fn only_limits_that_make_sense() {
        let p = Plans::default();
        p.check().unwrap();
        let ok = |most, five_hours| {
            let l = Limit {
                most,
                five_hours,
                ..Default::default()
            };
            l.settled(&p).is_ok()
        };
        assert!(ok(100, None) && ok(100, Some(100)));
        assert!(!ok(0, None) && !ok(100, Some(0)) && !ok(100, Some(101)) && !ok(u64::MAX, None));
        for wrong in [
            Plans {
                day: 7,
                ..p.clone()
            },
            Plans {
                zone: Some("../etc/passwd".into()),
                ..p.clone()
            },
            Plans {
                presets: vec![],
                ..p.clone()
            },
        ] {
            assert!(wrong.check().is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_change_of_a_preset_reaches_everybody_who_has_it() {
        let mut p = Plans::default();
        let has = |name: &str| Limit {
            preset: Some(name.into()),
            ..Default::default()
        };
        assert!(has("Gold").settled(&p).is_err());
        let rank = |l: Option<&Limit>| p.rank(l);
        let ranks = (rank(None), rank(Some(&has("Pro"))), rank(Some(&has(""))));
        assert_eq!(ranks, (3, 1, 0));
        let pro = has("Pro").settled(&p).unwrap();
        assert_eq!((pro.most, pro.five_hours), (20_000_000, Some(4_000_000)));
        let own = Limit {
            most: 5,
            ..Default::default()
        };
        let mut w = Web::default();
        w.limits.insert("sam".into(), Saved(pro));
        w.limits.insert("kim".into(), Saved(own.clone()));
        p.unit = Unit::Credits;
        p.presets[1].credits.week = 7_000_000;
        p.give_out(&mut w);
        let sam = &w.limits["sam"].0;
        assert_eq!((sam.unit, sam.most), (Unit::Credits, 7_000_000));
        assert_eq!(sam.amount(sam.most), "7 credits");
        assert_eq!(w.limits["kim"].0, own);
    }
}
