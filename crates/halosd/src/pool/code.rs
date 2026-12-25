//! Pairing by a six-digit code. The two sides run SPAKE2 with it, so that someone who listens or
//! sits between them learns nothing they could try codes against: each guess needs a new run, and
//! a code allows only a few. Then each side proves that it got the same key for these two
//! certificates.

use halos::system::hex;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use spake2::{Ed25519Group, Identity, Password, Spake2};

fn names() -> (Identity, Identity) {
    (Identity::new(b"halos lead"), Identity::new(b"halos worker"))
}

pub type State = Spake2<Ed25519Group>;

pub fn lead(code: &str) -> (State, Vec<u8>) {
    let (a, b) = names();
    Spake2::start_a(&Password::new(code.as_bytes()), &a, &b)
}

pub fn worker(code: &str) -> (State, Vec<u8>) {
    let (a, b) = names();
    Spake2::start_b(&Password::new(code.as_bytes()), &a, &b)
}

/// What one side shows the other: it has the key, and these are the certificates it saw.
pub fn proof(key: &[u8], side: &str, lead_cert: &str, worker_cert: &str) -> String {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("any length is a key");
    for part in [side, lead_cert, worker_cert] {
        m.update(part.as_bytes());
        m.update(&[0]);
    }
    hex(&m.finalize().into_bytes())
}

pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || text.len() > 200 || !text.is_ascii() {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(typed: &str) -> (Vec<u8>, Vec<u8>) {
        let (a, to_b) = lead(typed);
        let (b, to_a) = worker("482913");
        (a.finish(&to_a).unwrap(), b.finish(&to_b).unwrap())
    }

    #[test]
    fn only_the_right_code_gives_both_the_same_key() {
        let (a, b) = keys("482913");
        assert_eq!(a, b);
        let (a, b) = keys("482914");
        assert_ne!(a, b);
    }

    #[test]
    fn a_proof_holds_for_one_side_and_these_certificates() {
        let one = proof(b"k", "lead", "a", "b");
        assert_ne!(one, proof(b"k", "worker", "a", "b"));
        assert_ne!(one, proof(b"k", "lead", "x", "b"));
        assert_ne!(one, proof(b"k", "lead", "a", "x"));
        assert_eq!(unhex(&one).map(|b| b.len()), Some(32));
        assert_eq!(unhex("é€"), None);
    }
}
