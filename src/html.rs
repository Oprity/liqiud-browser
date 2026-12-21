//! Turning raw HTML into a readable `Page`.
//!
//! The extractor prefers `<main>` / `<article>` (the part a reader
//! actually wants) and falls back to `<body>`. Script, style, nav
//! chrome and other non-content elements are dropped. The result is a
//! list of [`Block`]s plus every link and image found, resolved
//! against the page URL — enough to render a page in a terminal or a
//! simple GUI without a layout engine.

use ego_tree::NodeRef;
use scraper::{
    ElementRef, Html, Selector,
    node::{Element, Node},
};
use serde::Serialize;
use url::Url;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Block {
    Heading(u8, String),
    Paragraph(String),
    ListItem(String),
    Quote(String),
    Code(String),
    Table(Vec<Vec<String>>),
    Divider,
    Image(String /* alt */, String /* src */),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    pub text: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Image {
    pub alt: String,
    pub src: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub title: String,
    /// URL after redirects.
    pub url: String,
    pub blocks: Vec<Block>,
    pub links: Vec<Link>,
    pub images: Vec<Image>,
}

impl Page {
    /// All blocks as plain text, one per line (headings, paragraphs,
    /// list items, quotes, tables, images).
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        if !self.title.is_empty() {
            out.push_str(&self.title);
            out.push_str("\n\n");
        }
        for block in &self.blocks {
            match block {
                Block::Heading(level, text) => {
                    out.push_str(&"#".repeat(*level as usize));
                    out.push(' ');
                    out.push_str(text);
                    out.push('\n');
                }
                Block::Paragraph(text) => {
                    out.push_str(text);
                    out.push_str("\n\n");
                }
                Block::ListItem(text) => {
                    out.push_str("• ");
                    out.push_str(text);
                    out.push('\n');
                }
                Block::Quote(text) => {
                    out.push_str("> ");
                    out.push_str(text);
                    out.push_str("\n\n");
                }
                Block::Code(text) => {
                    out.push_str(text);
                    out.push_str("\n\n");
                }
                Block::Table(rows) => {
                    for row in rows {
                        out.push_str(&row.join(" | "));
                        out.push('\n');
                    }
                    out.push('\n');
                }
                Block::Divider => out.push_str("---\n\n"),
                Block::Image(alt, src) => {
                    out.push_str("[image");
                    if !alt.is_empty() {
                        out.push_str(": ");
                        out.push_str(alt);
                    }
                    out.push_str("] ");
                    out.push_str(src);
                    out.push('\n');
                }
            }
        }
        out.trim_end().to_string()
    }

    /// Markdown rendering, with links collected as a reference list.
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        if !self.title.is_empty() {
            out.push_str("# ");
            out.push_str(&self.title);
            out.push_str("\n\n");
        }
        for block in &self.blocks {
            match block {
                Block::Heading(level, text) => {
                    out.push_str(&"#".repeat(*level as usize));
                    out.push(' ');
                    out.push_str(text);
                    out.push_str("\n\n");
                }
                Block::Paragraph(text) => {
                    out.push_str(text);
                    out.push_str("\n\n");
                }
                Block::ListItem(text) => {
                    out.push_str("- ");
                    out.push_str(text);
                    out.push('\n');
                }
                Block::Quote(text) => {
                    out.push_str("> ");
                    out.push_str(text);
                    out.push_str("\n\n");
                }
                Block::Code(text) => {
                    out.push_str("```\n");
                    out.push_str(text);
                    out.push_str("\n```\n\n");
                }
                Block::Table(rows) => {
                    if let Some(first) = rows.first() {
                        out.push_str("| ");
                        out.push_str(&first.join(" | "));
                        out.push_str(" |\n|");
                        for _ in first {
                            out.push_str(" --- |");
                        }
                        out.push('\n');
                        for row in &rows[1..] {
                            out.push_str("| ");
                            out.push_str(&row.join(" | "));
                            out.push_str(" |\n");
                        }
                        out.push('\n');
                    }
                }
                Block::Divider => out.push_str("---\n\n"),
                Block::Image(alt, src) => {
                    out.push_str(&format!("![{alt}]({src})\n\n"));
                }
            }
        }
        if !self.links.is_empty() {
            out.push_str("## Links\n\n");
            for (i, link) in self.links.iter().enumerate() {
                out.push_str(&format!("{}. [{}]({})\n", i + 1, link.text, link.url));
            }
        }
        out.trim_end().to_string()
    }
}

const SKIP: &[&str] = &[
    "script", "style", "noscript", "template", "head", "svg", "iframe", "form", "input", "select",
    "textarea", "button", "map", "object", "embed",
];

const BLOCK_CONTAINERS: &[&str] = &[
    "div",
    "section",
    "article",
    "main",
    "body",
    "header",
    "footer",
    "nav",
    "aside",
    "ul",
    "ol",
    "dl",
    "fieldset",
    "figure",
    "figcaption",
];

