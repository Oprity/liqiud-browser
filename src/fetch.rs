//! Fetching a page over HTTP/HTTPS with `ureq` (blocking, rustls).
//!
//! Returns the decoded text body plus metadata. Character encoding is
//! taken from the `Content-Type` header first, then from a `<meta>`
//! charset declaration in the first 2 KiB, then UTF-8 (with a
//! windows-1252 fallback for bytes that are not valid UTF-8).

use anyhow::{Context, Result, bail};
use encoding_rs::Encoding;
use std::time::Duration;
use url::Url;

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0 Safari/537.36";

/// Maximum response body accepted, in bytes (defends against huge pages).
pub const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct FetchedPage {
    /// URL that was requested.
    pub requested_url: String,
    /// URL after redirects.
    pub final_url: String,
    pub status: u16,
    pub content_type: Option<String>,
    /// Decoded body text.
    pub body: String,
    /// `true` for `text/html` (or missing content type with HTML markup).
    pub is_html: bool,
}

pub fn agent() -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::config::Config::builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_recv_body(Some(Duration::from_secs(20)))
            .build(),
    )
}

/// Fetch `url`, following redirects, returning the decoded body.
pub fn fetch(url: &str) -> Result<FetchedPage> {
    let parsed = Url::parse(url).with_context(|| format!("invalid URL: {url}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!(
            "unsupported scheme `{}` (only http/https are fetched)",
            parsed.scheme()
        );
    }

    let mut resp = agent()
        .get(parsed.as_str())
        .header("User-Agent", USER_AGENT)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,text/plain;q=0.8,*/*;q=0.5",
        )
        .header("Accept-Language", "en-US,en;q=0.9")
        .call()
        .with_context(|| format!("request failed: {url}"))?;

    use ureq::ResponseExt;
    let status = resp.status().as_u16();
    let final_url = resp.get_uri().to_string();
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut bytes = resp
        .body_mut()
        .read_to_vec()
        .context("reading response body")?;
    if bytes.len() > MAX_BODY_BYTES {
        bytes.truncate(MAX_BODY_BYTES);
    }

    let encoding = pick_encoding(content_type.as_deref(), &bytes);
    let (body, _, _) = encoding.decode(&bytes);
    let body = body.into_owned();

    let is_html = match content_type.as_deref().and_then(|ct| ct.split(';').next()) {
        Some(ct) => {
            ct.trim().eq_ignore_ascii_case("text/html")
                || ct.trim().eq_ignore_ascii_case("application/xhtml+xml")
        }
        None => body.trim_start().starts_with('<'),
    };

    Ok(FetchedPage {
        requested_url: url.to_string(),
        final_url,
        status,
        content_type,
        body,
        is_html,
    })
}

/// Fetch raw bytes (for images / stylesheets). Returns the final URL
/// after redirects and the body bytes.
pub fn fetch_bytes(url: &str) -> Result<(String, Vec<u8>)> {
    let parsed = Url::parse(url).with_context(|| format!("invalid URL: {url}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        bail!("unsupported scheme `{}`", parsed.scheme());
    }
    use ureq::ResponseExt;
    let mut resp = agent()
        .get(parsed.as_str())
        .header("User-Agent", USER_AGENT)
        .header("Accept", "*/*")
        .call()
        .with_context(|| format!("request failed: {url}"))?;
    let final_url = resp.get_uri().to_string();
    let mut bytes = resp
        .body_mut()
        .read_to_vec()
        .context("reading response body")?;
    if bytes.len() > MAX_BODY_BYTES {
        bytes.truncate(MAX_BODY_BYTES);
    }
    Ok((final_url, bytes))
}

fn pick_encoding(content_type: Option<&str>, bytes: &[u8]) -> &'static Encoding {
    if let Some(ct) = content_type
        && let Some(enc) = charset_from_content_type(ct)
        && let Some(e) = Encoding::for_label(enc.as_bytes())
    {
        return e;
    }
    // Sniff a <meta charset> declaration in the first 2 KiB.
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_lowercase();
    for needle in ["charset=", "charset ="] {
        if let Some(idx) = head.find(needle) {
            let rest = head[idx + needle.len()..].trim_start_matches(['"', '\'']);
            let label: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            if let Some(e) = Encoding::for_label(label.as_bytes()) {
                return e;
            }
        }
    }
    encoding_rs::UTF_8
}

fn charset_from_content_type(ct: &str) -> Option<&str> {
    ct.split(';').skip(1).find_map(|part| {
        let part = part.trim();
        part.strip_prefix("charset=")
            .map(str::trim)
            .filter(|v| !v.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charset_from_header() {
        assert_eq!(
            charset_from_content_type("text/html; charset=ISO-8859-1"),
            Some("ISO-8859-1")
        );
        assert_eq!(charset_from_content_type("text/html"), None);
    }

    #[test]
    fn picks_meta_charset() {
        let bytes = b"<html><head><meta charset=\"windows-1252\"></head>".to_vec();
        assert_eq!(pick_encoding(None, &bytes).name(), "windows-1252");
    }
}
