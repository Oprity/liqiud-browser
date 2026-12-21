//! Turning what a user types into the address bar into either a URL
//! or a search query.
//!
//! Rules:
//! * `https://…`, `http://…`, `about:…` and other `scheme://…` values
//!   are used as-is.
//! * `www.example.com`, `example.com`, `example.com/path`,
//!   `localhost:3000` and `127.0.0.1:8080` get `https://` prepended.
//! * `google: <query>`, `g: <query>`, `search: <query>` force a Google
//!   search; `brave:`, `bing:` and `ddg:`/`duckduckgo:` force those.
//! * Anything else (words, spaces, a single word with no dot) is a
//!   search query for the default engine (Google).

use serde::Serialize;
use url::Url;

/// A search engine Liqiud knows how to build a search URL for, and
/// (for all but Google in practice) to parse results from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum Engine {
    #[default]
    Google,
    Brave,
    Bing,
    DuckDuckGo,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Engine::Google => "google",
            Engine::Brave => "brave",
            Engine::Bing => "bing",
            Engine::DuckDuckGo => "duckduckgo",
        }
    }

    pub fn parse(s: &str) -> Option<Engine> {
        match s.trim().to_ascii_lowercase().as_str() {
            "google" | "g" => Some(Engine::Google),
            "brave" => Some(Engine::Brave),
            "bing" => Some(Engine::Bing),
            "duckduckgo" | "ddg" => Some(Engine::DuckDuckGo),
            _ => None,
        }
    }

    /// Build the search URL a browser would navigate to.
    pub fn search_url(self, query: &str) -> String {
        let mut url = match self {
            Engine::Google => Url::parse("https://www.google.com/search").expect("valid"),
            Engine::Brave => Url::parse("https://search.brave.com/search").expect("valid"),
            Engine::Bing => Url::parse("https://www.bing.com/search").expect("valid"),
            Engine::DuckDuckGo => Url::parse("https://lite.duckduckgo.com/lite/").expect("valid"),
        };
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("q", query);
            match self {
                Engine::Google => {
                    pairs.append_pair("num", "10");
                    pairs.append_pair("hl", "en");
                }
                Engine::Brave => {
                    pairs.append_pair("source", "web");
                }
                Engine::DuckDuckGo | Engine::Bing => {}
            }
        }
        url.into()
    }
}

/// What an address-bar input resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// Final URL to fetch.
    pub url: String,
    /// `true` when the input was a search query.
    pub is_search: bool,
    /// The query, when `is_search`.
    pub query: Option<String>,
    /// Engine used (only meaningful for searches).
    pub engine: Engine,
}

impl Resolved {
    fn url(url: String) -> Self {
        Resolved {
            url,
            is_search: false,
            query: None,
            engine: Engine::Google,
        }
    }
    fn search(engine: Engine, query: String) -> Self {
        let url = engine.search_url(&query);
        Resolved {
            url,
            is_search: true,
            query: Some(query),
            engine,
        }
    }
}

/// Resolve address-bar input. `default_engine` is used for bare queries.
pub fn resolve(input: &str, default_engine: Engine) -> Option<Resolved> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }

    // Explicit engine prefix: `google: rust`, `bing: rust`, …
    if let Some((prefix, rest)) = input.split_once(':')
        && let Some(engine) = Engine::parse(prefix)
        && !rest.trim().is_empty()
    {
        return Some(Resolved::search(engine, rest.trim().to_string()));
    }

    // Already a URL: scheme://… or about:… / mailto:… style.
    if has_scheme(input) {
        return Some(Resolved::url(input.to_string()));
    }

    // `www.example.com` shorthand.
    if input.to_ascii_lowercase().starts_with("www.") {
        return Some(Resolved::url(format!("https://{input}")));
    }

    // A URL with a host? `example.com`, `example.com/path`,
    // `localhost:3000`, `127.0.0.1:8080`, `example.com:443/x`.
    if looks_like_host(input) {
        return Some(Resolved::url(format!("https://{input}")));
    }

    // Everything else — words, spaces, single words — is a search.
    Some(Resolved::search(default_engine, input.to_string()))
}

/// `scheme://…` or a bare `about:`-style scheme without slashes.
fn has_scheme(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once(':') else {
        return false;
    };
    let valid = !scheme.is_empty()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        && scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic());
    valid
        && (rest.starts_with("//")
            || matches!(
                scheme.to_ascii_lowercase().as_str(),
                "about" | "mailto" | "file"
            ))
}

/// Does the part before `/`, `?` or `#` look like a host?
fn looks_like_host(input: &str) -> bool {
    if input.contains(char::is_whitespace) {
        return false;
    }
    let host = input.split(['/', '?', '#']).next().unwrap_or(input);
    // Strip an optional port.
    let host = host.rsplit_once(':').map_or(host, |(h, port)| {
        if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
            h
        } else {
            host
        }
    });
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    // Dotted-quad IPv4.
    if host.split('.').count() == 4
        && host
            .split('.')
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        return true;
    }
    // `name.tld` where the TLD is at least two letters.
    match host.rsplit_once('.') {
        Some((name, tld)) => {
            !name.is_empty()
                && !name.contains("..")
                && tld.len() >= 2
                && tld.chars().all(|c| c.is_ascii_alphabetic())
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url_of(input: &str) -> String {
        resolve(input, Engine::Google).unwrap().url
    }

    #[test]
    fn explicit_urls_pass_through() {
        assert_eq!(url_of("https://example.com/foo"), "https://example.com/foo");
        assert_eq!(url_of("http://example.com"), "http://example.com");
        assert_eq!(url_of("about:blank"), "about:blank");
    }

    #[test]
    fn bare_domains_get_https() {
        assert_eq!(url_of("example.com"), "https://example.com");
        assert_eq!(
            url_of("www.example.com/a?b=1"),
            "https://www.example.com/a?b=1"
        );
        assert_eq!(url_of("localhost:3000"), "https://localhost:3000");
        assert_eq!(url_of("127.0.0.1:8080/x"), "https://127.0.0.1:8080/x");
        assert_eq!(
            url_of("rust-lang.org/tools/install/"),
            "https://rust-lang.org/tools/install/"
        );
    }

    #[test]
    fn words_are_google_searches() {
        let r = resolve("rust web browser", Engine::Google).unwrap();
        assert!(r.is_search);
        assert_eq!(r.query.as_deref(), Some("rust web browser"));
        assert_eq!(
            r.url,
            "https://www.google.com/search?q=rust+web+browser&num=10&hl=en"
        );

        let r = resolve("servo", Engine::Google).unwrap();
        assert!(r.is_search);
        assert_eq!(r.query.as_deref(), Some("servo"));
    }

    #[test]
    fn engine_prefixes() {
        let r = resolve("bing: rust browser", Engine::Google).unwrap();
        assert_eq!(r.engine, Engine::Bing);
        assert_eq!(r.url, "https://www.bing.com/search?q=rust+browser");
        let r = resolve("google: hello world", Engine::Bing).unwrap();
        assert_eq!(r.engine, Engine::Google);
        assert!(
            r.url
                .starts_with("https://www.google.com/search?q=hello+world")
        );
    }

    #[test]
    fn empty_input_is_none() {
        assert!(resolve("   ", Engine::Google).is_none());
    }
}
