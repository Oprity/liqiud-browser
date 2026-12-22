use liqiud::engine::dom::{Dom, Element};
use liqiud::engine::layout::TextMeasurer;
use liqiud::engine::{compute_styles, layout_document, load};

struct Approx;
impl TextMeasurer for Approx {
    fn measure(&self, text: &str, font_size: f32, _bold: bool) -> f32 {
        text.chars().count() as f32 * font_size * 0.5
    }
}

fn find_by_class<'a>(el: &'a Element, cls: &str) -> Option<&'a Element> {
    if el
        .attr("class")
        .map_or(false, |c| c.split_whitespace().any(|p| p == cls))
    {
        return Some(el);
    }
    for child in &el.children {
        if let Dom::Element(c) = child {
            if let Some(found) = find_by_class(c, cls) {
                return Some(found);
            }
        }
    }
    None
}

#[test]
fn nav_menu_style() {
    let page = load("https://botuptime.net/").unwrap();
    let styles = compute_styles(&page.dom, &page.css, 1475.0);
    // Ids are preorder; find the element and its preorder index.
    fn preorder<'a>(el: &'a Element, target: &'a Element, counter: &mut usize) -> Option<usize> {
        let my = *counter;
        *counter += 1;
        if std::ptr::eq(el, target) {
            return Some(my);
        }
        for child in &el.children {
            if let Dom::Element(c) = child {
                if let Some(found) = preorder(c, target, counter) {
                    return Some(found);
                }
            }
        }
        None
    }
    for cls in ["nav-dd-menu", "nav-hosting-menu"] {
        let el = find_by_class(&page.dom, cls).expect(cls);
        let mut counter = 0;
        let id = preorder(&page.dom, el, &mut counter).unwrap();
        let style = styles.iter().find(|(i, _)| *i == id).unwrap().1.clone();
        println!(
            "{cls}: id={id} position={:?} display={:?} visibility={:?}",
            style.position, style.display, style.visibility
        );
    }
    let layout = layout_document(&page.dom, &styles, 1475.0, &Approx);
    fn dump(box_: &liqiud::engine::layout::LayoutBox, depth: usize) {
        println!(
            "{}{} x={} y={} w={} h={} pos={} vis={}",
            "  ".repeat(depth),
            box_.tag,
            box_.x,
            box_.y,
            box_.width,
            box_.height,
            box_.style.position,
            box_.style.visibility
        );
        for c in &box_.children {
            dump(c, depth + 1);
        }
    }
    dump(&layout.root, 0);
}
