//! Wrong passwords and codes, counted, so that guessing gets slower with every try.
//!
//! Three counts decide. One for an account from one address: it gets a few tries, and then each
//! wrong one doubles the time until the next. One for an address, whatever the name, which waits
//! a minute at most. And one for
//! an account from everywhere, which only makes a try wait a little: someone who knows the
//! password still gets in while a stranger guesses at the same account from elsewhere.
//! Nothing here is kept over a restart, and nothing closes an account for good.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::http::StatusCode;

use crate::app::{Answer, lock, refuse};

/// How often a count may be wrong before the waiting starts, and the longest wait in seconds.
struct Rule {
    free: u32,
    longest: u64,
}

/// An account from one address.
const PAIR: Rule = Rule {
    free: 5,
    longest: 15 * 60,
};
/// One address, with any names. Behind a proxy everybody has the proxy's address, so this one
/// is mild.
const ADDRESS: Rule = Rule {
    free: 20,
    longest: 60,
};
/// One account, from all addresses. See `Turn::wait`.
const ACCOUNT: Rule = Rule {
    free: 20,
    longest: 20,
};
/// A count that saw nothing wrong for this long starts again.
const FORGET_S: u64 = 60 * 60;
/// Counts that are kept. When there are more, the ones that waited longest go.
const MOST: usize = 20_000;
/// Tries from outside the local network that may wait at one account at the same time. Each waits
/// by itself, so without this, many asked at once would not be slowed.
const WAITING: u32 = 5;
/// More places, for a first try at the account from an address. Someone who guesses from a few
/// addresses can't fill them, so the owner still gets in from elsewhere.
const FOR_NEW: u32 = 5;

impl Rule {
    /// Seconds to wait after this many wrong tries: 2, 4, 8 and so on.
    fn pause(&self, wrong: u32) -> u64 {
        if wrong < self.free {
            return 0;
        }
        let doubled = 1u64.checked_shl(wrong - self.free + 1);
        doubled.unwrap_or(u64::MAX).min(self.longest)
    }
}

#[derive(Clone, Copy)]
struct Count {
    wrong: u32,
    last: Instant,
}

#[derive(Default)]
pub struct Tries {
    counts: HashMap<String, Count>,
}

/// One try that was let in. It counts as wrong until `right` or `undo` says otherwise, so that
/// many tries at the same moment can't all slip through.
pub struct Turn {
    keys: [String; 3],
    /// Nothing was wrong at this account from this address so far.
    first: bool,
    /// How long to wait before looking at the password.
    pub wait: Duration,
}

impl Tries {
    /// Seconds until this count allows the next try.
    fn left(&self, key: &str, rule: &Rule, now: Instant) -> u64 {
        let Some(c) = self.counts.get(key) else {
            return 0;
        };
        let since = now.saturating_duration_since(c.last).as_secs();
        if since >= FORGET_S {
            return 0;
        }
        rule.pause(c.wrong).saturating_sub(since)
    }

    fn add(&mut self, key: &str, now: Instant) {
        if key.is_empty() {
            return;
        }
        let c = self.counts.entry(key.to_owned()).or_insert(Count {
            wrong: 0,
            last: now,
        });
        if now.saturating_duration_since(c.last).as_secs() >= FORGET_S {
            c.wrong = 0;
        }
        c.wrong = c.wrong.saturating_add(1);
        c.last = now;
    }

    fn take_back(&mut self, key: &str) {
        if let Some(c) = self.counts.get_mut(key) {
            c.wrong = c.wrong.saturating_sub(1);
            if c.wrong == 0 {
                self.counts.remove(key);
            }
        }
    }

