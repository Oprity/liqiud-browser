//! Searching the web and reading results as plain data.
//!
//! The default engine is Google. Google's results page is rendered by
//! JavaScript, so a plain HTTP fetch usually returns only a JS shell
//! (or a bot-check / consent page) — the parser detects that and the
//! search reports zero results. [`search`] therefore falls back, in
//! order, to Brave and then Bing, both of which serve server-rendered
//! HTML that can be parsed without JavaScript. An explicitly chosen
//! engine is tried alone (so `--engine google` fails loudly instead
//! of silently answering with a different engine).

use crate::addr::Engine;
use crate::fetch;
use anyhow::{Context, Result, bail};
use scraper::{Html, Selector};
use serde::Serialize;
use url::Url;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchResult {
    pub title: String,
    /// Best-known destination URL (for Brave this is reconstructed
    /// from the display URL; follow [`visit_url`] to land exactly).
    pub url: String,
    /// Human-readable display URL as shown by the engine.
    pub display_url: String,
    pub snippet: String,
    /// URL to fetch to reach the result (a redirect URL for some
    /// engines; fetching it follows through to the destination).
    pub visit_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchOutcome {
    pub query: String,
    /// Engine that actually produced the results.
    pub engine: Engine,
    /// Engines that were tried, in order, including failures.
    pub attempted: Vec<Engine>,
    pub results: Vec<SearchResult>,
    /// Human-readable note, e.g. why a fallback happened.
    pub note: Option<String>,
}

impl SearchOutcome {
    pub fn render(&self) -> String {
        let mut out = format!(
            "Results for {:?} (via {})\n",
            self.query,
            self.engine.name()
        );
        if let Some(note) = &self.note {
            out.push_str(&format!("note: {note}\n"));
        }
        for (i, r) in self.results.iter().enumerate() {
            out.push_str(&format!("\n{}. {}\n   {}\n", i + 1, r.title, r.display_url));
            if !r.snippet.is_empty() {
                out.push_str(&format!("   {}\n", r.snippet));
            }
        }
        if self.results.is_empty() {
            out.push_str("\n(no results)\n");
        }
        out
    }
}

/// Search with `engine`. When `engine` is the default (Google), a
/// Google failure falls back to Brave, then Bing.
pub fn search(query: &str, engine: Engine) -> Result<SearchOutcome> {
    let query = query.trim();
    if query.is_empty() {
        bail!("empty search query");
    }
    let chain: Vec<Engine> = if engine == Engine::Google {
        vec![Engine::Google, Engine::Brave, Engine::Bing]
    } else {
        vec![engine]
    };
    let mut attempted = Vec::new();
    let mut note = None;
    let mut last_err = None;
    for candidate in chain {
        attempted.push(candidate);
        match search_with(candidate, query) {
            Ok(mut results) if !results.is_empty() => {
                if candidate != engine {
                    note = Some(format!(
                        "{} returned no readable results (its results page needs JavaScript or a bot check); \
                         answered with {} instead",
                        engine.name(),
                        candidate.name()
                    ));
                }
                results.truncate(10);
                return Ok(SearchOutcome {
                    query: query.to_string(),
                    engine: candidate,
                    attempted,
                    results,
                    note,
                });
            }
            Ok(_) => {
                note = Some(format!("{} returned no readable results", candidate.name()));
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }
    Err(last_err
        .unwrap_or_else(|| anyhow::anyhow!("no search engine returned results for {query:?}")))
    .with_context(|| {
        format!(
            "search failed (tried: {})",
            attempted
                .iter()
                .map(|e| e.name())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

fn search_with(engine: Engine, query: &str) -> Result<Vec<SearchResult>> {
    let url = engine.search_url(query);
    let page = fetch::fetch(&url).with_context(|| format!("fetching {engine:?} search"))?;
    if page.status >= 400 {
        bail!("search engine returned HTTP {}", page.status);
    }
    Ok(parse_results(engine, &page.body, &page.final_url))
}

pub fn parse_results(engine: Engine, html: &str, base_url: &str) -> Vec<SearchResult> {
    match engine {
        Engine::Google => parse_google(html, base_url),
        Engine::Brave => parse_brave(html, base_url),
        Engine::Bing => parse_bing(html, base_url),
        Engine::DuckDuckGo => parse_duckduckgo(html, base_url),
    }
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn text_of(el: scraper::ElementRef) -> String {
    collapse(&el.text().collect::<String>())
}

fn resolve(base: &str, href: &str) -> Option<String> {
    Url::parse(base).ok()?.join(href).ok().map(Into::into)
}

/// Google serves a JS shell (or a bot/consent page) to plain HTTP
/// clients: no `<h3>` results are present. Detect that so callers
/// fall back instead of reporting a bogus empty page.
pub fn google_is_js_shell(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    lower.contains("enablejs")
        || lower.contains("unusual traffic")
        || lower.contains("sorry, your computer or network")
        || lower.contains("consent.google")
}

fn parse_google(html: &str, base: &str) -> Vec<SearchResult> {
    if google_is_js_shell(html) {
        return Vec::new();
    }
    let doc = Html::parse_document(html);
    let sel = Selector::parse("a").expect("selector");
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for a in doc.select(&sel) {
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        // Results are anchors wrapping an <h3>; skip nav/footer links.
        if !a
            .select(&Selector::parse("h3").expect("selector"))
            .next()
            .is_some()
        {
            continue;
        }
        let title = text_of(a);
        if title.is_empty() {
            continue;
        }
        // Google wraps destinations: /url?q=<encoded>&sa=…
        let dest = if href.starts_with("/url?") || href.contains("/url?") {
            Url::parse(&format!("https://www.google.com{href}"))
                .ok()
                .and_then(|u| {
                    u.query_pairs()
                        .find(|(k, _)| k == "q")
                        .map(|(_, v)| v.into_owned())
                })
        } else {
            resolve(base, href)
        };
        let Some(dest) = dest else { continue };
        if !seen.insert(dest.clone()) {
            continue;
        }
        out.push(SearchResult {
            display_url: display_from_url(&dest),
            url: dest.clone(),
            visit_url: dest,
            title,
            snippet: String::new(),
        });
    }
    out
}

fn parse_brave(html: &str, base: &str) -> Vec<SearchResult> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("div.snippet").expect("selector");
    let mut out = Vec::new();
    for snippet in doc.select(&sel) {
        if snippet.value().attr("data-type") != Some("web") {
            continue;
        }
        // Title link is the first anchor inside the result.
        let Some(a) = snippet
            .select(&Selector::parse("a").expect("selector"))
            .next()
        else {
            continue;
        };
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let title = snippet
            .select(&Selector::parse(".title").expect("selector"))
            .next()
            .and_then(|t| t.value().attr("title").map(str::to_string))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| text_of(a));
        if title.is_empty() {
            continue;
        }
        let display = snippet
            .select(&Selector::parse("cite.snippet-url").expect("selector"))
            .next()
            .map(text_of)
            .unwrap_or_default();
        let snippet_text = snippet
            .select(&Selector::parse(".generic-snippet .content").expect("selector"))
            .next()
            .map(text_of)
            .unwrap_or_default();
        let visit_url = resolve(base, href).unwrap_or_else(|| href.to_string());
        let url = reconstruct_from_display(&display).unwrap_or_else(|| visit_url.clone());
        out.push(SearchResult {
            title,
            url,
            display_url: display,
            snippet: snippet_text,
            visit_url,
        });
    }
    out
}

/// Brave shows `https://host › path › …`; rebuild a plausible URL.
fn reconstruct_from_display(display: &str) -> Option<String> {
    let parts: Vec<&str> = display
        .split('›')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let first = parts.first()?;
    if !first.starts_with("http") {
        return None;
    }
    let mut url = first.to_string();
    for part in &parts[1..] {
        url.push('/');
        url.push_str(part);
    }
    Url::parse(&url).ok().map(Into::into)
}

fn parse_bing(html: &str, base: &str) -> Vec<SearchResult> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("li.b_algo").expect("selector");
    let mut out = Vec::new();
    for item in doc.select(&sel) {
        let Some(a) = item
            .select(&Selector::parse("h2 a").expect("selector"))
            .next()
        else {
            continue;
        };
        let title = text_of(a);
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        if title.is_empty() {
            continue;
        }
        // Bing wraps results in /ck/a?…&u=a1<base64-url>; decode it.
        let decoded = Url::parse(href)
            .ok()
            .and_then(|u| {
                u.query_pairs()
                    .find(|(k, _)| k == "u")
                    .map(|(_, v)| v.into_owned())
            })
            .and_then(|v| decode_bing_u(&v));
        let (url, visit_url) = match decoded {
            Some(dest) => (dest.clone(), dest),
            None => {
                let resolved = resolve(base, href).unwrap_or_else(|| href.to_string());
                (resolved.clone(), resolved)
            }
        };
        let snippet = item
            .select(&Selector::parse(".b_caption p, p").expect("selector"))
            .next()
            .map(text_of)
            .unwrap_or_default();
        out.push(SearchResult {
            title,
            url: url.clone(),
            display_url: display_from_url(&url),
            snippet,
            visit_url,
        });
    }
    out
}

/// Decode a Bing `u=a1…` parameter: strip the `a1` prefix, then
/// URL-safe base64-decode.
fn decode_bing_u(value: &str) -> Option<String> {
    let encoded = value.strip_prefix("a1")?;
    let bytes = b64_url_decode(encoded)?;
    String::from_utf8(bytes)
        .ok()
        .filter(|s| s.starts_with("http"))
}

fn b64_url_decode(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    for c in input.chars() {
        let v = match c {
            'A'..='Z' => c as u32 - 'A' as u32,
            'a'..='z' => c as u32 - 'a' as u32 + 26,
            '0'..='9' => c as u32 - '0' as u32 + 52,
            '-' => 62,
            '_' => 63,
            '=' => break,
            _ => return None,
        };
        vals.push(v);
    }
    let mut out = Vec::new();
    for chunk in vals.chunks(4) {
        let mut acc: u32 = 0;
        for (i, &v) in chunk.iter().enumerate() {
            acc |= v << (18 - 6 * i);
        }
        match chunk.len() {
            4 => out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]),
            3 => out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8]),
            2 => out.push((acc >> 16) as u8),
            _ => return None,
        }
    }
    Some(out)
}

fn parse_duckduckgo(html: &str, base: &str) -> Vec<SearchResult> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("a.result-link").expect("selector");
    let mut out = Vec::new();
    for a in doc.select(&sel) {
        let title = text_of(a);
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let url = resolve(base, href).unwrap_or_else(|| href.to_string());
        let snippet = a
            .ancestors()
            .find_map(|node| {
                let el = scraper::ElementRef::wrap(node)?;
                el.attr("class")
                    .is_some_and(|c| c.contains("result"))
                    .then(|| {
                        el.select(&Selector::parse("a.result-snippet").expect("selector"))
                            .next()
                            .map(text_of)
                            .unwrap_or_default()
                    })
            })
            .unwrap_or_default();
        if !title.is_empty() {
            out.push(SearchResult {
                title,
                url: url.clone(),
                display_url: display_from_url(&url),
                snippet,
                visit_url: url,
            });
        }
    }
    out
}