struct Ctx<'a> {
    base: &'a Url,
    blocks: Vec<Block>,
    links: Vec<Link>,
    images: Vec<Image>,
    /// Current inline text buffer (a paragraph being built).
    buf: String,
}

impl Ctx<'_> {
    fn flush(&mut self) {
        let text = collapse(&self.buf);
        self.buf.clear();
        if !text.is_empty() {
            self.blocks.push(Block::Paragraph(text));
        }
    }

    fn record_link(&mut self, href: &str, text: &str) {
        if let Ok(url) = self.base.join(href) {
            let url: String = url.into();
            if !self.links.iter().any(|l| l.url == url) {
                self.links.push(Link {
                    text: collapse(text),
                    url,
                });
            }
        }
    }

    fn record_image(&mut self, src: &str, alt: &str) {
        if let Ok(url) = self.base.join(src) {
            let url: String = url.into();
            if !self.images.iter().any(|i| i.src == url) {
                self.images.push(Image {
                    alt: collapse(alt),
                    src: url.clone(),
                });
            }
            self.blocks.push(Block::Image(collapse(alt), url));
        }
    }
}

/// Extract a readable page from raw HTML fetched from `url`.
pub fn extract_page(html: &str, url: &str) -> Page {
    let base =
        Url::parse(url).unwrap_or_else(|_| Url::parse("https://example.com/").expect("static url"));
    let doc = Html::parse_document(html);

    let title = doc
        .select(&Selector::parse("title").expect("selector"))
        .next()
        .map(|el| collapse(&el.text().collect::<String>()))
        .unwrap_or_default();

    // Prefer the main content region; fall back to the whole body.
    let root = pick_root(&doc).unwrap_or_else(|| doc.root_element());
    let mut ctx = Ctx {
        base: &base,
        blocks: Vec::new(),
        links: Vec::new(),
        images: Vec::new(),
        buf: String::new(),
    };
    for child in root.children() {
        walk(child, &mut ctx);
    }
    ctx.flush();

    Page {
        title,
        url: url.to_string(),
        blocks: ctx.blocks,
        links: ctx.links,
        images: ctx.images,
    }
}

fn pick_root(doc: &Html) -> Option<ElementRef<'_>> {
    for tag in ["main", "article"] {
        let sel = Selector::parse(tag).expect("selector");
        for el in doc.select(&sel) {
            if el.text().collect::<String>().trim().len() > 40 {
                return Some(el);
            }
        }
    }
    Selector::parse("body")
        .ok()
        .and_then(|sel| doc.select(&sel).next())
}

fn walk(node: NodeRef<'_, Node>, ctx: &mut Ctx) {
    match node.value() {
        Node::Text(text) => ctx
            .buf
            .push_str(&text.text.replace(['\n', '\t', '\r'], " ")),
        Node::Element(el) => walk_element(node, el, ctx),
        _ => {}
    }
}

fn walk_element(node: NodeRef<'_, Node>, el: &Element, ctx: &mut Ctx) {
    let name = el.name();
    if SKIP.contains(&name) || is_hidden(el) {
        return;
    }
    match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            ctx.flush();
            let level = name[1..].parse::<u8>().unwrap_or(1);
            let text = collect_inline(node, ctx);
            if !text.is_empty() {
                ctx.blocks.push(Block::Heading(level, text));
            }
        }
        "p" => {
            ctx.flush();
            let text = collect_inline(node, ctx);
            if !text.is_empty() {
                ctx.blocks.push(Block::Paragraph(text));
            }
        }
        "li" => {
            ctx.flush();
            let text = collect_inline(node, ctx);
            if !text.is_empty() {
                ctx.blocks.push(Block::ListItem(text));
            }
        }
        "blockquote" => {
            ctx.flush();
            let text = collect_inline(node, ctx);
            if !text.is_empty() {
                ctx.blocks.push(Block::Quote(text));
            }
        }
        "pre" => {
            ctx.flush();
            let text = raw_text(node);
            if !text.trim().is_empty() {
                ctx.blocks.push(Block::Code(text.trim().to_string()));
            }
        }
        "table" => {
            ctx.flush();
            if let Some(rows) = extract_table(node, ctx) {
                ctx.blocks.push(Block::Table(rows));
            }
        }
        "hr" => {
            ctx.flush();
            ctx.blocks.push(Block::Divider);
        }
        "img" => {
            let src = el.attr("src").unwrap_or("");
            if !src.is_empty() {
                ctx.record_image(src, el.attr("alt").unwrap_or(""));
            }
        }
        "a" => {
            // collect_inline records the link and returns its text.
            let text = collect_inline(node, ctx);
            ctx.buf.push_str(&text);
        }
        "br" => ctx.buf.push(' '),
        _ if BLOCK_CONTAINERS.contains(&name) => {
            for child in node.children() {
                walk(child, ctx);
            }
            ctx.flush();
        }
        _ => {
            // Inline element (span, strong, em, code, b, i, …): flow text.
            for child in node.children() {
                walk(child, ctx);
            }
        }
    }
}

