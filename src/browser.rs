//! Navigation history with an in-memory page cache.
//!
//! `Browser` is the state behind both the CLI REPL and the GUI:
//! it remembers visited pages, supports back/forward/reload, and
//! caches extracted pages by final URL so revisits are instant.

use crate::addr::{Engine, Resolved, resolve};
use crate::fetch;
use crate::html::{Page, extract_page};
use anyhow::{Result, bail};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
}

#[derive(Debug, Default)]
pub struct Browser {
    history: Vec<HistoryEntry>,
    index: Option<usize>,
    cache: HashMap<String, Page>,
}

impl Browser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current_url(&self) -> Option<&str> {
        self.index
            .and_then(|i| self.history.get(i))
            .map(|e| e.url.as_str())
    }

    pub fn current(&self) -> Option<&HistoryEntry> {
        self.index.and_then(|i| self.history.get(i))
    }

    pub fn history(&self) -> &[HistoryEntry] {
        &self.history
    }

    pub fn can_go_back(&self) -> bool {
        self.index.is_some_and(|i| i > 0)
    }

    pub fn can_go_forward(&self) -> bool {
        self.index.is_some_and(|i| i + 1 < self.history.len())
    }

    /// Fetch and extract a URL, pushing it onto history.
    pub fn visit(&mut self, url: &str) -> Result<Page> {
        if let Some(cached) = self.cache.get(url).cloned() {
            self.push(cached.url.clone(), cached.title.clone());
            return Ok(cached);
        }
        let fetched = fetch::fetch(url)?;
        if fetched.status >= 400 {
            bail!("HTTP {} fetching {}", fetched.status, fetched.final_url);
        }
        let page = if fetched.is_html {
            extract_page(&fetched.body, &fetched.final_url)
        } else {
            Page {
                title: fetched.final_url.clone(),
                url: fetched.final_url.clone(),
                blocks: vec![crate::html::Block::Paragraph(fetched.body.clone())],
                links: Vec::new(),
                images: Vec::new(),
            }
        };
        self.push(page.url.clone(), page.title.clone());
        self.cache.insert(page.url.clone(), page.clone());
        Ok(page)
    }

    /// Resolve address-bar input (URL or search) and visit it.
    /// Search inputs visit the engine's search-results URL; the
    /// structured results are available via [`crate::search`].
    pub fn visit_input(&mut self, input: &str, engine: Engine) -> Result<(Resolved, Page)> {
        let resolved = resolve(input, engine).ok_or_else(|| anyhow::anyhow!("empty address"))?;
        let page = self.visit(&resolved.url)?;
        Ok((resolved, page))
    }

    fn push(&mut self, url: String, title: String) {
        // Drop any forward entries, like a real browser.
        if let Some(i) = self.index {
            self.history.truncate(i + 1);
        }
        self.history.push(HistoryEntry { url, title });
        self.index = Some(self.history.len() - 1);
    }

    /// Move one step back. Returns the cached page, or `None` if
    /// there is no earlier entry.
    pub fn back(&mut self) -> Option<Page> {
        if !self.can_go_back() {
            return None;
        }
        self.index = Some(self.index.unwrap() - 1);
        self.history
            .get(self.index.unwrap())
            .and_then(|e| self.cache.get(&e.url).cloned())
    }

    /// Move one step forward.
    pub fn forward(&mut self) -> Option<Page> {
        if !self.can_go_forward() {
            return None;
        }
        self.index = Some(self.index.unwrap() + 1);
        self.history
            .get(self.index.unwrap())
            .and_then(|e| self.cache.get(&e.url).cloned())
    }

    /// Re-fetch the current page, bypassing the cache.
    pub fn reload(&mut self) -> Result<Page> {
        let url = self.current_url().map(str::to_string);
        let Some(url) = url else {
            bail!("nothing to reload")
        };
        self.cache.remove(&url);
        self.visit(&url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_push_and_back_forward() {
        let mut b = Browser::new();
        b.push("https://a.example/".into(), "A".into());
        b.push("https://b.example/".into(), "B".into());
        b.push("https://c.example/".into(), "C".into());
        assert_eq!(b.current_url(), Some("https://c.example/"));
        assert!(b.can_go_back() && !b.can_go_forward());

        // Seed the cache so back()/forward() can return pages.
        for (url, title) in [
            ("https://a.example/", "A"),
            ("https://b.example/", "B"),
            ("https://c.example/", "C"),
        ] {
            b.cache.insert(
                url.into(),
                Page {
                    title: title.into(),
                    url: url.into(),
                    blocks: vec![],
                    links: vec![],
                    images: vec![],
                },
            );
        }
        assert_eq!(b.back().unwrap().url, "https://b.example/");
        assert_eq!(b.back().unwrap().url, "https://a.example/");
        assert!(!b.can_go_back());
        assert_eq!(b.forward().unwrap().url, "https://b.example/");
        assert_eq!(b.forward().unwrap().url, "https://c.example/");
        assert!(!b.can_go_forward());
    }

    #[test]
    fn push_truncates_forward_history() {
        let mut b = Browser::new();
        b.push("https://a.example/".into(), "A".into());
        b.push("https://b.example/".into(), "B".into());
        b.index = Some(0);
        b.push("https://c.example/".into(), "C".into());
        assert_eq!(b.history().len(), 2);
        assert_eq!(b.current_url(), Some("https://c.example/"));
    }
}
