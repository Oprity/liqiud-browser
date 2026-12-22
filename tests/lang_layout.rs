use liqiud::engine::{
    css::parse_stylesheet,
    dom::parse_document,
    layout::{TextMeasurer, layout_document},
    style::compute_styles,
};

struct Approx;
impl TextMeasurer for Approx {
    fn measure(&self, text: &str, font_size: f32, _bold: bool) -> f32 {
        text.chars().count() as f32 * font_size * 0.5
    }
}

#[test]
fn lang_menu_height() {
    let css = ".lang-menu{position:relative;display:inline-flex;align-items:center}.lang-dropdown{position:absolute;top:calc(100% + 10px);width:430px;opacity:0;visibility:hidden}.lang-dropdown .lang-list{display:block}";
    let sheet = parse_stylesheet(css);
    let (_, doc) = parse_document(
        "<html><body><div class=\"lang-menu\"><button>EN</button><div class=\"lang-dropdown\"><div class=\"lang-list\"><a>English</a><a>Arabic</a></div></div></div></body></html>",
    );
    let styles = compute_styles(&doc, &sheet, 1900.0);
    for (id, s) in &styles {
        eprintln!(
            "STYLE id={} display={} position={} visibility={} width={:?}",
            id, s.display, s.position, s.visibility, s.width
        );
    }
    let layout = layout_document(&doc, &styles, 1900.0, &Approx);
    fn print(b: &liqiud::engine::layout::LayoutBox, depth: usize) {
        eprintln!(
            "{}{} x={} y={} w={} h={} display={} position={} visibility={}",
            "  ".repeat(depth),
            b.tag,
            b.x,
            b.y,
            b.width,
            b.height,
            b.style.display,
            b.style.position,
            b.style.visibility
        );
        for c in &b.children {
            print(c, depth + 1);
        }
    }
    print(&layout.root, 0);
    let menu = &layout.root.children[0];
    assert!(
        menu.height < 100.0,
        "lang-menu height should be ~36, got {}",
        menu.height
    );
}
