use liqiud::engine::{css::parse_stylesheet, dom::parse_document, style::compute_styles};

#[test]
fn hero_grid_columns() {
    let css = ".bu-hero-split{display:grid;grid-template-columns:minmax(0,1.05fr) minmax(0,1fr);gap:44px}";
    let sheet = parse_stylesheet(css);
    eprintln!("rules: {}", sheet.rules.len());
    let (_, doc) = parse_document(
        "<html><body><div class=\"bu-hero-split\"><div>A</div><div>B</div></div></body></html>",
    );
    let styles = compute_styles(&doc, &sheet, 1100.0);
    for (id, s) in &styles {
        eprintln!(
            "id={} display={} grid_columns={:?}",
            id, s.display, s.grid_columns
        );
    }
    let grid = styles.iter().find(|(_, s)| s.display == "grid").unwrap();
    assert_eq!(grid.1.grid_columns.len(), 2, "expected 2 grid columns");
}
