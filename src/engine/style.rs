//! Computed styles: selector matching + cascade over the DOM.
//! Pure Rust. Handles the properties layout and painting need.

use super::css::{self, Declaration, Stylesheet};
use super::dom::{Dom, Element};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    Auto,
    Px(f32),
    Pct(f32),
}

impl Default for Length {
    fn default() -> Self {
        Length::Auto
    }
}

impl Length {
    pub fn parse(value: &str) -> Option<Length> {
        let v = value.trim();
        if v.eq_ignore_ascii_case("auto") {
            return Some(Length::Auto);
        }
        if let Some(num) = v.strip_suffix('%') {
            return num.trim().parse().ok().map(Length::Pct);
        }
        if let Some(num) = v.strip_suffix("px") {
            return num.trim().parse().ok().map(Length::Px);
        }
        if let Some(num) = v.strip_suffix("rem") {
            return num.trim().parse::<f32>().ok().map(|n| Length::Px(n * 16.0));
        }
        if let Some(num) = v.strip_suffix("em") {
            // em needs parent context; treated as px at parse time
            // (layout resolves relative to the element's font size
            // only for font-size itself).
            return num.trim().parse().ok().map(Length::Px);
        }
        v.parse::<f32>().ok().map(Length::Px)
    }

    /// Parse a length that may use viewport units (`vw`), `clamp()`,
    /// `min()`/`max()`, and `calc(...)` arithmetic. Percentages
    /// resolve against the viewport width (the containing-block
    /// approximation used for top-level sizing).
    pub fn parse_with_viewport(value: &str, viewport_width: f32) -> Option<Length> {
        let v = value.trim();
        if let Some(inner) = v.strip_prefix("clamp(").and_then(|s| s.strip_suffix(')')) {
            let parts: Vec<String> = split_top_level(inner, ',');
            if parts.len() == 3 {
                let lo = Self::parse_with_viewport(&parts[0], viewport_width)?;
                let pref = Self::parse_with_viewport(&parts[1], viewport_width)?;
                let hi = Self::parse_with_viewport(&parts[2], viewport_width)?;
                let lo_px = lo.resolve(viewport_width);
                let pref_px = pref.resolve(viewport_width);
                let hi_px = hi.resolve(viewport_width);
                return Some(Length::Px(pref_px.clamp(lo_px, hi_px)));
            }
        }
        if let Some(inner) = v.strip_prefix("min(").and_then(|s| s.strip_suffix(')')) {
            let vals: Vec<f32> = split_top_level(inner, ',')
                .iter()
                .filter_map(|p| Self::parse_with_viewport(p, viewport_width))
                .map(|l| l.resolve(viewport_width))
                .collect();
            if !vals.is_empty() {
                return Some(Length::Px(vals.into_iter().fold(f32::INFINITY, f32::min)));
            }
        }
        if let Some(inner) = v.strip_prefix("max(").and_then(|s| s.strip_suffix(')')) {
            let vals: Vec<f32> = split_top_level(inner, ',')
                .iter()
                .filter_map(|p| Self::parse_with_viewport(p, viewport_width))
                .map(|l| l.resolve(viewport_width))
                .collect();
            if !vals.is_empty() {
                return Some(Length::Px(
                    vals.into_iter().fold(f32::NEG_INFINITY, f32::max),
                ));
            }
        }
        if let Some(inner) = v.strip_prefix("calc(").and_then(|s| s.strip_suffix(')')) {
            return eval_calc(inner, viewport_width).map(Length::Px);
        }
        if let Some(num) = v.strip_suffix("vw") {
            return num
                .trim()
                .parse::<f32>()
                .ok()
                .map(|n| Length::Px(n * viewport_width / 100.0));
        }
        Self::parse(v)
    }

