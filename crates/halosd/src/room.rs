//! The memory that requests hold while halOS reads them or has them wait. There is so much for
//! all of them together, and a share of it for each account.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::Bytes;

/// What they may hold together, and those of one account.
pub const TOGETHER: usize = 256 << 20;
pub const EACH: usize = 64 << 20;
/// What of each request isn't counted, so that an ordinary chat gets through however full it is.
/// How many requests an account may have going is limited elsewhere.
pub const FREE: usize = 1 << 20;

#[derive(Default)]
struct Held {
    all: usize,
    by: HashMap<String, usize>,
}

/// The files that requests to work on carry: recordings are large, so they have room of their own.
pub const UPLOADS_TOGETHER: usize = 512 << 20;
pub const UPLOADS_EACH: usize = 256 << 20;

#[derive(Clone)]
pub struct Rooms {
    held: Arc<Mutex<Held>>,
    together: usize,
    each: usize,
}

impl Default for Rooms {
    fn default() -> Rooms {
        Rooms::new(TOGETHER, EACH)
    }
}

/// What one request holds. It is free again when this goes.
pub struct Room {
    rooms: Rooms,
    who: Option<String>,
    bytes: usize,
}

fn counted(bytes: usize) -> usize {
    bytes.saturating_sub(FREE)
}

impl Rooms {
    pub fn new(together: usize, each: usize) -> Rooms {
        Rooms {
            held: Default::default(),
            together,
            each,
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// For one request. `who` is whose share it takes of: None on a worker, where the lead keeps
    /// the shares.
    pub fn room(&self, who: Option<&str>) -> Room {
        Room {
            rooms: self.clone(),
            who: who.map(str::to_owned),
            bytes: 0,
        }
    }

    #[cfg(test)]
    pub fn counted(&self) -> usize {
        self.held().all
    }

    #[cfg(test)]
    pub fn fill(&self, all: usize) {
        self.held().all = all;
    }
}

impl Room {
    /// False: there is no room for so much more.
    pub fn take(&mut self, more: usize) -> bool {
        let add = counted(self.bytes.saturating_add(more)) - counted(self.bytes);
        if add > 0 {
            let mut held = self.rooms.held();
            if held.all.saturating_add(add) > self.rooms.together {
                return false;
            }
            if let Some(who) = &self.who {
                let mine = held.by.get(who).copied().unwrap_or(0);
                if mine.saturating_add(add) > self.rooms.each {
                    return false;
                }
                held.by.insert(who.clone(), mine + add);
            }
            held.all += add;
        }
        self.bytes += more;
        true
    }

    /// The request itself, which keeps the room until the last of it is let go.
    pub fn with(self, request: Vec<u8>) -> Bytes {
        Bytes::from_owner(Kept(request, self))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let add = counted(self.bytes);
        if add == 0 {
            return;
        }
        let mut held = self.rooms.held();
        held.all = held.all.saturating_sub(add);
        if let Some(who) = &self.who
            && let Some(mine) = held.by.get_mut(who)
        {
            *mine = mine.saturating_sub(add);
            if *mine == 0 {
                held.by.remove(who);
            }
        }
    }
}

struct Kept(Vec<u8>, #[allow(dead_code)] Room);

impl AsRef<[u8]> for Kept {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: usize = 32 << 20;

    #[test]
    fn one_account_holds_only_so_much() {
        let rooms = Rooms::default();
        let (mut a, mut b) = (rooms.room(Some("a")), rooms.room(Some("a")));
        assert!(a.take(WHOLE) && b.take(WHOLE));
        let mut c = rooms.room(Some("a"));
        // What isn't counted still gets through, and no more than that and the rest of the share.
        assert!(c.take(3 * FREE));
        assert!(!c.take(1));
        assert!(rooms.room(Some("other")).take(2 * FREE));
        drop(a);
        assert!(c.take(1));
    }

    #[test]
    fn a_small_request_gets_through_when_it_is_full() {
        let rooms = Rooms::default();
        rooms.fill(TOGETHER);
        assert!(rooms.room(Some("a")).take(FREE));
        assert!(!rooms.room(Some("a")).take(FREE + 1));
        assert!(!rooms.room(None).take(FREE + 1));
    }

    #[test]
    fn the_room_goes_with_the_request() {
        let rooms = Rooms::default();
        let mut room = rooms.room(None);
        assert!(room.take(FREE + 10));
        let request = room.with(vec![0; FREE + 10]);
        let part = request.slice(..1);
        drop(request);
        assert_eq!(rooms.counted(), 10);
        drop(part);
        assert_eq!(rooms.counted(), 0);
    }
}
