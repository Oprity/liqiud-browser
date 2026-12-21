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
    let (title, dom) = dom::parse_document(&fetched.body);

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
        // Up to three attempts: a transient failure must not lose
        // the stylesheet (a missing stylesheet = an unstyled page).
        let mut bytes = None;
        for _ in 0..3 {
            if let Ok((_, b)) = fetch::fetch_bytes(resolved.as_str()) {
                bytes = Some(b);
                break;
            }
        }
        let bytes = bytes.or_else(|| fetch::fetch(resolved.as_str()).ok().map(|f| f.body.into_bytes()));
        if let Some(bytes) = bytes {
            if let Ok(text) = String::from_utf8(bytes) {
                merge(&mut sheet, parse_stylesheet(&text));
            }
        }
    }

    // Images.
    let mut images = HashMap::new();
    let mut count = 0;
    for src in collect_image_srcs(&dom) {
        if count >= 40 {
            break;
        }
        let Ok(resolved) = base.join(&src) else {
            continue;
        };
        if !matches!(resolved.scheme(), "http" | "https") {
            continue;
        }
        if let Ok((_, bytes)) = fetch::fetch_bytes(resolved.as_str()) {
            images.insert(resolved.into(), bytes);
            count += 1;
        }
    }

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
