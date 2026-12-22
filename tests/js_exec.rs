#![cfg(feature = "js")]
use liqiud::engine::{dom::parse_document, js::run_scripts};

#[test]
fn script_mutates_dom() {
    let html = r#"<html><head><title>T</title></head><body>
      <div id="target">before</div>
      <p class="note">old</p>
      <script>
        document.getElementById('target').textContent = 'changed by JS';
        var notes = document.querySelectorAll('.note');
        notes[0].textContent = 'new note';
        var el = document.querySelector('#target');
        el.setAttribute('data-ran', 'yes');
        el.className = 'done';
      </script>
    </body></html>"#;
    let (_, mut dom) = parse_document(html);
    run_scripts(&mut dom, "https://example.com/");
    fn find_by_id<'a>(el: &'a liqiud::engine::dom::Element, id: &str) -> Option<&'a liqiud::engine::dom::Element> {
        if el.attr("id") == Some(id) { return Some(el); }
        for c in &el.children {
            if let liqiud::engine::dom::Dom::Element(e) = c {
                if let Some(f) = find_by_id(e, id) { return Some(f); }
            }
        }
        None
    }
    let target = find_by_id(&dom, "target").expect("target element");
    assert_eq!(target.attr("id"), Some("target"));
    assert_eq!(target.attr("data-ran"), Some("yes"));
    assert_eq!(target.attr("class"), Some("done"));
    let text: String = target.children.iter().filter_map(|c| {
        if let liqiud::engine::dom::Dom::Text(t) = c { Some(t.clone()) } else { None }
    }).collect();
    assert_eq!(text, "changed by JS");
}
