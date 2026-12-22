use liqiud::engine::style::Length;

#[test]
fn min_calc_parse() {
    eprintln!(
        "min: {:?}",
        Length::parse_with_viewport("min(1180px,calc(100% - 40px))", 1900.0)
    );
    eprintln!(
        "calc: {:?}",
        Length::parse_with_viewport("calc(100% - 40px)", 1900.0)
    );
    eprintln!(
        "plain min: {:?}",
        Length::parse_with_viewport("min(1180px, 900px)", 1900.0)
    );
    assert_eq!(
        Length::parse_with_viewport("min(1180px,calc(100% - 40px))", 1900.0),
        Some(Length::Px(1180.0))
    );
}
