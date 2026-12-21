//! A small CSS parser: style rules, `@keyframes`, and `@media`
//! blocks. Pure Rust. Supported selectors: type, `*`, `#id`,
//! `.class`, `[attr]`, `[attr="v"]`, descendant, child (`>`), and
//! `:first-child` / `:last-child`. Everything else is ignored
//! gracefully rather than failing the whole sheet.

#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Compound {
    pub tag: Option<String>, // None = any, Some("*") = universal
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attrs: Vec<(String, Option<String>)>,
    pub first_child: bool,
    pub last_child: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    /// Compounds left-to-right; combinators[i] joins compounds[i]
    /// to compounds[i+1]: ' ' = descendant, '>' = child.
    pub compounds: Vec<Compound>,
    pub combinators: Vec<char>,
    pub specificity: (u32, u32, u32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
    /// `None` = unconditional; `Some(cond)` = from `@media`.
    pub media: Option<String>,
    pub order: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Keyframes {
    pub name: String,
    /// (fraction 0.0..=1.0, declarations)
    pub stops: Vec<(f32, Vec<Declaration>)>,
}

#[derive(Debug, Clone, Default)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
    pub keyframes: Vec<Keyframes>,
}

pub fn parse_stylesheet(css: &str) -> Stylesheet {
    let mut sheet = Stylesheet::default();
    let mut order = 0usize;
    let mut i = 0;
    let text = strip_comments(css);
    while i < text.len() {
        skip_ws(&text, &mut i);
        if i >= text.len() {
            break;
        }
        if text[i..].starts_with("@media") {
            if let Some((prelude, inner, next)) = extract_block(&text, i) {
                let cond = prelude.trim_start_matches("@media").trim().to_string();
                let inner_sheet = parse_stylesheet(&inner);
                for mut rule in inner_sheet.rules {
                    rule.media = Some(cond.clone());
                    rule.order = order;
                    order += 1;
                    sheet.rules.push(rule);
                }
                i = next;
            } else {
                break;
            }
        } else if text[i..].starts_with("@keyframes") {
            if let Some((name, inner, next)) = extract_keyframes(&text, i) {
                sheet.keyframes.push(parse_keyframes(&name, &inner));
                i = next;
            } else {
                break;
            }
        } else if text[i..].starts_with('@') {
            // Unknown at-rule: skip its block or trailing semicolon.
            i = skip_at_rule(&text, i);
        } else {
            let Some((selector_text, body, next)) = extract_rule(&text, i) else {
                break;
            };
            let declarations = parse_declarations(&body);
            for sel in selector_text.split(',') {
                if let Some(selector) = parse_selector(sel) {
                    sheet.rules.push(Rule {
                        selectors: vec![selector],
                        declarations: declarations.clone(),
                        media: None,
                        order,
                    });
                    order += 1;
                }
            }
            i = next;
        }
    }
    sheet
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut chars = css.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            loop {
                match chars.next() {
                    Some('*') if chars.peek() == Some(&'/') => {
                        chars.next();
                        break;
                    }
                    Some(_) => {}
                    None => break,
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn skip_ws(text: &str, i: &mut usize) {
    while *i < text.len() && text.as_bytes()[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

/// Find the `{...}` block starting at or after `start`; returns
/// (text before `{`, block contents, index after `}`).
fn extract_block(text: &str, start: usize) -> Option<(String, String, usize)> {
    let open = text[start..].find('{')? + start;
    let mut depth = 0usize;
    let mut j = open;
    while j < text.len() {
        match text.as_bytes()[j] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((
                        text[start..open].trim().to_string(),
                        text[open + 1..j].to_string(),
                        j + 1,
                    ));
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn extract_rule(text: &str, start: usize) -> Option<(String, String, usize)> {
    let (prelude, body, next) = extract_block(text, start)?;
    Some((prelude, body, next))
}

fn extract_keyframes(text: &str, start: usize) -> Option<(String, String, usize)> {
    let (prelude, body, next) = extract_block(text, start)?;
    let name = prelude.split_whitespace().last().unwrap_or("").to_string();
    Some((name, body, next))
}

fn skip_at_rule(text: &str, start: usize) -> usize {
    let rest = &text[start..];
    if let Some(semi) = rest.find(';') {
        if let Some(brace) = rest.find('{') {
            if brace < semi {
                return extract_block(text, start).map_or(text.len(), |(_, _, n)| n);
            }
        }
        return start + semi + 1;
    }
    if let Some(brace) = rest.find('{') {
        return extract_block(text, start).map_or(text.len(), |(_, _, n)| n);
    }
    text.len()
}

fn parse_keyframes(name: &str, body: &str) -> Keyframes {
    let mut stops = Vec::new();
    let mut i = 0;
    while i < body.len() {
        skip_ws(body, &mut i);
        if i >= body.len() {
            break;
        }
        let Some((selector, decls, next)) = extract_block(body, i) else {
            break;
        };
        let fraction = match selector.trim() {
            "from" => 0.0,
            "to" => 1.0,
            s if s.ends_with('%') => s
                .trim_end_matches('%')
                .parse::<f32>()
                .map_or(0.0, |v| v / 100.0),
            _ => 0.0,
        };
        stops.push((fraction, parse_declarations(&decls)));
        i = next;
    }
    Keyframes {
        name: name.to_string(),
        stops,
    }
}

pub fn parse_declarations(body: &str) -> Vec<Declaration> {
    let mut out = Vec::new();
    for part in body.split(';') {
        let Some((name, value)) = part.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().to_string();
        if !name.is_empty() && !value.is_empty() {
            out.push(Declaration { name, value });
        }
    }
    out
}

pub fn parse_selector(text: &str) -> Option<Selector> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // Tokenize into compounds, remembering the separator before each.
    let mut tokens: Vec<(String, Option<char>)> = Vec::new();
    let mut current = String::new();
    let mut sep: Option<char> = None;
    for c in text.chars() {
        if c == '>' {
            if !current.trim().is_empty() {
                tokens.push((current.trim().to_string(), sep.take()));
                current.clear();
            }
            sep = Some('>');
        } else if c.is_whitespace() {
            if !current.trim().is_empty() {
                tokens.push((current.trim().to_string(), sep.take()));
                current.clear();
                if sep.is_none() {
                    sep = Some(' ');
                }
            }
        } else {
            current.push(c);
        }
    }
    if !current.trim().is_empty() {
        tokens.push((current.trim().to_string(), sep.take()));
    }
    if tokens.is_empty() {
        return None;
    }
    let mut compounds = Vec::new();
    let mut combinators = Vec::new();
    for (idx, (token, sep_before)) in tokens.into_iter().enumerate() {
        compounds.push(parse_compound(&token)?);
        if idx > 0 {
            combinators.push(sep_before.unwrap_or(' '));
        }
    }
    let specificity = compounds
        .iter()
        .fold((0u32, 0u32, 0u32), |(a, b, c), comp| {
            (
                a + u32::from(comp.id.is_some()),
                b + comp.classes.len() as u32
                    + comp.attrs.len() as u32
                    + u32::from(comp.first_child)
                    + u32::from(comp.last_child),
                c + u32::from(comp.tag.as_ref().is_some_and(|t| t != "*")),
            )
        });
    Some(Selector {
        compounds,
        combinators,
        specificity,
    })
}

fn parse_compound(text: &str) -> Option<Compound> {
    let mut tag = None;
    let mut id = None;
    let mut classes = Vec::new();
    let mut attrs = Vec::new();
    let mut first_child = false;
    let mut last_child = false;
    let mut rest = text;
    // Leading type or universal selector.
    if let Some(stripped) = rest.strip_prefix('*') {
        tag = Some("*".to_string());
        rest = stripped;
    } else {
        let end = rest.find(['.', '#', '[', ':']).unwrap_or(rest.len());
        if end > 0 {
            tag = Some(rest[..end].to_ascii_lowercase());
            rest = &rest[end..];
        }
    }
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('#') {
            let end = r.find(['.', '#', '[', ':']).unwrap_or(r.len());
            id = Some(r[..end].to_string());
            rest = &r[end..];
        } else if let Some(r) = rest.strip_prefix('.') {
            let end = r.find(['.', '#', '[', ':']).unwrap_or(r.len());
            classes.push(r[..end].to_string());
            rest = &r[end..];
        } else if let Some(r) = rest.strip_prefix('[') {
            let Some(close) = r.find(']') else {
                return None;
            };
            let inner = &r[..close];
            if let Some((name, value)) = inner.split_once('=') {
                attrs.push((
                    name.trim().to_string(),
                    Some(value.trim().trim_matches(['"', '\'']).to_string()),
                ));
            } else {
                attrs.push((inner.trim().to_string(), None));
            }
            rest = &r[close + 1..];
        } else if let Some(r) = rest.strip_prefix(":first-child") {
            first_child = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix(":last-child") {
            last_child = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix(':') {
            // Unsupported pseudo-class (e.g. :hover, :nth-child) — the
            // compound matches nothing in static rendering.
            return None;
        } else {
            return None;
        }
    }
    Some(Compound {
        tag,
        id,
        classes,
        attrs,
        first_child,
        last_child,
    })
}

/// Evaluate a `@media` condition against a viewport width.
/// Only `(max-width: Npx)` / `(min-width: Npx)` are understood;
/// unknown conditions match (render as if they apply).
pub fn media_matches(cond: &str, viewport_width: f32) -> bool {
    let lower = cond.to_ascii_lowercase();
    for part in lower.split("and") {
        if let Some(rest) = part.trim().strip_prefix("(max-width:") {
            let w: f32 = rest
                .trim_end_matches(')')
                .trim()
                .trim_end_matches("px")
                .parse()
                .unwrap_or(f32::INFINITY);
            if viewport_width > w {
                return false;
            }
        } else if let Some(rest) = part.trim().strip_prefix("(min-width:") {
            let w: f32 = rest
                .trim_end_matches(')')
                .trim()
                .trim_end_matches("px")
                .parse()
                .unwrap_or(0.0);
            if viewport_width < w {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rules_and_specificity() {
        let sheet = parse_stylesheet(
            "div.card > h1.title { color: red; margin: 0 } #main { display: flex }",
        );
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(sheet.rules[0].selectors[0].compounds.len(), 2);
        assert_eq!(sheet.rules[0].selectors[0].combinators, vec!['>']);
        assert_eq!(sheet.rules[1].selectors[0].specificity, (1, 0, 0));
    }

    #[test]
    fn parses_keyframes_and_media() {
        let sheet = parse_stylesheet(
            "@keyframes fade { from { opacity: 0 } to { opacity: 1 } } @media (max-width: 600px) { p { font-size: 12px } }",
        );
        assert_eq!(sheet.keyframes.len(), 1);
        assert_eq!(sheet.keyframes[0].stops.len(), 2);
        assert_eq!(sheet.rules[0].media.as_deref(), Some("(max-width: 600px)"));
        assert!(media_matches("(max-width: 600px)", 500.0));
        assert!(!media_matches("(max-width: 600px)", 800.0));
    }
}
