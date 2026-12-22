//! Layout: turn a styled DOM into positioned boxes.
//! Block flow, inline text wrapping, flex and grid containers,
//! and tables. Pure Rust — the GUI paints whatever this produces.

use super::dom::{Dom, Element};
use super::style::{ComputedStyle, Length};
use std::collections::HashMap;

pub trait TextMeasurer {
    fn measure(&self, text: &str, font_size: f32, bold: bool) -> f32;
}

/// Simple proportional approximation used by tests.
#[derive(Default)]
pub struct ApproxMeasurer;

impl TextMeasurer for ApproxMeasurer {
    fn measure(&self, text: &str, font_size: f32, _bold: bool) -> f32 {
        text.chars().count() as f32 * font_size * 0.5
    }
}

#[derive(Debug, Clone)]
pub struct TextRun {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub font_size: f32,
    pub bold: bool,
    pub italic: bool,
    pub color: [u8; 4],
    pub href: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LayoutBox {
    pub id: usize,
    pub tag: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub style: ComputedStyle,
    pub children: Vec<LayoutBox>,
    pub text_runs: Vec<TextRun>,
    pub href: Option<String>,
    pub image_src: Option<String>,
}

impl LayoutBox {
    fn leaf(id: usize, tag: &str, style: ComputedStyle) -> Self {
        LayoutBox {
            id,
            tag: tag.to_string(),
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            style,
            children: Vec::new(),
            text_runs: Vec::new(),
            href: None,
            image_src: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Layout {
    pub root: LayoutBox,
    pub width: f32,
    pub height: f32,
}

pub fn layout_document(
    root: &Element,
    styles: &[(usize, ComputedStyle)],
    viewport_width: f32,
    measurer: &dyn TextMeasurer,
) -> Layout {
    let mut map: HashMap<usize, ComputedStyle> =
        styles.iter().map(|(id, s)| (*id, s.clone())).collect();
    let mut next_id = 0usize;
    let root_style = map.remove(&0).unwrap_or_default();
    let root_box = layout_element(
        root,
        &root_style,
        &mut map,
        &mut next_id,
        viewport_width,
        0.0,
        0.0,
        measurer,
    );
    let (w, h) = (root_box.width, root_box.height);
    Layout {
        root: root_box,
        width: w,
        height: h,
    }
}

fn style_of(map: &HashMap<usize, ComputedStyle>, id: usize) -> ComputedStyle {
    map.get(&id).cloned().unwrap_or_default()
}

fn layout_element(
    el: &Element,
    style: &ComputedStyle,
    map: &mut HashMap<usize, ComputedStyle>,
    next_id: &mut usize,
    available_width: f32,
    x: f32,
    y: f32,
    measurer: &dyn TextMeasurer,
) -> LayoutBox {
    *next_id += 1;
    let mut boxed = LayoutBox::leaf(*next_id - 1, &el.tag, style.clone());
    boxed.href = el.attr("href").map(str::to_string);
    if matches!(el.tag.as_str(), "script" | "style" | "noscript" | "template") {
        // Never rendered; consume descendant ids to stay in sync.
        skip_ids(el, next_id);
        return boxed;
    }
    if el.tag == "img" || el.tag == "svg" {
        let (w, h) = image_size(el, style, available_width);
        boxed.x = x;
        boxed.y = y;
        boxed.width = w;
        boxed.height = h;
        if el.tag == "img" {
            boxed.image_src = el.attr("src").map(str::to_string);
        } else if let Some(svg) = &el.svg_source {
            boxed.image_src = Some(format!("svg:{svg}"));
        }
        // Consume ids for descendants (e.g. <path> in <svg>) so
        // sibling style lookups stay in sync with compute_styles.
        skip_ids(el, next_id);
        return boxed;
    }

    // Resolve the box's own geometry.
    let margin_l = style.margin.left.resolve(available_width);
    let margin_r = style.margin.right.resolve(available_width);
    let margin_t = style.margin.top.resolve(available_width);
    let margin_b = style.margin.bottom.resolve(available_width);
    let pad_l = style.padding.left.resolve(available_width);
    let pad_r = style.padding.right.resolve(available_width);
    let pad_t = style.padding.top.resolve(available_width);
    let pad_b = style.padding.bottom.resolve(available_width);
    let border_l = style.border_width.left.resolve(available_width);
    let border_r = style.border_width.right.resolve(available_width);
    let border_t = style.border_width.top.resolve(available_width);
    let border_b = style.border_width.bottom.resolve(available_width);

    let mut content_w = match style.width {
        Length::Px(v) => v,
        Length::Pct(p) => available_width * p / 100.0,
        Length::Auto => {
            (available_width - margin_l - margin_r - border_l - border_r - pad_l - pad_r).max(0.0)
        }
    };
    if let Length::Px(max) = style.max_width {
        content_w = content_w.min(max);
    }
    if style.box_sizing == "border-box" {
        content_w = (content_w - border_l - border_r - pad_l - pad_r).max(0.0);
    }
    // `margin: auto` on both sides centers a width-constrained box.
    let mut margin_l = margin_l;
    if matches!(style.margin.left, Length::Auto) && matches!(style.margin.right, Length::Auto) {
        let total = content_w + pad_l + pad_r + border_l + border_r;
        if total < available_width {
            margin_l = (available_width - total) / 2.0;
        }
    }
    let content_x = x + margin_l + border_l + pad_l;
    let content_y = y + margin_t + border_t + pad_t;

    // Inline boxes shrink to fit their content. Probe-layout once
    // with a scratch id counter to measure, then lay out for real
    // at the shrunk width so `justify-content` distributes inside
    // the final box, not an oversized one.
    let mut final_w = content_w;
    if matches!(style.display.as_str(), "inline-flex" | "inline-block") {
        let mut probe_next = *next_id;
        let mut probe_box = LayoutBox::leaf(*next_id - 1, &el.tag, style.clone());
        probe_box.x = x + margin_l;
        let _ = match style.display.as_str() {
            "flex" | "inline-flex" => layout_flex(
                el,
                style,
                map,
                &mut probe_next,
                content_w,
                content_x,
                content_y,
                measurer,
                &mut probe_box,
            ),
            "grid" => layout_grid(
                el,
                style,
                map,
                &mut probe_next,
                content_w,
                content_x,
                content_y,
                measurer,
                &mut probe_box,
            ),
            _ => layout_flow(
                el,
                style,
                map,
                &mut probe_next,
                content_w,
                content_x,
                content_y,
                measurer,
                &mut probe_box,
            ),
        };
        let shrink = content_width(&probe_box);
        if shrink > 0.0 && shrink < content_w {
            final_w = shrink;
        }
    }
    let content_h = match style.display.as_str() {
        "flex" | "inline-flex" => layout_flex(
            el, style, map, next_id, final_w, content_x, content_y, measurer, &mut boxed,
        ),
        "grid" => layout_grid(
            el, style, map, next_id, final_w, content_x, content_y, measurer, &mut boxed,
        ),
        _ => layout_flow(
            el, style, map, next_id, final_w, content_x, content_y, measurer, &mut boxed,
        ),
    };

    let explicit_h = match style.height {
        Length::Px(v) => Some(v),
        _ => None,
    };
    let content_height = explicit_h
        .unwrap_or(content_h)
        .max(style.min_height.resolve(content_h));
    boxed.x = x + margin_l;
    boxed.y = y + margin_t;
    boxed.width = final_w + pad_l + pad_r + border_l + border_r;
    boxed.height = content_height + pad_t + pad_b + border_t + border_b;
    boxed
}

fn image_size(el: &Element, style: &ComputedStyle, available_width: f32) -> (f32, f32) {
    let w = match style.width {
        Length::Px(v) => v,
        Length::Pct(p) => available_width * p / 100.0,
        Length::Auto => el
            .attr("width")
            .and_then(|v| v.parse().ok())
            .unwrap_or(100.0),
    };
    let h = match style.height {
        Length::Px(v) => v,
        _ => el
            .attr("height")
            .and_then(|v| v.parse().ok())
            .unwrap_or(100.0),
    };
    (w.max(1.0), h.max(1.0))
}

/// Normal block flow: inline content becomes text runs; block
/// children stack vertically. Returns content height.
fn layout_flow(
    el: &Element,
    style: &ComputedStyle,
    map: &mut HashMap<usize, ComputedStyle>,
    next_id: &mut usize,
    content_w: f32,
    content_x: f32,
    content_y: f32,
    measurer: &dyn TextMeasurer,
    boxed: &mut LayoutBox,
) -> f32 {
    let mut cursor_y = content_y;
    let mut inline: Vec<(String, ComputedStyle, Option<String>)> = Vec::new();

    for child in &el.children {
        match child {
            Dom::Text(text) if !text.trim().is_empty() => {
                inline.push((text.clone(), style.clone(), None));
            }
            Dom::Element(child_el) => {
                let child_id = *next_id;
                let child_style = style_of(map, child_id);
                if child_style.display == "none" {
                    *next_id += 1;
                    skip_ids(child_el, next_id);
                    continue;
                }
                if child_style.display == "inline"
                    || child_el.tag == "img" && child_style.display != "block"
                {
                    collect_inline(child_el, &child_style, map, next_id, &mut inline);
                    continue;
                }
                // Absolutely positioned or visibility:hidden children
                // overlay the flow instead of advancing it (closed
                // dropdowns, menus, badges).
                if child_style.position == "absolute"
                    || child_style.position == "fixed"
                    || child_style.visibility == "hidden"
                {
                    let overlay = layout_element(
                        child_el,
                        &child_style,
                        map,
                        next_id,
                        content_w,
                        content_x,
                        cursor_y,
                        measurer,
                    );
                    boxed.children.push(overlay);
                    continue;
                }
                // Flush inline content before the block child.
                if !inline.is_empty() {
                    cursor_y += layout_inline(
                        &mut inline,
                        style,
                        content_w,
                        content_x,
                        cursor_y,
                        measurer,
                        boxed,
                    );
                }
                let margin_top = child_style.margin.top.resolve(content_w);
                let mut child_box = layout_element(
                    child_el,
                    &child_style,
                    map,
                    next_id,
                    content_w,
                    content_x,
                    cursor_y,
                    measurer,
                );
                // Inline-level boxes (inline-flex, inline-block) shrink
                // to their content instead of filling the line.
                if matches!(child_style.display.as_str(), "inline-flex" | "inline-block")
                    && matches!(child_style.width, Length::Auto)
                {
                    child_box.width = content_width(&child_box).max(0.0);
                }
                cursor_y +=
                    margin_top + child_box.height + child_style.margin.bottom.resolve(content_w);
                boxed.children.push(child_box);
            }
            _ => {}
        }
    }
    if !inline.is_empty() {
        cursor_y += layout_inline(
            &mut inline,
            style,
            content_w,
            content_x,
            cursor_y,
            measurer,
            boxed,
        );
    }
    cursor_y - content_y
}

fn skip_ids(el: &Element, next_id: &mut usize) {
    for child in &el.children {
        if let Dom::Element(child_el) = child {
            *next_id += 1;
            skip_ids(child_el, next_id);
        }
    }
}

fn collect_inline(
    el: &Element,
    style: &ComputedStyle,
    map: &mut HashMap<usize, ComputedStyle>,
    next_id: &mut usize,
    out: &mut Vec<(String, ComputedStyle, Option<String>)>,
) {
    *next_id += 1;
    let href = el.attr("href").map(str::to_string);
    for child in &el.children {
        match child {
            Dom::Text(text) => out.push((text.clone(), style.clone(), href.clone())),
            Dom::Element(child_el) => {
                let child_style = style_of(map, *next_id);
                if child_style.display == "none" {
                    skip_ids(child_el, next_id);
                    continue;
                }
                collect_inline(child_el, &child_style, map, next_id, out);
            }
            _ => {}
        }
    }
}

fn layout_inline(
    inline: &mut Vec<(String, ComputedStyle, Option<String>)>,
    container_style: &ComputedStyle,
    content_w: f32,
    content_x: f32,
    start_y: f32,
    measurer: &dyn TextMeasurer,
    boxed: &mut LayoutBox,
) -> f32 {
    // Split into words, keeping style + href per word.
    struct Word {
        text: String,
        style: ComputedStyle,
        href: Option<String>,
        width: f32,
    }
    let mut words: Vec<Word> = Vec::new();
    for (text, style, href) in inline.drain(..) {
        for word in text.split_whitespace() {
            words.push(Word {
                text: word.to_string(),
                style: style.clone(),
                href: href.clone(),
                width: measurer.measure(word, style.font_size, style.bold),
            });
        }
    }
    let mut y = start_y;
    let mut line: Vec<Word> = Vec::new();
    let mut line_width = 0.0f32;
    let mut flush = |line: &mut Vec<Word>, line_width: f32, y: &mut f32| {
        if line.is_empty() {
            return;
        }
        let font_size = line
            .iter()
            .map(|w| w.style.font_size)
            .fold(0.0f32, f32::max);
        let line_height = font_size * container_style.line_height.max(1.2);
        let offset = match container_style.text_align.as_str() {
            "center" => (content_w - line_width).max(0.0) / 2.0,
            "right" => (content_w - line_width).max(0.0),
            _ => 0.0,
        };
        let mut x = content_x + offset;
        for word in line.drain(..) {
            boxed.text_runs.push(TextRun {
                text: word.text.clone(),
                x,
                y: *y,
                width: word.width,
                font_size: word.style.font_size,
                bold: word.style.bold,
                italic: word.style.italic,
                // Gradient-clipped text is `color: transparent` in
                // the CSS; paint it in the gradient's first stop
                // instead of invisible.
                color: if word.style.clip_text {
                    word.style.text_gradient_color.unwrap_or(word.style.color)
                } else {
                    word.style.color
                },
                href: word.href.clone(),
            });
            x += word.width + measurer.measure(" ", word.style.font_size, word.style.bold);
        }
        *y += line_height;
        let _ = line_width;
    };
    for word in words {
        let space = measurer.measure(" ", word.style.font_size, word.style.bold);
        if !line.is_empty() && line_width + space + word.width > content_w {
            flush(&mut line, line_width, &mut y);
            line_width = 0.0;
        }
        line_width += if line.is_empty() {
            word.width
        } else {
            space + word.width
        };
        line.push(word);
    }
    flush(&mut line, line_width, &mut y);
    y - start_y
}

fn layout_flex(
    el: &Element,
    style: &ComputedStyle,
    map: &mut HashMap<usize, ComputedStyle>,
    next_id: &mut usize,
    content_w: f32,
    content_x: f32,
    content_y: f32,
    measurer: &dyn TextMeasurer,
    boxed: &mut LayoutBox,
) -> f32 {
    let gap = style.gap.resolve(content_w);
    let row = style.flex_direction != "column";
    // Direct text in a flex container becomes text runs.
    let mut inline: Vec<(String, ComputedStyle, Option<String>)> = Vec::new();
    for child in &el.children {
        if let Dom::Text(text) = child {
            if !text.trim().is_empty() {
                inline.push((text.clone(), style.clone(), None));
            }
        }
    }
    if !inline.is_empty() {
        layout_inline(
            &mut inline,
            style,
            content_w,
            content_x,
            content_y,
            measurer,
            boxed,
        );
    }
    let mut children: Vec<LayoutBox> = Vec::new();
    let mut overlays: Vec<LayoutBox> = Vec::new();
    for child in &el.children {
        if let Dom::Element(child_el) = child {
            let child_id = *next_id;
            let child_style = style_of(map, child_id);
            if child_style.display == "none"
                || child_style.position == "absolute"
                || child_style.position == "fixed"
                || child_style.visibility == "hidden"
            {
                if child_style.display == "none" {
                    *next_id += 1;
                    skip_ids(child_el, next_id);
                } else {
                    overlays.push(layout_element(
                        child_el,
                        &child_style,
                        map,
                        next_id,
                        content_w,
                        content_x,
                        content_y,
                        measurer,
                    ));
                }
                continue;
            }
            children.push(layout_element(
                child_el,
                &child_style,
                map,
                next_id,
                content_w,
                content_x,
                content_y,
                measurer,
            ));
        }
    }
    if row {
        // Shrink-to-fit: auto-width flex items hug their content.
        for child in &mut children {
            if matches!(child.style.width, Length::Auto) {
                child.width = content_width(child).max(0.0);
            }
        }
        let total_w: f32 = children.iter().map(|c| c.width).sum::<f32>()
            + gap * children.len().saturating_sub(1) as f32;
        let start_x = match style.justify_content.as_str() {
            "center" => content_x + (content_w - total_w).max(0.0) / 2.0,
            "flex-end" | "right" => content_x + (content_w - total_w).max(0.0),
            _ => content_x,
        };
        // Direct text runs were laid out left-aligned; apply
        // justify-content to them as well (buttons, centered links).
        if !boxed.text_runs.is_empty() {
            let text_right = boxed
                .text_runs
                .iter()
                .map(|r| r.x + r.width)
                .fold(f32::MIN, f32::max)
                - content_x;
            let text_off = match style.justify_content.as_str() {
                "center" => (content_w - text_right).max(0.0) / 2.0,
                "flex-end" | "right" => (content_w - text_right).max(0.0),
                _ => 0.0,
            };
            if text_off != 0.0 {
                for run in &mut boxed.text_runs {
                    run.x += text_off;
                }
            }
        }
        let mut x = start_x;
        let mut max_h = 0.0f32;
        for (i, child) in children.iter_mut().enumerate() {
            let new_x = x + i as f32 * gap;
            shift_box(child, new_x - child.x, 0.0);
            max_h = max_h.max(child.height);
            x += child.width;
        }
        boxed.children = children;
        boxed.children.extend(overlays);
        max_h
    } else {
        let mut y = content_y;
        let mut total_h = 0.0f32;
        for child in &mut children {
            shift_box(child, 0.0, y - child.y);
            y += child.height + gap;
            total_h += child.height + gap;
        }
        boxed.children = children;
        boxed.children.extend(overlays);
        total_h - gap
    }
}

/// Shift a whole subtree by (dx, dy). Children are laid out at a
/// provisional position and repositioned afterwards (flex/grid),
/// so descendants and text runs must move with their parent.
fn shift_box(box_: &mut LayoutBox, dx: f32, dy: f32) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    box_.x += dx;
    box_.y += dy;
    for run in &mut box_.text_runs {
        run.x += dx;
        run.y += dy;
    }
    for child in &mut box_.children {
        shift_box(child, dx, dy);
    }
}

/// Rightmost in-flow content edge of a box, relative to the box's
/// x. Absolutely positioned children (dropdown menus, badges) are
/// out of flow and must not widen their parent. Measured from text
/// runs and leaf boxes, not from child box widths (which were set
/// from the available width, not the content).
fn content_width(box_: &LayoutBox) -> f32 {
    let mut right = 0.0f32;
    for run in &box_.text_runs {
        right = right.max(run.x + run.width - box_.x);
    }
    for child in &box_.children {
        if child.style.position == "absolute" || child.style.position == "fixed" {
            continue;
        }
        if child.children.is_empty() && child.text_runs.is_empty() {
            // Leaf box (image, svg): its width is its content.
            right = right.max(child.x + child.width - box_.x);
        } else {
            // Recurse: the child's own content right edge, shifted
            // by the child's offset from this box.
            right = right.max(child.x - box_.x + content_width(child));
        }
    }
    right
}

fn layout_grid(
    el: &Element,
    style: &ComputedStyle,
    map: &mut HashMap<usize, ComputedStyle>,
    next_id: &mut usize,
    content_w: f32,
    content_x: f32,
    content_y: f32,
    measurer: &dyn TextMeasurer,
    boxed: &mut LayoutBox,
) -> f32 {
    let gap = style.gap.resolve(content_w);
    let columns = if style.grid_columns.is_empty() {
        vec![Length::Pct(100.0)]
    } else {
        style.grid_columns.clone()
    };
    let col_widths: Vec<f32> = columns.iter().map(|c| c.resolve(content_w)).collect();
    let mut children: Vec<LayoutBox> = Vec::new();
    let mut col_idx = 0usize;
    for child in &el.children {
        if let Dom::Element(child_el) = child {
            let child_id = *next_id;
            let child_style = style_of(map, child_id);
            if child_style.display == "none" {
                *next_id += 1;
                skip_ids(child_el, next_id);
                continue;
            }
            let w = col_widths
                .get(col_idx % columns.len())
                .copied()
                .unwrap_or(content_w);
            col_idx += 1;
            children.push(layout_element(
                child_el,
                &child_style,
                map,
                next_id,
                w,
                content_x,
                content_y,
                measurer,
            ));
        }
    }
    let mut y = content_y;
    for row in children.chunks_mut(columns.len()) {
        let row_h = row.iter().map(|c| c.height).fold(0.0f32, f32::max);
        let mut x = content_x;
        for (col_idx, child) in row.iter_mut().enumerate() {
            shift_box(child, x - child.x, y - child.y);
            x += col_widths.get(col_idx).copied().unwrap_or(0.0) + gap;
        }
        y += row_h + gap;
    }
    boxed.children = children;
    (y - content_y).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::css::parse_stylesheet;
    use crate::engine::dom::parse_document;
    use crate::engine::style::compute_styles;

    fn render(html: &str, css: &str) -> Layout {
        let (_, root) = parse_document(html);
        let sheet = parse_stylesheet(css);
        let styles = compute_styles(&root, &sheet, 800.0);
        layout_document(&root, &styles, 800.0, &ApproxMeasurer)
    }

    #[test]
    fn block_children_stack() {
        let layout = render(
            "<body><div class=\"a\">one</div><div class=\"b\">two</div></body>",
            ".a { height: 40px } .b { height: 30px }",
        );
        assert_eq!(layout.root.children.len(), 2);
        assert_eq!(layout.root.children[0].height, 40.0);
        assert_eq!(layout.root.children[1].y, 40.0);
    }

    #[test]
    fn flex_row_places_side_by_side() {
        let layout = render(
            "<body><div class=\"row\"><div class=\"c\">A</div><div class=\"c\">B</div></div></body>",
            ".row { display: flex } .c { width: 100px; height: 20px }",
        );
        let row = &layout.root.children[0];
        assert_eq!(row.children[0].x, 0.0);
        assert_eq!(row.children[1].x, 100.0);
    }
}