fn is_hidden(el: &Element) -> bool {
    if el.attr("hidden").is_some() {
        return true;
    }
    el.attr("style").is_some_and(|s| {
        s.replace(' ', "")
            .to_ascii_lowercase()
            .contains("display:none")
    })
}

/// Collect the inline text of a subtree, recording links/images found.
fn collect_inline(node: NodeRef<'_, Node>, ctx: &mut Ctx) -> String {
    let mut out = String::new();
    collect_inline_into(node, ctx, &mut out);
    collapse(&out)
}

fn collect_inline_into(node: NodeRef<'_, Node>, ctx: &mut Ctx, out: &mut String) {
    match node.value() {
        Node::Text(text) => out.push_str(&text.text.replace(['\n', '\t', '\r'], " ")),
        Node::Element(el) => {
            let name = el.name();
            if SKIP.contains(&name) || is_hidden(el) {
                return;
            }
            match name {
                "img" => {
                    let alt = el.attr("alt").unwrap_or("");
                    let src = el.attr("src").unwrap_or("");
                    if !src.is_empty() {
                        ctx.record_image(src, alt);
                    }
                    if !alt.is_empty() {
                        out.push('[');
                        out.push_str(alt);
                        out.push(']');
                    }
                }
                "a" => {
                    let mut text = String::new();
                    for child in node.children() {
                        collect_inline_into(child, ctx, &mut text);
                    }
                    if let Some(href) = el.attr("href") {
                        ctx.record_link(href, &text);
                    }
                    out.push_str(&text);
                }
                "br" => out.push(' '),
                _ => {
                    for child in node.children() {
                        collect_inline_into(child, ctx, out);
                    }
                }
            }
        }
        _ => {}
    }
}

fn raw_text(node: NodeRef<'_, Node>) -> String {
    match node.value() {
        Node::Text(text) => (*text).to_string(),
        _ => node.children().map(raw_text).collect(),
    }
}

fn extract_table(node: NodeRef<'_, Node>, ctx: &mut Ctx) -> Option<Vec<Vec<String>>> {
    let mut rows = Vec::new();
    fn visit(n: NodeRef<'_, Node>, ctx: &mut Ctx, rows: &mut Vec<Vec<String>>) {
        if let Node::Element(el) = n.value()
            && el.name() == "tr"
        {
            let mut row = Vec::new();
            for cell in n.children() {
                if let Node::Element(cell_el) = cell.value()
                    && matches!(cell_el.name(), "th" | "td")
                {
                    row.push(collect_inline(cell, ctx));
                }
            }
            if !row.iter().all(|c| c.is_empty()) {
                rows.push(row);
            }
            return;
        }
        for child in n.children() {
            visit(child, ctx, rows);
        }
    }
    visit(node, ctx, &mut rows);
    if rows.is_empty() { None } else { Some(rows) }
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"
    <html><head><title>Test Page</title><style>body{}</style></head>
    <body><header><nav>Menu junk</nav></header>
    <main>
      <h1>Hello</h1>
      <p>Welcome to <a href="/about">the about page</a> and <a href="https://example.com/ext">external</a>.</p>
      <ul><li>First</li><li>Second</li></ul>
      <table><tr><th>Name</th><th>Age</th></tr><tr><td>Ada</td><td>36</td></tr></table>
      <blockquote>A quote.</blockquote>
      <img src="pic.png" alt="A picture">
      <script>alert(1)</script>
    </main>
    <footer>Footer junk</footer></body></html>"#;

    #[test]
    fn extracts_main_content_only() {
        let page = extract_page(FIXTURE, "https://example.com/start");
        assert_eq!(page.title, "Test Page");
        assert!(page.blocks.contains(&Block::Heading(1, "Hello".into())));
        assert!(page.blocks.contains(&Block::ListItem("First".into())));
        assert!(page.blocks.contains(&Block::Quote("A quote.".into())));
        assert!(page.blocks.iter().any(|b| matches!(b, Block::Table(r) if *r == vec![vec!["Name".to_string(), "Age".to_string()], vec!["Ada".to_string(), "36".to_string()]])));
        let text = page.to_text();
        assert!(!text.contains("Menu junk"));
        assert!(!text.contains("Footer junk"));
        assert!(!text.contains("alert"));
    }

    #[test]
    fn resolves_links_and_images() {
        let page = extract_page(FIXTURE, "https://example.com/start");
        assert_eq!(
            page.links,
            vec![
                Link {
                    text: "the about page".into(),
                    url: "https://example.com/about".into()
                },
                Link {
                    text: "external".into(),
                    url: "https://example.com/ext".into()
                },
            ]
        );
        assert_eq!(
            page.images,
            vec![Image {
                alt: "A picture".into(),
                src: "https://example.com/pic.png".into()
            }]
        );
    }

    #[test]
    fn markdown_rendering() {
        let page = extract_page(FIXTURE, "https://example.com/");
        let md = page.to_markdown();
        assert!(md.contains("# Test Page"));
        assert!(md.contains("- First"));
        assert!(md.contains("| Name | Age |"));
        assert!(md.contains("## Links"));
    }
}
