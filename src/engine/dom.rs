//! A minimal DOM built from parsed HTML (html5ever via scraper).
//! Pure Rust, no browser engine. The tree is what the CSS engine
//! matches against and what layout turns into boxes.

use ego_tree::NodeRef;
use scraper::{ElementRef, Html, Selector, node::Node};

#[derive(Debug, Clone, PartialEq)]
pub enum Dom {
    Element(Element),
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Dom>,
    /// Full `<svg>...</svg>` markup for inline SVG elements.
    pub svg_source: Option<String>,
}

impl Element {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn id(&self) -> Option<&str> {
        self.attr("id")
    }

    pub fn classes(&self) -> Vec<&str> {
        self.attr("class")
            .map(|c| c.split_whitespace().collect())
            .unwrap_or_default()
    }

    pub fn text_content(&self) -> String {
        let mut out = String::new();
        fn collect(node: &Dom, out: &mut String) {
            match node {
                Dom::Text(t) => out.push_str(t),
                Dom::Element(el) => {
                    for child in &el.children {
                        collect(child, out);
                    }
                }
            }
        }
        for child in &self.children {
            collect(child, &mut out);
        }
        out
    }
}

/// Build a DOM from raw HTML. Returns the `<body>` element (or the
/// document root if there is no body). `<head>` content is dropped
/// except for the title, which is returned separately.
pub fn parse_document(html: &str) -> (String, Element) {
    let doc = Html::parse_document(html);
    let title = doc
        .select(&Selector::parse("title").expect("selector"))
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .unwrap_or_default();

    let root: NodeRef<'_, Node> = Selector::parse("body")
        .ok()
        .and_then(|sel| doc.select(&sel).next())
        .map(|el| *el)
        .unwrap_or_else(|| *doc.root_element());
    (title, node_to_element(root))
}

fn node_to_element(node: NodeRef<'_, Node>) -> Element {
    let el = node.value().as_element().expect("element node");
    let tag = el.name().to_ascii_lowercase();
    // Script/style/template contents are kept in the DOM (the JS
    // engine reads <script> text) but are never rendered; layout
    // skips these elements entirely.
    let _ = &tag;
    let svg_source = if tag == "svg" {
        let attrs: Vec<String> = el
            .attrs()
            .map(|(k, v)| format!(r#" {k}="{v}""#))
            .collect();
        Some(format!(
            "<svg{}>{}</svg>",
            attrs.join(""),
            ElementRef::wrap(node).map_or_default(|r| r.inner_html())
        ))
    } else {
        None
    };
    Element {
        tag,
        attrs: el
            .attrs()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        svg_source,
        children: node
            .children()
            .map(|child| match child.value() {
                Node::Text(text) => Dom::Text(text.text.as_ref().to_string()),
                Node::Element(_) => Dom::Element(node_to_element(child)),
                _ => Dom::Text(String::new()),
            })
            .filter(|n| !matches!(n, Dom::Text(t) if t.trim().is_empty()))
            .collect(),
    }
}

/// Parse an HTML fragment into a list of DOM nodes.
pub fn parse_fragment(html: &str) -> Vec<Dom> {
    let doc = Html::parse_document(&format!("<div>{html}</div>"));
    let root = doc.root_element();
    root.children()
        .map(|child| match child.value() {
            Node::Text(text) => Dom::Text(text.text.as_ref().to_string()),
            Node::Element(_) => Dom::Element(node_to_element(child)),
            _ => Dom::Text(String::new()),
        })
        .filter(|n| !matches!(n, Dom::Text(t) if t.trim().is_empty()))
        .collect()
}

/// Collect the contents of all `<style>` elements, in document order.
pub fn collect_style_texts(html: &str) -> Vec<String> {
    let doc = Html::parse_document(html);
    doc.select(&Selector::parse("style").expect("selector"))
        .map(|el| el.text().collect::<String>())
        .filter(|t| !t.trim().is_empty())
        .collect()
}

/// Collect stylesheet `<link>` hrefs, in document order.
pub fn collect_stylesheet_hrefs(html: &str) -> Vec<String> {
    let doc = Html::parse_document(html);
    doc.select(&Selector::parse("link[rel~=\"stylesheet\"]").expect("selector"))
        .filter_map(|el| el.value().attr("href").map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_body_and_attrs() {
        let (title, root) = parse_document(
            "<html><head><title>Hi</title></head><body><div id=\"a\" class=\"x y\">Hello <b>world</b></div></body></html>",
        );
        assert_eq!(title, "Hi");
        assert_eq!(root.tag, "body");
        let div = match &root.children[0] {
            Dom::Element(e) => e,
            _ => panic!("div"),
        };
        assert_eq!(div.id(), Some("a"));
        assert_eq!(div.classes(), vec!["x", "y"]);
        assert_eq!(div.text_content(), "Hello world");
    }

    #[test]
    fn collects_styles() {
        let html = "<style>p { color: red; }</style><style>.a { margin: 0; }</style>";
        assert_eq!(collect_style_texts(html).len(), 2);
        let links = collect_stylesheet_hrefs(
            "<link rel=\"stylesheet\" href=\"/a.css\"><link rel=\"icon\" href=\"/f.ico\">",
        );
        assert_eq!(links, vec!["/a.css"]);
    }
}
