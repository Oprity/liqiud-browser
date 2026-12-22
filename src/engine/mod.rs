//! Liqiud's pure-Rust rendering engine.
//!
//! Pipeline: fetch HTML + CSS + images (no browser, no Chromium)
//! → parse DOM → parse CSS → compute styles → lay out boxes →
//! paint with egui. CSS animations are evaluated at paint time.
//! JavaScript is *not* executed — pages are rendered from their
//! static HTML/CSS, which covers layout, styling, images and
//! CSS-driven motion.

pub mod css;
pub mod dom;
pub mod layout;
pub mod page;
#[cfg(feature = "js")]
pub mod js;
pub mod style;

pub use css::{Stylesheet, parse_stylesheet};
pub use dom::parse_document;
pub use layout::{Layout, TextMeasurer, layout_document};
pub use page::{LoadedPage, load};
pub use style::compute_styles;
