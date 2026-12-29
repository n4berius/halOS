//! Turns what was fetched into plain text a model can read.

use anyhow::{Context, Result, bail, ensure};
use dom_smoothie::Readability;
use htmd::HtmlToMarkdown;

/// The most that is returned at once, in characters. The rest is asked for with `offset`.
pub const MOST: usize = 40_000;

pub struct Text {
    pub title: String,
    pub text: String,
}

/// The charset named by the content type, or by the page itself near its start.
fn decode(kind: &str, body: &[u8]) -> String {
    let named = |s: &str| {
        let rest = &s[s.find("charset=")? + 8..];
        let name: String = rest
            .trim_start_matches(['"', '\''])
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || "-_:".contains(*c))
            .collect();
        encoding_rs::Encoding::for_label(name.as_bytes())
    };
    let start = String::from_utf8_lossy(&body[..body.len().min(2048)]).to_lowercase();
    let encoding = named(kind)
        .or_else(|| named(&start))
        .unwrap_or(encoding_rs::UTF_8);
    encoding.decode(body).0.into_owned()
}

fn markdown(html: &str) -> Result<String> {
    let converter = HtmlToMarkdown::builder()
        .skip_tags(vec![
            "script", "style", "iframe", "noscript", "svg", "form", "nav", "template",
        ])
        .build();
    Ok(converter.convert(html)?)
}

/// The article of a page, or all of its words when it has none.
fn html(source: &str, url: &str) -> Result<Text> {
    let article = Readability::new(source, Some(url), None)
        .ok()
        .and_then(|mut r| r.parse().ok());
    if let Some(a) = article {
        let text = markdown(&a.content)?;
        if text.trim().len() > 200 {
            return Ok(Text {
                title: a.title,
                text,
            });
        }
    }
    let lower = source.to_ascii_lowercase();
    let title = lower
        .find("<title")
        .and_then(|at| {
            let from = at + lower[at..].find('>')? + 1;
            let to = from + lower[from..].find("</title")?;
            Some(source[from..to].trim().to_owned())
        })
        .unwrap_or_default();
    Ok(Text {
        title,
        text: markdown(source)?,
    })
}

pub fn read(kind: &str, body: &[u8], url: &str) -> Result<Text> {
    let essence = kind.split(';').next().unwrap_or_default().trim();
    let pdf = essence == "application/pdf" || body.starts_with(b"%PDF-");
    let out = if pdf {
        let text = pdf_extract::extract_text_from_mem(body).context("That PDF can't be read.")?;
        Text {
            title: String::new(),
            text,
        }
    } else if matches!(essence, "text/html" | "application/xhtml+xml") || essence.is_empty() {
        html(&decode(kind, body), url)?
    } else if essence.starts_with("text/") || essence.ends_with("json") || essence.ends_with("xml")
    {
        Text {
            title: String::new(),
            text: decode(kind, body),
        }
    } else {
        bail!("That is a file halOS can't read as text.");
    };
    ensure!(
        !out.text.trim().is_empty(),
        "There is no text on this page. It may need a browser that runs scripts, which halOS \
         doesn't."
    );
    Ok(out)
}

/// A part of a long text, and where the next one starts.
pub fn part(text: &str, offset: usize) -> (String, Option<usize>) {
    let mut chars = text.chars().skip(offset);
    let part: String = chars.by_ref().take(MOST).collect();
    let next = chars.next().is_some().then(|| offset.saturating_add(MOST));
    (part, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_becomes_plain_text_without_its_scripts() {
        let words = "halOS reads this sentence for the test. ".repeat(20);
        let page = format!(
            "<html><head><title>A test</title><script>steal()</script></head><body>\
             <nav>Menu</nav><article><h1>Heading</h1><p>{words}<a href=\"/next\">more</a></p>\
             </article></body></html>"
        );
        let t = read(
            "text/html; charset=utf-8",
            page.as_bytes(),
            "https://example.com/a",
        )
        .unwrap();
        assert_eq!(t.title, "A test");
        assert!(t.text.contains("halOS reads this sentence"), "{}", t.text);
        assert!(t.text.contains("https://example.com/next"), "{}", t.text);
        assert!(!t.text.contains("steal") && !t.text.contains("<p>"));
    }

    #[test]
    fn other_kinds_and_charsets() {
        let t = read("text/plain; charset=iso-8859-1", b"caf\xe9", "").unwrap();
        assert_eq!(t.text, "café");
        assert!(read("image/png", b"\x89PNG", "").is_err());
        assert!(read("text/html", b"<html><script>x</script></html>", "").is_err());
        assert!(read("application/pdf", b"%PDF-1.7 nonsense", "").is_err());
    }

    #[test]
    fn a_long_text_comes_in_parts() {
        let long = "é".repeat(MOST + 5);
        let (a, next) = part(&long, 0);
        assert_eq!((a.chars().count(), next), (MOST, Some(MOST)));
        let (b, next) = part(&long, MOST);
        assert_eq!((b.chars().count(), next), (5, None));
    }
}
