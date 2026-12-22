//! Liqiud — a small web browser written entirely in Rust.
//!
//! No JavaScript engine: pages are fetched over HTTPS and rendered as
//! readable text (headings, paragraphs, lists, tables, links, images).
//! Search defaults to Google; when Google serves only its JavaScript
//! shell (or a bot-check page) to a plain HTTP client, the search
//! reader falls back to Brave and then Bing, which serve parseable HTML.

pub mod addr;
pub mod browser;
pub mod engine;
pub mod fetch;
pub mod html;
pub mod profile;
pub mod search;

pub use addr::{Engine, Resolved, resolve};
pub use browser::Browser;
pub use engine::{Layout, LoadedPage, TextMeasurer, load as load_page};
pub use fetch::{FetchedPage, fetch};
pub use html::{Block, Image, Link, Page, extract_page};
pub use search::{SearchOutcome, SearchResult, search};
