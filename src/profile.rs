//! Persistent profile: history, bookmarks, and settings.
//!
//! Stored as JSON in `%APPDATA%\liqiud\profile.json` on Windows
//! (fallback: `./liqiud-profile.json`). Bookmarks can be imported
//! from Chrome, Edge, or Brave's `Bookmarks` files.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Bookmark {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub ts: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    /// Default search engine: "google", "bing", or "duckduckgo".
    pub engine: String,
    /// Page zoom factor (0.5 ..= 2.0).
    pub zoom: f32,
    pub animations: bool,
    pub load_images: bool,
    pub show_bookmarks_bar: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            engine: "google".into(),
            zoom: 1.0,
            animations: true,
            load_images: true,
            show_bookmarks_bar: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Profile {
    pub history: Vec<HistoryEntry>,
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub settings: Settings,
}

impl Profile {
    pub fn path() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata).join("liqiud").join("profile.json")
        } else {
            PathBuf::from("liqiud-profile.json")
        }
    }

    pub fn load() -> Profile {
        let path = Self::path();
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(profile) = serde_json::from_str(&text) {
                return profile;
            }
        }
        Profile::default()
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(&path, text);
        }
    }

    pub fn add_history(&mut self, url: String, title: String) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.history.push(HistoryEntry { url, title, ts });
        // Keep the most recent 500 entries.
        if self.history.len() > 500 {
            self.history.drain(..self.history.len() - 500);
        }
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    /// Add or remove a bookmark; returns true if now bookmarked.
    pub fn toggle_bookmark(&mut self, name: String, url: String) -> bool {
        if let Some(pos) = self.bookmarks.iter().position(|b| b.url == url) {
            self.bookmarks.remove(pos);
            false
        } else {
            self.bookmarks.push(Bookmark { name, url });
            true
        }
    }

    /// Import bookmarks from Chrome, Edge, and Brave profile files.
    /// Returns the number of new bookmarks added.
    pub fn import_browser_bookmarks(&mut self) -> usize {
        let mut added = 0;
        for path in candidate_bookmark_files() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                let found = parse_chromium_bookmarks(&text);
                for b in found {
                    if !self.is_bookmarked(&b.url) {
                        self.bookmarks.push(b);
                        added += 1;
                    }
                }
            }
        }
        added
    }
}

fn candidate_bookmark_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        for base in [
            "Google\\Chrome\\User Data",
            "Microsoft\\Edge\\User Data",
            "BraveSoftware\\Brave-Browser\\User Data",
        ] {
            let root = PathBuf::from(&local).join(base);
            if let Ok(entries) = std::fs::read_dir(&root) {
                for entry in entries.flatten() {
                    let candidate = entry.path().join("Bookmarks");
                    if candidate.is_file() {
                        out.push(candidate);
                    }
                }
            }
        }
    }
    out
}

/// Walk a Chromium `Bookmarks` JSON tree and collect URL nodes.
fn parse_chromium_bookmarks(text: &str) -> Vec<Bookmark> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk_json(&value, &mut out);
    out
}

fn walk_json(value: &serde_json::Value, out: &mut Vec<Bookmark>) {
    match value {
        serde_json::Value::Object(map) => {
            if let (Some(serde_json::Value::String(url)), Some(serde_json::Value::String(name))) =
                (map.get("url"), map.get("name"))
            {
                if !url.is_empty() && url.starts_with("http") {
                    out.push(Bookmark {
                        name: name.clone(),
                        url: url.clone(),
                    });
                }
            }
            for child in map.values() {
                walk_json(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                walk_json(item, out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut p = Profile::default();
        p.add_history("https://example.com".into(), "Example".into());
        p.toggle_bookmark("Example".into(), "https://example.com".into());
        let text = serde_json::to_string(&p).unwrap();
        let back: Profile = serde_json::from_str(&text).unwrap();
        assert_eq!(back.history.len(), 1);
        assert_eq!(back.bookmarks.len(), 1);
        assert!(back.is_bookmarked("https://example.com"));
    }

    #[test]
    fn imports_chromium_bookmarks() {
        let json = r#"{"roots":{"bookmark_bar":{"children":[
            {"name":"Example","url":"https://example.com"},
            {"name":"Folder","children":[{"name":"Rust","url":"https://www.rust-lang.org"}]}
        ]}}}"#;
        let found = parse_chromium_bookmarks(json);
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|b| b.url == "https://www.rust-lang.org"));
    }
}
