//! Loading a page for the rendering engine: HTML, all linked
//! stylesheets, and images — fetched with the pure-Rust HTTP client.

use crate::fetch;
use anyhow::{Context, Result};
use std::collections::HashMap;
use url::Url;

use super::css::{Stylesheet, parse_stylesheet};
use super::dom::{self, Dom, Element};

#[derive(Debug, Clone)]
pub struct LoadedPage {
    pub title: String,
    pub url: String,
    pub dom: Element,
    pub css: Stylesheet,
    /// Image URL -> raw bytes (png/jpeg/gif/webp).
    pub images: HashMap<String, Vec<u8>>,
}

pub fn load(url: &str) -> Result<LoadedPage> {
    let fetched = fetch::fetch(url).with_context(|| format!("fetching {url}"))?;
    if fetched.status >= 400 {
        anyhow::bail!("HTTP {} fetching {}", fetched.status, fetched.final_url);
    }
    let base = Url::parse(&fetched.final_url)
        .unwrap_or_else(|_| Url::parse("https://example.com/").expect("static url"));
    let (title, mut dom) = dom::parse_document(&fetched.body);
    #[cfg(feature = "js")]
    super::js::run_scripts(&mut dom, &fetched.final_url);

    // Styles: inline <style> first, then linked stylesheets.
    let mut sheet = Stylesheet::default();
    for style_text in dom::collect_style_texts(&fetched.body) {
        merge(&mut sheet, parse_stylesheet(&style_text));
    }
    for href in dom::collect_stylesheet_hrefs(&fetched.body)
        .into_iter()
        .take(12)
    {
        let Ok(resolved) = base.join(&href) else {
            continue;
        };
        // Up to five attempts, validating the response: the server
        // sometimes serves a corrupt variant with punctuation
        // stripped (no braces), which parses to zero rules. A
        // stylesheet that yields no rules is retried, not merged.
        let mut merged = false;
        for _ in 0..5 {
            let bytes = fetch::fetch_bytes(resolved.as_str())
                .ok()
                .map(|(_, b)| b)
                .or_else(|| {
                    fetch::fetch(resolved.as_str())
                        .ok()
                        .map(|f| f.body.into_bytes())
                });
            if let Some(bytes) = bytes {
                if bytes.contains(&b'{') {
                    if let Ok(text) = String::from_utf8(bytes) {
                        let parsed = parse_stylesheet(&text);
                        if !parsed.rules.is_empty() {
                            merge(&mut sheet, parsed);
                            merged = true;
                            break;
                        }
                    }
                }
            }
        }
        let _ = merged;
    }

    // Images, fetched in parallel (sequential fetches dominated
    // page load time).
    let urls: Vec<Url> = collect_image_srcs(&dom)
        .into_iter()
        .take(40)
        .filter_map(|src| base.join(&src).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .collect();
    let mut images = HashMap::new();
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for chunk in urls.chunks(8) {
            let chunk: Vec<Url> = chunk.to_vec();
            handles.push(scope.spawn(move || {
                let mut got = Vec::new();
                for u in chunk {
                    if let Ok((_, bytes)) = fetch::fetch_bytes(u.as_str()) {
                        got.push((u, bytes));
                    }
                }
                got
            }));
        }
        for h in handles {
            if let Ok(got) = h.join() {
                for (u, bytes) in got {
                    images.insert(u.into(), bytes);
                }
            }
        }
    });

    Ok(LoadedPage {
        title,
        url: fetched.final_url,
        dom,
        css: sheet,
        images,
    })
}

fn merge(dst: &mut Stylesheet, src: Stylesheet) {
    let offset = dst.rules.len();
    for mut rule in src.rules {
        rule.order += offset;
        dst.rules.push(rule);
    }
    dst.keyframes.extend(src.keyframes);
}

fn collect_image_srcs(el: &Element) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(el: &Element, out: &mut Vec<String>) {
        if el.tag == "img" {
            if let Some(src) = el.attr("src") {
                if !src.is_empty() && !src.starts_with("data:") {
                    out.push(src.to_string());
                }
            }
        }
        for child in &el.children {
            if let Dom::Element(child_el) = child {
                walk(child_el, out);
            }
        }
    }
    walk(el, &mut out);
    out
}
