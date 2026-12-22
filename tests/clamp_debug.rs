use liqiud::engine::{css::parse_stylesheet, dom::parse_document, style::compute_styles};

#[test]
fn hero_title_clamp() {
    let css = ".bu-hero-title{margin:0 0 18px;font-size:clamp(34px, 4.7vw, 56px);line-height:1.08;display:flex;flex-direction:column}";
    let sheet = parse_stylesheet(css);
    eprintln!("rules parsed: {}", sheet.rules.len());
    for r in &sheet.rules {
        eprintln!("  rule decls: {:?}", r.declarations);
    }
    let (_, doc) = parse_document(
        "<html><body><h1 class=\"bu-hero-title\"><span>Hi</span></h1></body></html>",
    );
    let styles = compute_styles(&doc, &sheet, 1100.0);
    for (id, s) in &styles {
        eprintln!("id={} font_size={} display={}", id, s.font_size, s.display);
    }
    let h1 = styles.iter().find(|(_, s)| s.font_size > 30.0);
    assert!(
        h1.is_some(),
        "h1 should get clamp() font-size ~51.7, got {:?}",
        styles
            .iter()
            .map(|(i, s)| (*i, s.font_size))
            .collect::<Vec<_>>()
    );
}
