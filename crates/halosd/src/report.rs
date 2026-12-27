//! Tells apps what a request cost, in the answer itself: `usage.cost`, in US dollars. No standard
//! says how; this is what OpenRouter does and LiteLLM and other tools read. An app that doesn't
//! know it passes over it, and nothing else of the answer changes.

use axum::body::Bytes;
use axum::http::{HeaderMap, header};
use serde_json::Value;

use crate::costs::Price;

/// A whole answer is held back to add the cost. A longer one goes on as it is.
const MOST: usize = 16 << 20;

pub struct Report {
    price: Price,
    /// A stream of events, one line each. Otherwise one JSON object.
    events: bool,
    held: Vec<u8>,
    too_long: bool,
    /// Anthropic's API says what was read at the start of a stream, and the cost can only follow at
    /// its end: all input and, of it, what was still known.
    read: (u64, u64),
}

/// All input, what of it was still known, and output, as OpenAI's two APIs and Anthropic's count.
fn counts(usage: &Value) -> (u64, u64, u64) {
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let output = n(&usage["completion_tokens"]).max(n(&usage["output_tokens"]));
    if usage.get("cache_read_input_tokens").is_some() {
        let known = n(&usage["cache_read_input_tokens"]);
        let input = n(&usage["input_tokens"])
            .saturating_add(known)
            .saturating_add(n(&usage["cache_creation_input_tokens"]));
        return (input, known, output);
    }
    let input = n(&usage["prompt_tokens"]).max(n(&usage["input_tokens"]));
    let known = n(&usage["prompt_tokens_details"]["cached_tokens"])
        .max(n(&usage["input_tokens_details"]["cached_tokens"]));
    (input, known.min(input), output)
}

/// Where the object of the last `"usage":` begins. Quotes in an answer's own text are escaped, so
/// only a key matches.
pub(crate) fn usage_at(text: &[u8]) -> Option<usize> {
    const KEY: &[u8] = b"\"usage\":";
    let at = text.windows(KEY.len()).rposition(|w| w == KEY)? + KEY.len();
    let open = at + text[at..].iter().position(|b| !b.is_ascii_whitespace())?;
    (text[open] == b'{').then_some(open)
}

impl Report {
    /// None: not an answer that could hold the number.
    pub fn new(price: Price, answer: &HeaderMap) -> Option<Report> {
        let kind = answer.get(header::CONTENT_TYPE)?.to_str().ok()?;
        let kind = kind.to_ascii_lowercase();
        let events = kind.starts_with("text/event-stream");
        (events || kind.starts_with("application/json")).then_some(Report {
            price,
            events,
            held: Vec::new(),
            too_long: false,
            read: (0, 0),
        })
    }

    /// Takes the next piece of the answer and gives what can go on to the app.
    pub fn feed(&mut self, part: Bytes) -> Bytes {
        if self.too_long {
            return part;
        }
        self.held.extend_from_slice(&part);
        if self.events {
            // Whole lines go on at once.
            let Some(end) = self.held.iter().rposition(|b| *b == b'\n') else {
                return self.give_up_if_long();
            };
            let rest = self.held.split_off(end + 1);
            let lines = std::mem::replace(&mut self.held, rest);
            let mut out = Vec::with_capacity(lines.len() + 32);
            for line in lines.split_inclusive(|b| *b == b'\n') {
                self.add(line, &mut out);
            }
            return out.into();
        }
        self.give_up_if_long()
    }

    fn give_up_if_long(&mut self) -> Bytes {
        if self.held.len() <= MOST {
            return Bytes::new();
        }
        self.too_long = true;
        std::mem::take(&mut self.held).into()
    }

    /// The answer is over.
    pub fn end(&mut self) -> Bytes {
        let held = std::mem::take(&mut self.held);
        let mut out = Vec::with_capacity(held.len() + 32);
        self.add(&held, &mut out);
        out.into()
    }

    /// Copies a line or an answer, with the cost put first into its usage.
    fn add(&mut self, text: &[u8], out: &mut Vec<u8>) {
        let found = usage_at(text).and_then(|open| {
            let mut read = serde_json::Deserializer::from_slice(&text[open..]).into_iter::<Value>();
            Some((open, read.next()?.ok()?))
        });
        let Some((open, usage)) = found else {
            return out.extend_from_slice(text);
        };
        let (mut input, mut known, output) = counts(&usage);
        let start = b"\"message_start\"";
        if self.events && text.windows(start.len()).any(|w| w == start) {
            self.read = (input, known);
            return out.extend_from_slice(text);
        }
        if input == 0 {
            (input, known) = self.read;
        }
        if usage.get("cost").is_some() || input.saturating_add(output) == 0 {
            return out.extend_from_slice(text);
        }
        let p = self.price;
        let dollars = ((input - known) as f64 * p.input
            + known as f64 * p.cached.unwrap_or(p.input)
            + output as f64 * p.output)
            / 1e6;
        // To a millionth of a millionth, without the traces of binary fractions.
        let cost = Value::from((dollars * 1e12).round() / 1e12);
        out.extend_from_slice(&text[..=open]);
        out.extend_from_slice(format!("\"cost\":{cost},").as_bytes());
        out.extend_from_slice(&text[open + 1..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(kind: &'static str) -> Report {
        let price = Price {
            input: 1.0,
            output: 2.0,
            cached: Some(0.5),
        };
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_TYPE, kind.parse().unwrap());
        Report::new(price, &h).unwrap()
    }

    fn through(r: &mut Report, text: &str) -> String {
        // In small pieces, as it may arrive.
        let mut out = Vec::new();
        for piece in text.as_bytes().chunks(5) {
            out.extend_from_slice(&r.feed(Bytes::copy_from_slice(piece)));
        }
        out.extend_from_slice(&r.end());
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_whole_answer_gets_its_cost() {
        let body = r#"{"choices":[{"text":"\"usage\":{"}],"usage": {"prompt_tokens":1000,"completion_tokens":500,"prompt_tokens_details":{"cached_tokens":400}}}"#;
        let got = through(&mut report("application/json"), body);
        assert_eq!(
            got,
            body.replace(r#""usage": {"#, r#""usage": {"cost":0.0018,"#)
        );
        let none = r#"{"usage":null,"data":[]}"#;
        assert_eq!(through(&mut report("application/json"), none), none);
    }

    #[test]
    fn a_stream_gets_it_where_the_numbers_are() {
        let openai = "data: {\"usage\":null}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5}}\n\ndata: [DONE]\n\n";
        let got = through(&mut report("text/event-stream; charset=utf-8"), openai);
        assert_eq!(
            got,
            openai.replace("\"usage\":{", "\"usage\":{\"cost\":0.00002,")
        );
        let anthropic = "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":6,\"cache_read_input_tokens\":4,\"output_tokens\":0}}}\n\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":5}}\n\n";
        let got = through(&mut report("text/event-stream"), anthropic);
        let want = anthropic.replace(
            "\"usage\":{\"output",
            "\"usage\":{\"cost\":0.000018,\"output",
        );
        assert_eq!(got, want);
    }
}