    fn make_room(&mut self, now: Instant) {
        if self.counts.len() < MOST {
            return;
        }
        let old = |c: &Count| now.saturating_duration_since(c.last).as_secs();
        self.counts.retain(|_, c| old(c) < FORGET_S);
        if self.counts.len() < MOST {
            return;
        }
        // Those that say least go first: few wrong tries, and long ago. So many new names don't
        // wash away the count of one that is guessed at.
        let mut all: Vec<(u32, Reverse<u64>, String)> = self
            .counts
            .iter()
            .map(|(k, c)| (c.wrong, Reverse(old(c)), k.clone()))
            .collect();
        all.sort_unstable();
        for (_, _, key) in all.into_iter().take(MOST / 2) {
            self.counts.remove(&key);
        }
    }

    /// Lets a try in, or says how many seconds it has to wait.
    fn begin(&mut self, keys: [String; 3], now: Instant) -> Result<Turn, u64> {
        let [pair, address, account] = &keys;
        let left = self
            .left(pair, &PAIR, now)
            .max(self.left(address, &ADDRESS, now));
        if left > 0 {
            return Err(left);
        }
        let wait = Duration::from_secs(self.left(account, &ACCOUNT, now));
        let tried = |c: &Count| now.saturating_duration_since(c.last).as_secs() < FORGET_S;
        let first = !self.counts.get(pair).is_some_and(tried);
        self.make_room(now);
        for k in &keys {
            self.add(k, now);
        }
        Ok(Turn { keys, first, wait })
    }
}

static ALL: Mutex<Option<Tries>> = Mutex::new(None);

/// How many tries wait at each account.
static IN_LINE: Mutex<BTreeMap<String, u32>> = Mutex::new(BTreeMap::new());

pub struct Place(String);

impl Place {
    fn take(account: &str, first: bool) -> Answer<Place> {
        let mut all = lock(&IN_LINE);
        let waiting = all.entry(account.to_owned()).or_default();
        if *waiting >= WAITING + if first { FOR_NEW } else { 0 } {
            return refuse(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many tries at this account right now. Try again in a minute, or sign in from \
                 your own network.",
            );
        }
        *waiting += 1;
        Ok(Place(account.to_owned()))
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut all = lock(&IN_LINE);
        if let Some(waiting) = all.get_mut(&self.0) {
            *waiting -= 1;
            if *waiting == 0 {
                all.remove(&self.0);
            }
        }
    }
}

fn all<T>(f: impl FnOnce(&mut Tries) -> T) -> T {
    f(lock(&ALL).get_or_insert_with(Tries::default))
}

/// Names are whatever was typed. A long one must not fill the memory.
/// Without an address there is no count for it, and the first one is the account's alone.
fn keys(kind: &str, name: &str, from: Option<IpAddr>) -> [String; 3] {
    let name = crate::auth::sha(name);
    match from {
        Some(a) => [
            format!("{kind} {name} {a}"),
            format!("{kind} from {a}"),
            format!("{kind} {name}"),
        ],
        None => [format!("{kind} {name} -"), String::new(), String::new()],
    }
}

fn words(seconds: u64) -> String {
    match seconds {
        0..=1 => "a second".into(),
        2..=89 => format!("{seconds} seconds"),
        _ => format!("{} minutes", seconds.div_ceil(60)),
    }
}

/// Before a password or a code is looked at. `kind` keeps apart what doesn't belong together, such
/// as signing in and confirming a password while signed in.
pub fn begin(kind: &str, name: &str, from: Option<IpAddr>) -> Answer<Turn> {
    let keys = keys(kind, name, from);
    match all(|t| t.begin(keys, Instant::now())) {
        Ok(turn) => Ok(turn),
        Err(left) => refuse(
            StatusCode::TOO_MANY_REQUESTS,
            format!("Too many wrong tries. Try again in {}.", words(left)),
        ),
    }
}

impl Turn {
    /// It was right: the account starts from nothing again. What else was tried from the address
    /// stays counted, or signing in to one's own account would clear it.
    pub fn right(self) {
        let [pair, address, account] = &self.keys;
        all(|t| {
            t.counts.remove(pair);
            t.counts.remove(account);
            t.take_back(address);
        });
    }

