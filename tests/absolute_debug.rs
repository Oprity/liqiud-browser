use liqiud::engine::{css::parse_stylesheet, dom::parse_document, style::compute_styles};

#[test]
fn lang_dropdown_absolute() {
    let css = ".lang-menu{position:relative;display:inline-flex;align-items:center}.lang-dropdown{position:absolute;top:calc(100% + 10px);width:430px}";
    let sheet = parse_stylesheet(css);
    let (_, doc) = parse_document("<html><body><div class=\"lang-menu\"><button>EN</button><div class=\"lang-dropdown\"><a>English</a></div></div></body></html>");
    let styles = compute_styles(&doc, &sheet, 1900.0);
    for (id, s) in &styles {
        eprintln!("id={} display={} position={} width={:?}", id, s.display, s.position, s.width);
    }
    assert!(styles.iter().any(|(_, s)| s.position == "absolute"), "dropdown should be absolute");
}