    pub fn resolve(&self, basis: f32) -> f32 {
        match self {
            Length::Px(v) => *v,
            Length::Pct(p) => basis * p / 100.0,
            Length::Auto => 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sides {
    pub top: Length,
    pub right: Length,
    pub bottom: Length,
    pub left: Length,
}

impl Sides {
    fn uniform(v: Length) -> Self {
        Self {
            top: v,
            right: v,
            bottom: v,
            left: v,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Animation {
    pub name: String,
    pub duration: f32,
    pub delay: f32,
    pub infinite: bool,
}

#[derive(Debug, Clone)]
pub struct ComputedStyle {
    pub display: String,
    pub position: String,
    pub width: Length,
    pub height: Length,
    pub max_width: Length,
    pub min_height: Length,
    pub margin: Sides,
    pub padding: Sides,
    pub border_width: Sides,
    pub border_color: [u8; 4],
    pub background: Option<[u8; 4]>,
    pub color: [u8; 4],
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub text_align: String,
    pub line_height: f32,
    pub flex_direction: String,
    pub justify_content: String,
    pub align_items: String,
    pub gap: Length,
    pub grid_columns: Vec<Length>,
    pub border_radius: f32,
    pub box_sizing: String,
    pub opacity: f32,
    pub animation: Option<Animation>,
    pub visibility: String,
    pub overflow: String,
    /// First gradient stop, used when `background-clip: text` makes
    /// the text itself the gradient (text would otherwise be
    /// painted transparent/invisible).
    pub text_gradient_color: Option<[u8; 4]>,
    pub clip_text: bool,
}

impl Default for ComputedStyle {
    fn default() -> Self {
        ComputedStyle {
            display: "block".into(),
            position: "static".into(),
            width: Length::Auto,
            height: Length::Auto,
            max_width: Length::Auto,
            min_height: Length::Auto,
            margin: Sides::uniform(Length::Px(0.0)),
            padding: Sides::uniform(Length::Px(0.0)),
            border_width: Sides::uniform(Length::Px(0.0)),
            border_color: [0, 0, 0, 255],
            background: None,
            color: [0, 0, 0, 255],
            font_size: 16.0,
            bold: false,
            italic: false,
            text_align: "left".into(),
            line_height: 1.3,
            flex_direction: "row".into(),
            justify_content: "flex-start".into(),
            align_items: "stretch".into(),
            gap: Length::Px(0.0),
            grid_columns: Vec::new(),
            border_radius: 0.0,
            box_sizing: "content-box".into(),
            opacity: 1.0,
            animation: None,
            visibility: "visible".into(),
            overflow: "visible".into(),
            text_gradient_color: None,
            clip_text: false,
        }
    }
}

struct Ancestor {
    el: *const Element,
    first_child: bool,
    last_child: bool,
}

pub fn compute_styles(
    root: &Element,
    sheet: &Stylesheet,
    viewport_width: f32,
) -> Vec<(usize, ComputedStyle)> {
    // Assign stable ids by preorder traversal, then compute each
    // element's style with its ancestor chain.
    let mut out = Vec::new();
    let mut next_id = 0usize;
    walk(
        root,
        &mut Vec::new(),
        16.0,
        [0, 0, 0, 255],
        1.3,
        true,
        true,
        sheet,
        viewport_width,
        &mut out,
        &mut next_id,
    );
    out
}

fn walk(
    el: &Element,
    ancestors: &mut Vec<Ancestor>,
    parent_font_size: f32,
    parent_color: [u8; 4],
    parent_line_height: f32,
    first_child: bool,
    last_child: bool,
    sheet: &Stylesheet,
    viewport_width: f32,
    out: &mut Vec<(usize, ComputedStyle)>,
    next_id: &mut usize,
) {
    let id = *next_id;
    *next_id += 1;
    let mut style = ua_style(el, parent_font_size, parent_color, parent_line_height);
    apply_cascade(
        el,
        ancestors,
        first_child,
        last_child,
        sheet,
        viewport_width,
        &mut style,
    );
    if let Some(inline) = el.attr("style") {
        for decl in css::parse_declarations(inline) {
            apply_declaration(&mut style, &decl, viewport_width);
        }
    }
    out.push((id, style.clone()));
    ancestors.push(Ancestor {
        el: el as *const Element,
        first_child,
        last_child,
    });
    let child_count = el
        .children
        .iter()
        .filter(|c| matches!(c, Dom::Element(_)))
        .count();
    let mut elem_index = 0usize;
    for child in &el.children {
        if let Dom::Element(child_el) = child {
            let is_first = elem_index == 0;
            let is_last = elem_index + 1 == child_count;
            walk(
                child_el,
                ancestors,
                style.font_size,
                style.color,
                style.line_height,
                is_first,
                is_last,
                sheet,
                viewport_width,
                out,
                next_id,
            );
            elem_index += 1;
        }
    }
    ancestors.pop();
}

fn ua_style(
    el: &Element,
    parent_font_size: f32,
    parent_color: [u8; 4],
    parent_line_height: f32,
) -> ComputedStyle {
    let mut s = ComputedStyle::default();
    // Inherited properties: children start from the parent's values,
    // not from the 16px/black defaults.
    s.font_size = parent_font_size;
    s.color = parent_color;
    s.line_height = parent_line_height;
    match el.tag.as_str() {
        "head" | "script" | "style" | "template" | "title" | "meta" | "link" => {
            s.display = "none".into()
        }
        "span" | "a" | "b" | "i" | "em" | "strong" | "small" | "code" | "img" | "br" | "sub"
        | "sup" | "abbr" | "font" => {
            s.display = "inline".into();
            s.bold = matches!(el.tag.as_str(), "b" | "strong");
            s.italic = matches!(el.tag.as_str(), "i" | "em");
        }
        "h1" => {
            s.font_size = parent_font_size * 2.0;
            s.bold = true;
        }
        "h2" => {
            s.font_size = parent_font_size * 1.5;
            s.bold = true;
        }
        "h3" => {
            s.font_size = parent_font_size * 1.17;
            s.bold = true;
        }
        "h4" => {
            s.font_size = parent_font_size;
            s.bold = true;
        }
        "h5" => {
            s.font_size = parent_font_size * 0.83;
            s.bold = true;
        }
        "h6" => {
            s.font_size = parent_font_size * 0.67;
            s.bold = true;
        }
        _ => {}
    }
    s
}

fn apply_cascade(
    el: &Element,
    ancestors: &[Ancestor],
    first_child: bool,
    last_child: bool,
    sheet: &Stylesheet,
    viewport_width: f32,
    style: &mut ComputedStyle,
) {
    let mut matched: Vec<((u32, u32, u32), usize, &Vec<Declaration>)> = Vec::new();
    for rule in &sheet.rules {
        if let Some(cond) = &rule.media {
            if !css::media_matches(cond, viewport_width) {
                continue;
            }
        }
        for selector in &rule.selectors {
            if matches_selector(el, ancestors, first_child, last_child, selector) {
                matched.push((selector.specificity, rule.order, &rule.declarations));
            }
        }
    }
    matched.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    for (_, _, decls) in matched {
        for decl in decls {
            apply_declaration(style, decl, viewport_width);
        }
    }
}

fn matches_selector(
    el: &Element,
    ancestors: &[Ancestor],
    first_child: bool,
    last_child: bool,
    selector: &css::Selector,
) -> bool {
    let Some(last) = selector.compounds.last() else {
        return false;
    };
    if !matches_compound(el, first_child, last_child, last) {
        return false;
    }
    // Walk right-to-left over combinators.
    let mut ancestor_idx = ancestors.len();
    for i in (0..selector.compounds.len() - 1).rev() {
        let combinator = selector.combinators.get(i).copied().unwrap_or(' ');
        let target = &selector.compounds[i];
        if combinator == '>' {
            if ancestor_idx == 0 {
                return false;
            }
            ancestor_idx -= 1;
            let anc = &ancestors[ancestor_idx];
            if !matches_compound(unsafe { &*anc.el }, anc.first_child, anc.last_child, target) {
                return false;
            }
        } else {
            // Descendant: find nearest ancestor matching.
            let mut found = false;
            while ancestor_idx > 0 {
                ancestor_idx -= 1;
                let anc = &ancestors[ancestor_idx];
                if matches_compound(unsafe { &*anc.el }, anc.first_child, anc.last_child, target) {
                    found = true;
                    break;
                }
            }
            if !found {
                return false;
            }
        }
    }
    true
}

fn matches_compound(
    el: &Element,
    first_child: bool,
    last_child: bool,
    comp: &css::Compound,
) -> bool {
    if let Some(tag) = &comp.tag {
        if tag != "*" && !el.tag.eq_ignore_ascii_case(tag) {
            return false;
        }
    }
    if let Some(id) = &comp.id {
        if el.id() != Some(id.as_str()) {
            return false;
        }
    }
    let classes = el.classes();
    if !comp.classes.iter().all(|c| classes.contains(&c.as_str())) {
        return false;
    }
    for (name, value) in &comp.attrs {
        match el.attr(name) {
            Some(v) if value.is_none() || value.as_deref() == Some(v) => {}
            _ => return false,
        }
    }
    if comp.first_child && !first_child {
        return false;
    }
    if comp.last_child && !last_child {
        return false;
    }
    true
}

fn apply_declaration(style: &mut ComputedStyle, decl: &Declaration, viewport_width: f32) {
    let v = decl.value.trim();
    match decl.name.as_str() {
        "display" => style.display = v.to_ascii_lowercase(),
        "position" => style.position = v.to_ascii_lowercase(),
        "width" => {
            style.width = parse_len_em(v, style.font_size, viewport_width).unwrap_or(Length::Auto)
        }
        "height" => {
            style.height = parse_len_em(v, style.font_size, viewport_width).unwrap_or(Length::Auto)
        }
        "max-width" => {
            style.max_width =
                parse_len_em(v, style.font_size, viewport_width).unwrap_or(Length::Auto)
        }
        "min-height" => {
            style.min_height =
                parse_len_em(v, style.font_size, viewport_width).unwrap_or(Length::Auto)
        }
        "margin" => style.margin = parse_sides(v),
        "margin-top" => style.margin.top = Length::parse(v).unwrap_or(Length::Px(0.0)),
        "margin-right" => style.margin.right = Length::parse(v).unwrap_or(Length::Px(0.0)),
        "margin-bottom" => style.margin.bottom = Length::parse(v).unwrap_or(Length::Px(0.0)),
        "margin-left" => style.margin.left = Length::parse(v).unwrap_or(Length::Px(0.0)),
        "padding" => style.padding = parse_sides(v),
        "padding-top" => style.padding.top = Length::parse(v).unwrap_or(Length::Px(0.0)),
        "padding-right" => style.padding.right = Length::parse(v).unwrap_or(Length::Px(0.0)),
        "padding-bottom" => style.padding.bottom = Length::parse(v).unwrap_or(Length::Px(0.0)),
        "padding-left" => style.padding.left = Length::parse(v).unwrap_or(Length::Px(0.0)),
        "margin-inline" => {
            let parts: Vec<&str> = v.split_whitespace().collect();
            style.margin.left =
                Length::parse(parts.first().copied().unwrap_or("0")).unwrap_or(Length::Px(0.0));
            style.margin.right = Length::parse(
                parts
                    .get(1)
                    .copied()
                    .unwrap_or(parts.first().copied().unwrap_or("0")),
            )
            .unwrap_or(Length::Px(0.0));
        }
        "margin-block" => {
            let parts: Vec<&str> = v.split_whitespace().collect();
            style.margin.top =
                Length::parse(parts.first().copied().unwrap_or("0")).unwrap_or(Length::Px(0.0));
            style.margin.bottom = Length::parse(
                parts
                    .get(1)
                    .copied()
                    .unwrap_or(parts.first().copied().unwrap_or("0")),
            )
            .unwrap_or(Length::Px(0.0));
        }
        "border" => apply_border(style, v),
        "border-width" => style.border_width = parse_sides(v),
        "border-color" => {
            if let Some(c) = parse_color(v) {
                style.border_color = c;
            }
        }
        "background" | "background-color" => {
            if v.contains("gradient(") {
                // Gradient text: remember the first color stop so
                // `background-clip: text` text stays visible. Also
                // paint the first stop as a solid background so
                // gradient cards/buttons stay visible.
                if let Some(c) = first_gradient_color(v) {
                    style.text_gradient_color = Some(c);
                    style.background = Some(c);
                }
            } else if let Some(c) = parse_color(v) {
                style.background = Some(c);
            }
        }
        "background-clip" => {
            style.clip_text = v.eq_ignore_ascii_case("text");
            if style.clip_text {
                // The gradient is the text itself; do not paint it
                // as a solid box behind the text.
                style.background = None;
            }
        }
        "color" => {
            if let Some(c) = parse_color(v) {
                style.color = c;
            }
        }
        "font-size" => {
            if let Some(Length::Px(px)) = Length::parse_with_viewport(v, viewport_width) {
                style.font_size = px;
            } else if let Some(em) = v.strip_suffix("em").and_then(|n| n.parse::<f32>().ok()) {
                style.font_size *= em;
            }
        }
        "font-weight" => {
            style.bold = matches!(v, "bold" | "700" | "800" | "900" | "600");
        }
        "font-style" => style.italic = v.eq_ignore_ascii_case("italic"),
        "text-align" => style.text_align = v.to_ascii_lowercase(),
        "line-height" => {
            style.line_height = v.parse::<f32>().unwrap_or_else(|_| {
                v.strip_suffix("px")
                    .and_then(|n| n.parse::<f32>().ok())
                    .map_or(1.3, |px| px / style.font_size.max(1.0))
            });
        }
        "flex-direction" => style.flex_direction = v.to_ascii_lowercase(),
        "justify-content" => style.justify_content = v.to_ascii_lowercase(),
        "align-items" => style.align_items = v.to_ascii_lowercase(),
        "gap" => {
            style.gap = Length::parse_with_viewport(
                v.split_whitespace().next().unwrap_or("0"),
                viewport_width,
            )
            .unwrap_or(Length::Px(0.0))
        }
        "grid-template-columns" => {
            style.grid_columns = parse_grid_columns(v);
        }
        "border-radius" => {
            style.border_radius = v
                .split_whitespace()
                .next()
                .and_then(|t| t.strip_suffix("px"))
                .and_then(|n| n.parse().ok())
                .unwrap_or(0.0);
        }
        "box-sizing" => style.box_sizing = v.to_ascii_lowercase(),
        "opacity" => style.opacity = v.parse().unwrap_or(1.0),
        "animation" => {
            if let Some(anim) = parse_animation(v) {
                style.animation = Some(anim);
            }
        }
        "animation-name" => {
            if let Some(mut a) = style.animation.clone().or(Some(Animation {
                name: String::new(),
                duration: 1.0,
                delay: 0.0,
                infinite: false,
            })) {
                a.name = v.to_string();
                style.animation = Some(a);
            }
        }
        "animation-duration" => {
            if let Some(mut a) = style.animation.clone() {
                a.duration = parse_time(v);
                style.animation = Some(a);
            }
        }
        "animation-delay" => {
            if let Some(mut a) = style.animation.clone() {
                a.delay = parse_time(v);
                style.animation = Some(a);
            }
        }
        "animation-iteration-count" => {
            if let Some(mut a) = style.animation.clone() {
                a.infinite = v.eq_ignore_ascii_case("infinite");
                style.animation = Some(a);
            }
        }
        "visibility" => style.visibility = v.to_ascii_lowercase(),
        "overflow" => style.overflow = v.to_ascii_lowercase(),
        _ => {}
    }
}

/// Split on a delimiter at parenthesis depth 0.
fn split_top_level(s: &str, delim: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth: i32 = 0;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth -= 1;
                cur.push(c);
            }
            _ if c == delim && depth == 0 => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

/// Evaluate a `calc()` expression of `+`/`-` terms (each a length,
/// possibly nested min/max/calc). Percentages resolve against
/// `basis`.
fn eval_calc(expr: &str, basis: f32) -> Option<f32> {
    // Tokenize into terms and operators at depth 0.
    let mut terms: Vec<String> = Vec::new();
    let mut ops: Vec<char> = Vec::new();
    let mut depth: i32 = 0;
    let mut cur = String::new();
    let mut chars = expr.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth -= 1;
                cur.push(c);
            }
            '+' | '-' if depth == 0 && !cur.trim().is_empty() => {
                terms.push(std::mem::take(&mut cur));
                ops.push(c);
            }
            _ => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        terms.push(cur);
    }
    if terms.is_empty() {
        return None;
    }
    let mut acc = Length::parse_with_viewport(&terms[0], basis)?.resolve(basis);
    for (op, term) in ops.iter().zip(terms.iter().skip(1)) {
        let v = Length::parse_with_viewport(term, basis)?.resolve(basis);
        acc = if *op == '+' { acc + v } else { acc - v };
    }
    Some(acc)
}

/// Parse a length resolving `em` against the element's font size
/// (plain `Length::parse` treats `em` as raw px, which shrinks
/// `max-width: 26em` to 26px).
fn parse_len_em(value: &str, font_size: f32, viewport_width: f32) -> Option<Length> {
    if let Some(num) = value.trim().strip_suffix("em") {
        return num
            .trim()
            .parse::<f32>()
            .ok()
            .map(|n| Length::Px(n * font_size));
    }
    Length::parse_with_viewport(value, viewport_width)
}

fn parse_sides(value: &str) -> Sides {
    let parts: Vec<Length> = value.split_whitespace().filter_map(Length::parse).collect();
    match parts.len() {
        1 => Sides::uniform(parts[0]),
        2 => Sides {
            top: parts[0],
            right: parts[1],
            bottom: parts[0],
            left: parts[1],
        },
        3 => Sides {
            top: parts[0],
            right: parts[1],
            bottom: parts[2],
            left: parts[1],
        },
        _ if parts.len() >= 4 => Sides {
            top: parts[0],
            right: parts[1],
            bottom: parts[2],
            left: parts[3],
        },
        _ => Sides::uniform(Length::Px(0.0)),
    }
}

fn apply_border(style: &mut ComputedStyle, value: &str) {
    for part in value.split_whitespace() {
        if let Some(Length::Px(px)) = Length::parse(part) {
            style.border_width = Sides::uniform(Length::Px(px));
        } else if let Some(c) = parse_color(part) {
            style.border_color = c;
        }
    }
}

fn parse_time(value: &str) -> f32 {
    if let Some(n) = value.strip_suffix("ms") {
        return n.parse::<f32>().map_or(0.0, |v| v / 1000.0);
    }
    value
        .strip_suffix('s')
        .and_then(|n| n.parse().ok())
        .unwrap_or(0.0)
}

fn parse_animation(value: &str) -> Option<Animation> {
    let mut name = String::new();
    let mut duration = 0.0f32;
    let mut delay = 0.0f32;
    let mut infinite = false;
    let mut times_seen = 0;
    for part in value.split_whitespace() {
        if part == "infinite" {
            infinite = true;
        } else if part.ends_with("ms") || part.ends_with('s') {
            if times_seen == 0 {
                duration = parse_time(part);
            } else {
                delay = parse_time(part);
            }
            times_seen += 1;
        } else if part != "linear"
            && part != "ease"
            && part != "ease-in-out"
            && part != "ease-in"
            && part != "ease-out"
            && part != "forwards"
            && part != "both"
            && part != "backwards"
        {
            name = part.to_string();
        }
    }
    if name.is_empty() || duration <= 0.0 {
        return None;
    }
    Some(Animation {
        name,
        duration,
        delay,
        infinite,
    })
}

/// Parse a CSS color into RGBA. Supports #rgb, #rrggbb, #rrggbbaa,
/// rgb()/rgba(), and a small set of named colors.
/// Parse `grid-template-columns` into lengths, normalizing `fr`
/// tracks (including `minmax(0, Xfr)`) to percentage shares.
fn parse_grid_columns(v: &str) -> Vec<Length> {
    // Split on top-level whitespace (respecting parentheses).
    let mut tokens: Vec<String> = Vec::new();
    let mut depth: usize = 0;
    let mut cur = String::new();
    for c in v.chars() {
        match c {
            '(' => {
                depth += 1;
                cur.push(c);
            }
            ')' => {
                depth = depth.saturating_sub(1);
                cur.push(c);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    // Expand repeat(N, ...) into N copies of its inner track.
    let mut expanded: Vec<String> = Vec::new();
    for t in tokens {
        if let Some(inner) = t.strip_prefix("repeat(").and_then(|s| s.strip_suffix(')')) {
            let mut parts = inner.splitn(2, ',');
            if let (Some(count), Some(track)) = (parts.next(), parts.next()) {
                if let Ok(n) = count.trim().parse::<usize>() {
                    for _ in 0..n {
                        expanded.push(track.trim().to_string());
                    }
                    continue;
                }
            }
        }
        expanded.push(t);
    }
    // Resolve each track: fr -> share, otherwise a plain length.
    enum Track {
        Fr(f32),
        Fixed(Length),
    }
    let mut tracks: Vec<Track> = Vec::new();
    for t in &expanded {
        let fr = if let Some(inner) = t.strip_prefix("minmax(").and_then(|s| s.strip_suffix(')')) {
            inner
                .split(',')
                .nth(1)
                .and_then(|p| p.trim().strip_suffix("fr"))
                .and_then(|n| n.parse().ok())
        } else {
            t.strip_suffix("fr").and_then(|n| n.parse().ok())
        };
        if let Some(fr) = fr {
            tracks.push(Track::Fr(fr));
        } else if let Some(l) = Length::parse(t) {
            tracks.push(Track::Fixed(l));
        }
    }
    let total_fr: f32 = tracks
        .iter()
        .filter_map(|t| if let Track::Fr(f) = t { Some(*f) } else { None })
        .sum();
    tracks
        .into_iter()
        .map(|t| match t {
            Track::Fr(f) if total_fr > 0.0 => Length::Pct(f / total_fr * 100.0),
            Track::Fr(_) => Length::Pct(100.0),
            Track::Fixed(l) => l,
        })
        .collect()
}

/// First hex/rgb color stop inside a `linear-gradient(...)`.
fn first_gradient_color(value: &str) -> Option<[u8; 4]> {
    let start = value.find("gradient(")?;
    let rest = &value[start..];
    for token in rest.split(|c| c == ',' || c == '(' || c == ' ') {
        let t = token.trim();
        if t.starts_with('#') || t.starts_with("rgb") {
            return parse_color(t);
        }
    }
    None
}

pub fn parse_color(value: &str) -> Option<[u8; 4]> {
    let v = value.trim().to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        let hex = hex.trim();
        let bytes = hex.as_bytes();
        let digit = |i: usize| {
            hex[i..i + 2]
                .chars()
                .filter(|c| c.is_ascii_hexdigit())
                .count()
                == 2
                && u8::from_str_radix(&hex[i..i + 2], 16).is_ok()
        };
        match hex.len() {
            3 if bytes.iter().all(|b| b.is_ascii_hexdigit()) => {
                let d = |i: usize| u8::from_str_radix(&hex[i..i + 1].repeat(2), 16).unwrap_or(0);
                return Some([d(0), d(1), d(2), 255]);
            }
            6 if digit(0) && digit(2) && digit(4) => {
                return Some([
                    u8::from_str_radix(&hex[0..2], 16).unwrap_or(0),
                    u8::from_str_radix(&hex[2..4], 16).unwrap_or(0),
                    u8::from_str_radix(&hex[4..6], 16).unwrap_or(0),
                    255,
                ]);
            }
            8 if digit(0) && digit(2) && digit(4) && digit(6) => {
                return Some([
                    u8::from_str_radix(&hex[0..2], 16).unwrap_or(0),
                    u8::from_str_radix(&hex[2..4], 16).unwrap_or(0),
                    u8::from_str_radix(&hex[4..6], 16).unwrap_or(0),
                    u8::from_str_radix(&hex[6..8], 16).unwrap_or(0),
                ]);
            }
            _ => {}
        }
    }
    if let Some(inner) = v.strip_prefix("rgba(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() == 4 {
            let p = |i: usize| parts.get(i).and_then(|s| s.trim().parse::<f32>().ok());
            return Some([
                p(0).unwrap_or(0.0) as u8,
                p(1).unwrap_or(0.0) as u8,
                p(2).unwrap_or(0.0) as u8,
                (p(3).unwrap_or(1.0) * 255.0) as u8,
            ]);
        }
    }
    if let Some(inner) = v.strip_prefix("rgb(").and_then(|s| s.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').collect();
        if parts.len() == 3 {
            return Some([
                parts[0].trim().parse().unwrap_or(0),
                parts[1].trim().parse().unwrap_or(0),
                parts[2].trim().parse().unwrap_or(0),
                255,
            ]);
        }
    }
    let named = match v.as_str() {
        "black" => [0, 0, 0, 255],
        "white" => [255, 255, 255, 255],
        "red" => [255, 0, 0, 255],
        "green" => [0, 128, 0, 255],
        "blue" => [0, 0, 255, 255],
        "gray" | "grey" => [128, 128, 128, 255],
        "transparent" => [0, 0, 0, 0],
        "yellow" => [255, 255, 0, 255],
        "orange" => [255, 165, 0, 255],
        "purple" => [128, 0, 128, 255],
        "pink" => [255, 192, 203, 255],
        "brown" => [165, 42, 42, 255],
        _ => return None,
    };
    Some(named)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::dom::parse_document;

    #[test]
    fn cascade_specificity_wins() {
        let (_, root) = parse_document("<body><p id=\"x\" class=\"a\">Hi</p></body>");
        let sheet =
            css::parse_stylesheet("p { color: red } .a { color: blue } #x { color: green }");
        let styles = compute_styles(&root, &sheet, 800.0);
        let p_style = styles
            .iter()
            .find(|(id, _)| *id == 1)
            .map(|(_, s)| s)
            .expect("p style");
        assert_eq!(p_style.color, [0, 128, 0, 255]);
    }

    #[test]
    fn colors_parse() {
        assert_eq!(parse_color("#fff"), Some([255, 255, 255, 255]));
        assert_eq!(parse_color("#0b0e14"), Some([11, 14, 20, 255]));
        assert_eq!(parse_color("rgba(255, 0, 0, 0.5)"), Some([255, 0, 0, 127]));
    }
}
