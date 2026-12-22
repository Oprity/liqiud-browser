use liqiud::engine::{css::parse_stylesheet, dom::parse_document, style::compute_styles};

#[test]
fn min_calc_width() {
    let css = ".wrap{width:min(1180px,calc(100% - 40px));margin-inline:auto}";
    let sheet = parse_stylesheet(css);
    let (_, doc) = parse_document("<html><body><div class=\"wrap\">x</div></body></html>");
    let styles = compute_styles(&doc, &sheet, 1900.0);
    for (id, s) in &styles {
        eprintln!(
            "id={} width={:?} margin={:?}",
            id,
            s.width,
            (s.margin.left, s.margin.right)
        );
    }
    let wrap = styles.iter().find(|(_, s)| matches!(s.width, liqiud::engine::style::Length::Px(w) if (w - 1180.0).abs() < 1.0));
    assert!(wrap.is_some(), "expected width 1180px from min()");
}