    /// For a try from outside the local network: a place to wait in, held until the password has
    /// been looked at. None: there is nothing to wait for.
    pub fn line_up(&self) -> Answer<Option<Place>> {
        if self.wait.is_zero() {
            return Ok(None);
        }
        Place::take(&self.keys[2], self.first).map(Some)
    }

    /// It was neither right nor wrong: halOS couldn't look.
    pub fn undo(self) {
        all(|t| self.keys.iter().for_each(|k| t.take_back(k)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, s: u64) -> Instant {
        start + Duration::from_secs(s)
    }

    fn of(name: &str, from: &str) -> [String; 3] {
        keys("in", name, from.parse().ok())
    }

    #[test]
    fn waits_grow_and_end() {
        assert_eq!(PAIR.pause(4), 0);
        assert_eq!(PAIR.pause(5), 2);
        assert_eq!(PAIR.pause(6), 4);
        assert_eq!(PAIR.pause(13), 512);
        assert_eq!(PAIR.pause(14), 900);
        assert_eq!(PAIR.pause(u32::MAX), 900);
        assert_eq!(ACCOUNT.pause(1000), 20);
        assert_eq!(
            (words(1), words(45), words(900)),
            ("a second".into(), "45 seconds".into(), "15 minutes".into())
        );
    }

    #[test]
    fn wrong_tries_from_one_address_wait_longer_each_time() {
        let (mut t, start) = (Tries::default(), Instant::now());
        for _ in 0..5 {
            assert!(t.begin(of("sam", "10.0.0.5"), start).is_ok());
        }
        assert_eq!(t.begin(of("sam", "10.0.0.5"), start).err(), Some(2));
        // A try that was refused doesn't count, or nobody would ever get a turn.
        assert_eq!(t.begin(of("sam", "10.0.0.5"), at(start, 1)).err(), Some(1));
        assert!(t.begin(of("sam", "10.0.0.5"), at(start, 2)).is_ok());
        assert_eq!(t.begin(of("sam", "10.0.0.5"), at(start, 3)).err(), Some(3));
        // Other people at that address, and sam from elsewhere, are not held up.
        assert!(t.begin(of("ann", "10.0.0.5"), at(start, 3)).is_ok());
        let other = t.begin(of("sam", "10.0.0.6"), at(start, 3)).ok().unwrap();
        assert_eq!(other.wait, Duration::ZERO);
    }

    #[test]
    fn the_right_password_starts_from_nothing() {
        // Through the shared counts, as signing in does.
        for _ in 0..4 {
            let _ = begin("test", "ada", "10.0.0.7".parse().ok());
        }
        begin("test", "ada", "10.0.0.7".parse().ok())
            .ok()
            .unwrap()
            .right();
        for _ in 0..5 {
            assert!(begin("test", "ada", "10.0.0.7".parse().ok()).is_ok());
        }
        let refused = begin("test", "ada", "10.0.0.7".parse().ok()).err().unwrap();
        assert_eq!(refused.0, StatusCode::TOO_MANY_REQUESTS);
        assert!(refused.1.contains("2 seconds"), "{}", refused.1);
    }

    #[test]
    fn without_an_address_only_the_account_counts() {
        let (mut t, start) = (Tries::default(), Instant::now());
        for _ in 0..5 {
            assert!(t.begin(keys("confirm", "sam", None), start).is_ok());
        }
        assert!(t.begin(keys("confirm", "sam", None), start).is_err());
        for _ in 0..30 {
            let _ = t.begin(keys("confirm", "sam", None), start);
        }
        assert!(t.begin(keys("confirm", "ann", None), start).is_ok());
        assert_eq!(t.counts.len(), 2);
    }

    #[test]
    fn a_try_that_could_not_be_looked_at_does_not_count() {
        let (mut t, start) = (Tries::default(), Instant::now());
        for _ in 0..4 {
            let _ = t.begin(of("sam", "10.0.0.5"), start);
        }
        // What `undo` does, on these counts.
        let turn = t.begin(of("sam", "10.0.0.5"), start).ok().unwrap();
        turn.keys.iter().for_each(|k| t.take_back(k));
        assert!(t.begin(of("sam", "10.0.0.5"), start).is_ok());
        assert!(t.begin(of("sam", "10.0.0.5"), start).is_err());
    }

    #[test]
    fn a_stranger_cannot_close_an_account_for_its_owner() {
        let (mut t, start) = (Tries::default(), Instant::now());
        // Guesses at one account from many addresses.
        for i in 0..200 {
            let _ = t.begin(of("ada", &format!("203.0.113.{i}")), start);
        }
        // Its owner, from home, waits a little and is let in.
        let turn = t
            .begin(of("ada", "192.168.1.5"), at(start, 1))
            .ok()
            .unwrap();
        assert_eq!(turn.wait, Duration::from_secs(19));
        // And one address that tries many names has to stop for a while.
        let (mut t, mut refused) = (Tries::default(), 0);
        for i in 0..30 {
            refused += u32::from(
                t.begin(of(&format!("name{i}"), "203.0.113.9"), start)
                    .is_err(),
            );
        }
        assert_eq!(refused, 10);
        assert!(t.begin(of("ada", "192.168.1.5"), start).is_ok());
    }

    #[test]
    fn counts_are_forgotten_and_never_too_many() {
        let (mut t, start) = (Tries::default(), Instant::now());
        for _ in 0..14 {
            t.add(&of("sam", "10.0.0.5")[0], start);
        }
        assert_eq!(t.left(&of("sam", "10.0.0.5")[0], &PAIR, start), 900);
        assert_eq!(t.left(&of("sam", "10.0.0.5")[0], &PAIR, at(start, 900)), 0);
        assert!(t.begin(of("sam", "10.0.0.5"), at(start, FORGET_S)).is_ok());
        assert_eq!(t.counts[&of("sam", "10.0.0.5")[0]].wrong, 1);
        for i in 0..MOST as u64 + 500 {
            t.add(&format!("k{i}"), at(start, FORGET_S + i / 100));
            t.make_room(at(start, FORGET_S + i / 100));
        }
        assert!(t.counts.len() <= MOST);
    }

    #[test]
    fn only_a_few_tries_wait_at_an_account_at_once() {
        let account = "test line";
        let held: Vec<Place> = (0..WAITING)
            .map(|_| Place::take(account, false).ok().unwrap())
            .collect();
        let full = Place::take(account, false).err().unwrap();
        assert_eq!(full.0, StatusCode::TOO_MANY_REQUESTS);
        assert!(Place::take("test other line", false).is_ok());
        // Somebody new still finds a place, until those are taken too.
        let new: Vec<Place> = (0..FOR_NEW)
            .map(|_| Place::take(account, true).ok().unwrap())
            .collect();
        assert!(Place::take(account, true).is_err());
        drop((held, new));
        assert!(Place::take(account, false).is_ok());
    }

    #[test]
    fn signing_in_keeps_what_else_was_tried_from_the_address() {
        let from: Option<IpAddr> = "10.0.0.8".parse().ok();
        for i in 0..19 {
            let _ = begin("test", &format!("victim{i}"), from);
        }
        begin("test", "me", from).ok().unwrap().right();
        let _ = begin("test", "victim19", from);
        let refused = begin("test", "victim20", from).err().unwrap();
        assert_eq!(refused.0, StatusCode::TOO_MANY_REQUESTS);
    }

    #[test]
    fn many_new_names_leave_a_guessed_at_one_counted() {
        let (mut t, start) = (Tries::default(), Instant::now());
        for _ in 0..14 {
            t.add("guessed at", start);
        }
        for i in 0..MOST * 2 {
            t.add(&format!("k{i}"), at(start, 1));
            t.make_room(at(start, 1));
        }
        assert_eq!(t.counts["guessed at"].wrong, 14);
    }
}