fn display_from_url(url: &str) -> String {
    Url::parse(url)
        .ok()
        .map(|u| u.host_str().unwrap_or(url).to_string())
        .unwrap_or_else(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_js_shell_detected() {
        assert!(google_is_js_shell(
            "<noscript><meta http-equiv=\"refresh\" content=\"0;url=/httpservice/retry/enablejs\"></noscript>"
        ));
        assert!(!google_is_js_shell(
            "<a href=\"https://example.com/\"><h3>Example</h3></a>"
        ));
    }

    #[test]
    fn parse_google_results() {
        let html = r#"<a href="/url?q=https%3A%2F%2Fexample.com%2Fpage&amp;sa=U"><h3>Example Page</h3></a>
        <a href="https://direct.example.org/"><h3>Direct</h3></a>
        <a href="/search?q=nav">nav</a>"#;
        let results = parse_google(html, "https://www.google.com/search");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "Example Page");
        assert_eq!(results[0].url, "https://example.com/page");
        assert_eq!(results[1].url, "https://direct.example.org/");
    }

    #[test]
    fn parse_brave_results() {
        let html = r#"<div class="snippet" data-type="web"><div class="result-content">
          <a href="/go/v1/abc" class="l1"><div class="title" title="Rust Lang">Rust Lang</div></a>
          <cite class="snippet-url">https://rust-lang.org › tools</cite>
          <div class="generic-snippet"><div class="content">The Rust programming language.</div></div>
        </div></div>"#;
        let results = parse_brave(html, "https://search.brave.com/search");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "Rust Lang");
        assert_eq!(results[0].url, "https://rust-lang.org/tools");
        assert_eq!(results[0].visit_url, "https://search.brave.com/go/v1/abc");
        assert_eq!(results[0].snippet, "The Rust programming language.");
    }

    #[test]
    fn parse_bing_results_decodes_u() {
        let html = r#"<li class="b_algo"><h2><a href="https://www.bing.com/ck/a?!&amp;p=x&amp;u=a1aHR0cHM6Ly9ydXN0LWxhbmcub3JnLw">Rust</a></h2>
        <div class="b_caption"><p>The Rust programming language.</p></div></li>"#;
        let results = parse_bing(html, "https://www.bing.com/search");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url, "https://rust-lang.org/");
        assert_eq!(results[0].snippet, "The Rust programming language.");
    }

    #[test]
    fn b64_url_decode_roundtrip() {
        assert_eq!(
            b64_url_decode("aHR0cHM6Ly9leGFtcGxlLmNvbS8").unwrap(),
            b"https://example.com/"
        );
        assert_eq!(
            decode_bing_u("a1aHR0cHM6Ly9ydXN0LWxhbmcub3JnLw").unwrap(),
            "https://rust-lang.org/"
        );
    }
}
