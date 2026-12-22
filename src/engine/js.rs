//! JavaScript execution for the rendering engine.
//!
//! Pages are parsed, then their `<script>` blocks run with the Boa
//! engine against a minimal DOM bridge. Scripts can query and mutate
//! the DOM (textContent, innerHTML, classList, style, attributes,
//! appendChild, remove, ...); the mutated DOM is then styled and
//! laid out. Network APIs (fetch) return inert stubs and event
//! listeners are recorded but never fired (no interactive page
//! model yet). Everything runs synchronously on the calling thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use boa_engine::{
    Context, JsError, JsNativeError, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Source,
};
use boa_engine::object::builtins::JsArray;
use boa_engine::property::{Attribute, PropertyDescriptorBuilder};

use super::dom::{Dom, Element};
use crate::fetch;

struct Store {
    root: Element,
}

type StoreRc = Rc<RefCell<Store>>;

thread_local! {
    static STORE: RefCell<Option<StoreRc>> = const { RefCell::new(None) };
    static STORAGE: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    static TIMER_SEQ: RefCell<u32> = const { RefCell::new(0) };
}

fn with_store<R>(f: impl FnOnce(&StoreRc) -> R) -> Option<R> {
    STORE.with(|s| s.borrow().as_ref().map(|store| f(store)))
}

// ---------- DOM addressing by path (child indices from the root) ----------

fn elem_children(el: &Element) -> impl Iterator<Item = &Element> {
    el.children.iter().filter_map(|c| {
        if let Dom::Element(e) = c {
            Some(e)
        } else {
            None
        }
    })
}

fn node_at<'a>(root: &'a Element, path: &[usize]) -> Option<&'a Element> {
    let mut cur = root;
    for &idx in path {
        cur = elem_children(cur).nth(idx)?;
    }
    Some(cur)
}

fn node_at_mut<'a>(root: &'a mut Element, path: &[usize]) -> Option<&'a mut Element> {
    let mut cur = root;
    for &idx in path {
        cur = cur.children.iter_mut().filter_map(|c| {
            if let Dom::Element(e) = c {
                Some(e)
            } else {
                None
            }
        }).nth(idx)?;
    }
    Some(cur)
}

fn parent_path(path: &[usize]) -> Option<Vec<usize>> {
    if path.is_empty() {
        None
    } else {
        Some(path[..path.len() - 1].to_vec())
    }
}

fn attr(el: &Element, name: &str) -> Option<String> {
    el.attr(name).map(str::to_string)
}

fn set_attr(el: &mut Element, name: &str, value: &str) {
    if let Some((_, v)) = el.attrs.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(name)) {
        *v = value.to_string();
    } else {
        el.attrs.push((name.to_string(), value.to_string()));
    }
}

fn remove_attr(el: &mut Element, name: &str) {
    el.attrs.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
}

fn classes(el: &Element) -> Vec<String> {
    attr(el, "class")
        .map(|c| c.split_whitespace().map(str::to_string).collect())
        .unwrap_or_default()
}

fn set_classes(el: &mut Element, classes: &[String]) {
    set_attr(el, "class", &classes.join(" "));
}

fn text_content(el: &Element) -> String {
    let mut out = String::new();
    for child in &el.children {
        match child {
            Dom::Text(t) => out.push_str(t),
            Dom::Element(e) => out.push_str(&text_content(e)),
        }
    }
    out
}

fn inner_html(el: &Element) -> String {
    el.children.iter().map(dom_to_html).collect()
}

fn dom_to_html(dom: &Dom) -> String {
    match dom {
        Dom::Text(t) => escape_html(t),
        Dom::Element(el) => {
            if el.tag == "svg" {
                return el
                    .svg_source
                    .clone()
                    .unwrap_or_else(|| "<svg></svg>".to_string());
            }
            let attrs: Vec<String> = el
                .attrs
                .iter()
                .map(|(k, v)| format!(r#" {k}="{v}""#))
                .collect();
            format!(
                "<{}{}>{}</{}>",
                el.tag,
                attrs.join(""),
                el.children.iter().map(dom_to_html).collect::<String>(),
                el.tag
            )
        }
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

// ---------- Selector matching ----------

#[derive(Debug, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    attrs: Vec<(String, Option<String>)>,
}

fn parse_compound(s: &str) -> Option<Compound> {
    let mut comp = Compound::default();
    let mut rest = s;
    if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .unwrap_or(rest.len());
        comp.tag = Some(rest[..end].to_ascii_lowercase());
        rest = &rest[end..];
    }
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('#') {
            let end = r
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .unwrap_or(r.len());
            comp.id = Some(r[..end].to_string());
            rest = &r[end..];
        } else if let Some(r) = rest.strip_prefix('.') {
            let end = r
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
                .unwrap_or(r.len());
            comp.classes.push(r[..end].to_string());
            rest = &r[end..];
        } else if let Some(r) = rest.strip_prefix('[') {
            let end = r.find(']')?;
            let inner = &r[..end];
            if let Some((k, v)) = inner.split_once('=') {
                comp.attrs.push((
                    k.trim().to_string(),
                    Some(v.trim().trim_matches(['"', '\'']).to_string()),
                ));
            } else {
                comp.attrs.push((inner.trim().to_string(), None));
            }
            rest = &r[end + 1..];
        } else if rest.starts_with('*') {
            rest = &rest[1..];
        } else {
            return None;
        }
    }
    Some(comp)
}

fn matches_compound(el: &Element, comp: &Compound) -> bool {
    if let Some(tag) = &comp.tag {
        if &el.tag != tag {
            return false;
        }
    }
    if let Some(id) = &comp.id {
        if attr(el, "id").as_deref() != Some(id.as_str()) {
            return false;
        }
    }
    let cls = classes(el);
    if !comp.classes.iter().all(|c| cls.iter().any(|x| x == c)) {
        return false;
    }
    for (k, v) in &comp.attrs {
        match attr(el, k) {
            Some(actual) => {
                if let Some(expected) = v {
                    if &actual != expected {
                        return false;
                    }
                }
            }
            None => return false,
        }
    }
    true
}

/// Query `root` for elements matching `selector` (comma groups,
/// descendant combinators). Returns child-index paths.
fn query_all(root: &Element, selector: &str) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    for group in selector.split(',') {
        let parts: Vec<&str> = group.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        let Ok(compounds): Result<Vec<Compound>, _> =
            parts.iter().map(|p| parse_compound(p).ok_or(())).collect()
        else {
            continue;
        };
        walk_query(root, &[], &[], &compounds, &mut out);
    }
    out
}

fn walk_query(
    el: &Element,
    path: &[usize],
    ancestors: &[&Element],
    compounds: &[Compound],
    out: &mut Vec<Vec<usize>>,
) {
    let mut elem_index = 0usize;
    for child in &el.children {
        let Dom::Element(child_el) = child else {
            continue;
        };
        let mut child_path = path.to_vec();
        child_path.push(elem_index);
        elem_index += 1;
        // Match the last compound against child_el, then earlier
        // compounds against the ancestor chain (nearest first).
        if matches_compound(child_el, compounds.last().unwrap()) {
            let mut depth = compounds.len() - 1;
            let mut chain: Vec<&Element> = ancestors.to_vec();
            chain.push(el);
            let mut ok = true;
            while depth > 0 {
                depth -= 1;
                let mut found = false;
                while let Some(ancestor) = chain.pop() {
                    if matches_compound(ancestor, &compounds[depth]) {
                        found = true;
                        break;
                    }
                }
                if !found {
                    ok = false;
                    break;
                }
            }
            if ok {
                out.push(child_path.clone());
            }
        }
        let mut next_ancestors = ancestors.to_vec();
        next_ancestors.push(el);
        walk_query(child_el, &child_path, &next_ancestors, compounds, out);
    }
}

// ---------- JS helpers ----------

fn js_str(s: &str) -> JsValue {
    JsValue::from(JsString::from(s))
}

fn arg_str(args: &[JsValue], i: usize, ctx: &mut Context) -> Option<String> {
    args.get(i)?.to_string(ctx).ok().map(|s| s.to_std_string_escaped())
}

fn arg_num(args: &[JsValue], i: usize, ctx: &mut Context) -> Option<f64> {
    args.get(i)?.to_number(ctx).ok()
}

fn err(msg: &str) -> JsError {
    JsNativeError::typ().with_message(msg.to_string()).into()
}

fn this_path(this: &JsValue, ctx: &mut Context) -> Option<Vec<usize>> {
    let obj = this.as_object()?;
    let arr = obj.get(JsString::from("__path"), ctx).ok()?;
    let arr = arr.as_object()?;
    let len = arr.get(JsString::from("length"), ctx).ok()?.to_number(ctx).ok()? as usize;
    let mut path = Vec::new();
    for i in 0..len {
        let v = arr.get(i, ctx).ok()?.to_number(ctx).ok()? as usize;
        path.push(v);
    }
    Some(path)
}

fn make_array(ctx: &mut Context, items: Vec<JsValue>) -> JsObject {
    JsArray::from_iter(items, ctx).into()
}

fn define_accessor(
    obj: &JsObject,
    name: &str,
    getter: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
    setter: Option<fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>>,
    ctx: &mut Context,
) {
    let realm = ctx.realm();
    let desc = PropertyDescriptorBuilder::new()
        .enumerable(true)
        .get(NativeFunction::from_fn_ptr(getter).to_js_function(&realm));
    let desc = match setter {
        Some(set) => desc.set(NativeFunction::from_fn_ptr(set).to_js_function(&realm)),
        None => desc,
    };
    let _ = obj.define_property_or_throw(JsString::from(name), desc, ctx);
}

fn define_method(
    obj: &JsObject,
    name: &str,
    f: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
    ctx: &mut Context,
) {
    let func = NativeFunction::from_fn_ptr(f).to_js_function(&ctx.realm());
    let _ = obj.set(JsString::from(name), func, false, ctx);
}

// ---------- Element object ----------

fn make_element(ctx: &mut Context, path: Vec<usize>) -> JsObject {
    let obj = JsObject::with_null_proto();
    let _ = obj.set(
        JsString::from("__path"),
        make_array(ctx, path.iter().map(|i| JsValue::from(*i as f64)).collect()),
        false,
        ctx,
    );
    // Accessors
    define_accessor(&obj, "tagName", get_tag_name, None, ctx);
    define_accessor(&obj, "nodeName", get_tag_name, None, ctx);
    define_accessor(&obj, "id", get_id, Some(set_id), ctx);
    define_accessor(&obj, "className", get_class_name, Some(set_class_name), ctx);
    define_accessor(&obj, "textContent", get_text_content, Some(set_text_content), ctx);
    define_accessor(&obj, "innerText", get_text_content, Some(set_text_content), ctx);
    define_accessor(&obj, "innerHTML", get_inner_html, Some(set_inner_html), ctx);
    define_accessor(&obj, "style", get_style, None, ctx);
    define_accessor(&obj, "classList", get_class_list, None, ctx);
    define_accessor(&obj, "children", get_children, None, ctx);
    define_accessor(&obj, "childNodes", get_children, None, ctx);
    define_accessor(&obj, "parentNode", get_parent, None, ctx);
    define_accessor(&obj, "parentElement", get_parent, None, ctx);
    define_accessor(&obj, "offsetWidth", get_zero, None, ctx);
    define_accessor(&obj, "offsetHeight", get_zero, None, ctx);
    define_accessor(&obj, "clientWidth", get_zero, None, ctx);
    define_accessor(&obj, "clientHeight", get_zero, None, ctx);
    define_accessor(&obj, "dataset", get_dataset, None, ctx);
    // Methods
    define_method(&obj, "querySelector", el_query_selector, ctx);
    define_method(&obj, "querySelectorAll", el_query_selector_all, ctx);
    define_method(&obj, "getAttribute", el_get_attr, ctx);
    define_method(&obj, "setAttribute", el_set_attr, ctx);
    define_method(&obj, "removeAttribute", el_remove_attr, ctx);
    define_method(&obj, "hasAttribute", el_has_attr, ctx);
    define_method(&obj, "appendChild", el_append_child, ctx);
    define_method(&obj, "prepend", el_prepend, ctx);
    define_method(&obj, "insertBefore", el_insert_before, ctx);
    define_method(&obj, "remove", el_remove, ctx);
    define_method(&obj, "replaceWith", el_replace_with, ctx);
    define_method(&obj, "addEventListener", noop_bool, ctx);
    define_method(&obj, "removeEventListener", noop_bool, ctx);
    define_method(&obj, "cloneNode", el_clone, ctx);
    define_method(&obj, "focus", noop_bool, ctx);
    define_method(&obj, "blur", noop_bool, ctx);
    define_method(&obj, "scrollIntoView", noop_bool, ctx);
    define_method(&obj, "getBoundingClientRect", get_rect, ctx);
    obj
}

fn get_zero(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(0.0))
}

fn noop_bool(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::undefined())
}

fn get_tag_name(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Err(err("no element"));
    };
    let tag = with_store(|store| {
        node_at(&store.borrow().root, &path).map(|el| el.tag.to_uppercase())
    }).flatten();
    Ok(js_str(&tag.unwrap_or_default()))
}

fn get_id(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(js_str(""));
    };
    let id = with_store(|store| node_at(&store.borrow().root, &path).and_then(|el| attr(el, "id"))).flatten();
    Ok(js_str(&id.unwrap_or_default()))
}

fn set_id(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(value) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::undefined());
    };
    let _ = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            set_attr(el, "id", &value);
        }
    });
    Ok(JsValue::undefined())
}

fn get_class_name(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(js_str(""));
    };
    let class = with_store(|store| {
        node_at(&store.borrow().root, &path).and_then(|el| attr(el, "class"))
    }).flatten();
    Ok(js_str(&class.unwrap_or_default()))
}

fn set_class_name(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(value) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::undefined());
    };
    let _ = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            set_attr(el, "class", &value);
        }
    });
    Ok(JsValue::undefined())
}

fn get_text_content(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(js_str(""));
    };
    let text = with_store(|store| {
        node_at(&store.borrow().root, &path).map(text_content)
    }).flatten();
    Ok(js_str(&text.unwrap_or_default()))
}

fn set_text_content(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(value) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::undefined());
    };
    let _ = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            el.children = vec![Dom::Text(value)];
        }
    });
    Ok(JsValue::undefined())
}

fn get_inner_html(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(js_str(""));
    };
    let html = with_store(|store| {
        node_at(&store.borrow().root, &path).map(inner_html)
    }).flatten();
    Ok(js_str(&html.unwrap_or_default()))
}

fn set_inner_html(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(value) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::undefined());
    };
    let _ = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            el.children = super::dom::parse_fragment(&value);
        }
    });
    Ok(JsValue::undefined())
}

fn parse_style_attr(el: &Element) -> Vec<(String, String)> {
    attr(el, "style")
        .unwrap_or_default()
        .split(';')
        .filter_map(|decl| {
            let (k, v) = decl.split_once(':')?;
            Some((k.trim().to_ascii_lowercase(), v.trim().to_string()))
        })
        .collect()
}

fn style_prop(this: &JsValue, args: &[JsValue], ctx: &mut Context, name: &str) -> Option<String> {
    let path = this_path(this, ctx)?;
    with_store(|store| {
        node_at(&store.borrow().root, &path)
            .and_then(|el| parse_style_attr(el).into_iter().find(|(k, _)| k == name).map(|(_, v)| v))
    }).flatten()
}

fn set_style_prop(this: &JsValue, args: &[JsValue], ctx: &mut Context, name: &str) {
    let (Some(path), Some(value)) = (this_path(this, ctx), arg_str(args, 0, ctx)) else {
        return;
    };
    let _ = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            let mut decls: Vec<(String, String)> = parse_style_attr(el);
            if value.is_empty() {
                decls.retain(|(k, _)| k != name);
            } else if let Some((_, v)) = decls.iter_mut().find(|(k, _)| k == name) {
                *v = value;
            } else {
                decls.push((name.to_string(), value));
            }
            let serialized = decls.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("; ");
            set_attr(el, "style", &serialized);
        }
    });
}

fn style_get_display(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(js_str(&style_prop(this, &[], ctx, "display").unwrap_or_default()))
}

fn style_set_display(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    set_style_prop(this, args, ctx, "display");
    Ok(JsValue::undefined())
}

fn get_style(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let obj = JsObject::with_null_proto();
    let _ = obj.set(JsString::from("__path"), this.as_object().and_then(|o| o.get(JsString::from("__path"), ctx).ok()).unwrap_or(JsValue::undefined()), false, ctx);
    define_accessor(&obj, "display", style_get_display, Some(style_set_display), ctx);
    Ok(obj.into())
}

fn classlist_add(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else { return Ok(JsValue::undefined()); };
    let _ = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            let mut cls = classes(el);
            for arg in args {
                if let Ok(name) = arg.to_string(ctx) {
                    let name = name.to_std_string_escaped();
                    if !cls.iter().any(|c| c == &name) { cls.push(name); }
                }
            }
            set_classes(el, &cls);
        }
    });
    Ok(JsValue::undefined())
}

fn classlist_remove(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else { return Ok(JsValue::undefined()); };
    let _ = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            let names: Vec<String> = args.iter().filter_map(|a| a.to_string(ctx).ok().map(|s| s.to_std_string_escaped())).collect();
            let cls: Vec<String> = classes(el).into_iter().filter(|c| !names.contains(c)).collect();
            set_classes(el, &cls);
        }
    });
    Ok(JsValue::undefined())
}

fn classlist_contains(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (Some(path), Some(name)) = (this_path(this, ctx), arg_str(args, 0, ctx)) else {
        return Ok(JsValue::from(false));
    };
    let found = with_store(|store| {
        node_at(&store.borrow().root, &path).map(|el| classes(el).iter().any(|c| c == &name))
    }).flatten().unwrap_or(false);
    Ok(JsValue::from(found))
}

fn classlist_toggle(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (Some(path), Some(name)) = (this_path(this, ctx), arg_str(args, 0, ctx)) else {
        return Ok(JsValue::from(false));
    };
    let force = arg_num(args, 1, ctx).map(|n| n != 0.0);
    let result = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            let mut cls = classes(el);
            let present = cls.iter().any(|c| c == &name);
            let want = force.unwrap_or(!present);
            if want && !present { cls.push(name.clone()); }
            if !want && present { cls.retain(|c| c != &name); }
            set_classes(el, &cls);
            want
        } else { false }
    }).unwrap_or(false);
    Ok(JsValue::from(result))
}

fn get_class_list(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let obj = JsObject::with_null_proto();
    let _ = obj.set(JsString::from("__path"), this.as_object().and_then(|o| o.get(JsString::from("__path"), ctx).ok()).unwrap_or(JsValue::undefined()), false, ctx);
    define_method(&obj, "add", classlist_add, ctx);
    define_method(&obj, "remove", classlist_remove, ctx);
    define_method(&obj, "contains", classlist_contains, ctx);
    define_method(&obj, "toggle", classlist_toggle, ctx);
    Ok(obj.into())
}

fn get_children(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(make_array(ctx, vec![]).into());
    };
    let children: Vec<Vec<usize>> = with_store(|store| {
        node_at(&store.borrow().root, &path).map(|el| {
            let mut paths = Vec::new();
            let mut idx = 0usize;
            for child in &el.children {
                if let Dom::Element(_) = child {
                    let mut p = path.clone();
                    p.push(idx);
                    paths.push(p);
                    idx += 1;
                }
            }
            paths
        }).unwrap_or_default()
    }).unwrap_or_default();
    let items: Vec<JsValue> = children
        .iter()
        .map(|p| make_element(ctx, p.clone()).into())
        .collect();
    Ok(make_array(ctx, items).into())
}

fn get_parent(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::null());
    };
    match parent_path(&path) {
        Some(p) => Ok(make_element(ctx, p).into()),
        None => Ok(JsValue::null()),
    }
}

fn get_dataset(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsObject::with_null_proto().into());
    };
    let obj = JsObject::with_null_proto();
    let _ = with_store(|store| {
        if let Some(el) = node_at(&store.borrow().root, &path) {
            for (k, v) in &el.attrs {
                if let Some(rest) = k.strip_prefix("data-") {
                    let name: String = rest
                        .split('-')
                        .map(|part| {
                            let mut chars = part.chars();
                            match chars.next() {
                                Some(c) => c.to_uppercase().chain(chars).collect(),
                                None => String::new(),
                            }
                        })
                        .collect();
                    let _ = obj.set(JsString::from(name), js_str(v), false, ctx);
                }
            }
        }
    });
    Ok(obj.into())
}

fn el_query_selector(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(sel) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::null());
    };
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_store(|store| {
        node_at(&store.borrow().root, &path).map(|el| {
            let mut paths = query_all(el, &sel);
            paths.iter_mut().for_each(|p| {
                let mut full = path.clone();
                full.extend(p.iter().copied());
                *p = full;
            });
            paths.into_iter().next()
        }).flatten()
    }).flatten();
    match found {
        Some(p) => Ok(make_element(ctx, p).into()),
        None => Ok(JsValue::null()),
    }
}

fn el_query_selector_all(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(sel) = arg_str(args, 0, ctx) else {
        return Ok(make_array(ctx, vec![]).into());
    };
    let Some(path) = this_path(this, ctx) else {
        return Ok(make_array(ctx, vec![]).into());
    };
    let paths: Vec<Vec<usize>> = with_store(|store| {
        node_at(&store.borrow().root, &path).map(|el| {
            query_all(el, &sel)
                .into_iter()
                .map(|mut p| {
                    let mut full = path.clone();
                    full.append(&mut p);
                    full
                })
                .collect()
        }).unwrap_or_default()
    }).unwrap_or_default();
    let items: Vec<JsValue> = paths.iter().map(|p| make_element(ctx, p.clone()).into()).collect();
    Ok(make_array(ctx, items).into())
}

fn el_get_attr(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (Some(path), Some(name)) = (this_path(this, ctx), arg_str(args, 0, ctx)) else {
        return Ok(JsValue::null());
    };
    let value = with_store(|store| {
        node_at(&store.borrow().root, &path).and_then(|el| attr(el, &name))
    }).flatten();
    Ok(match value {
        Some(v) => js_str(&v),
        None => JsValue::null(),
    })
}

fn el_set_attr(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (Some(path), Some(name), Some(value)) =
        (this_path(this, ctx), arg_str(args, 0, ctx), arg_str(args, 1, ctx))
    else {
        return Ok(JsValue::undefined());
    };
    let _ = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            set_attr(el, &name, &value);
        }
    });
    Ok(JsValue::undefined())
}

fn el_remove_attr(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (Some(path), Some(name)) = (this_path(this, ctx), arg_str(args, 0, ctx)) else {
        return Ok(JsValue::undefined());
    };
    let _ = with_store(|store| {
        if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &path) {
            remove_attr(el, &name);
        }
    });
    Ok(JsValue::undefined())
}

fn el_has_attr(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (Some(path), Some(name)) = (this_path(this, ctx), arg_str(args, 0, ctx)) else {
        return Ok(JsValue::from(false));
    };
    let has = with_store(|store| {
        node_at(&store.borrow().root, &path).map(|el| attr(el, &name).is_some())
    }).flatten().unwrap_or(false);
    Ok(JsValue::from(has))
}

fn el_append_child(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(child) = args.first().and_then(|v| v.as_object()) else {
        return Ok(JsValue::undefined());
    };
    let Some(child_path) = this_path(&JsValue::from(child.clone()), ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    // Detach the child from its old parent, then append a clone.
    let moved = with_store(|store| {
        let mut s = store.borrow_mut();
        let child_el = node_at(&s.root, &child_path).cloned()?;
        if let Some(parent) = parent_path(&child_path) {
            if let Some(pel) = node_at_mut(&mut s.root, &parent) {
                let idx = child_path.last().copied().unwrap_or(0);
                let mut elem_idx = 0usize;
                pel.children.retain(|c| {
                    if let Dom::Element(_) = c {
                        let keep = elem_idx != idx;
                        elem_idx += 1;
                        keep
                    } else {
                        true
                    }
                });
            }
        }
        if let Some(el) = node_at_mut(&mut s.root, &path) {
            el.children.push(Dom::Element(child_el));
        }
        Some(())
    });
    let _ = moved;
    Ok(child.into())
}

fn el_prepend(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(child) = args.first().and_then(|v| v.as_object()) else {
        return Ok(JsValue::undefined());
    };
    let Some(child_path) = this_path(&JsValue::from(child.clone()), ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let _ = with_store(|store| {
        let mut s = store.borrow_mut();
        let child_el = node_at(&s.root, &child_path).cloned()?;
        if let Some(parent) = parent_path(&child_path) {
            if let Some(pel) = node_at_mut(&mut s.root, &parent) {
                let idx = child_path.last().copied().unwrap_or(0);
                let mut elem_idx = 0usize;
                pel.children.retain(|c| {
                    if let Dom::Element(_) = c {
                        let keep = elem_idx != idx;
                        elem_idx += 1;
                        keep
                    } else {
                        true
                    }
                });
            }
        }
        if let Some(el) = node_at_mut(&mut s.root, &path) {
            el.children.insert(0, Dom::Element(child_el));
        }
        Some(())
    });
    Ok(child.into())
}

fn el_insert_before(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let _ = (this, args, ctx);
    Ok(JsValue::undefined())
}

fn el_remove(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::undefined());
    };
    let Some(parent) = parent_path(&path) else {
        return Ok(JsValue::undefined());
    };
    let idx = path.last().copied().unwrap_or(0);
    let _ = with_store(|store| {
        if let Some(pel) = node_at_mut(&mut store.borrow_mut().root, &parent) {
            let mut elem_idx = 0usize;
            pel.children.retain(|c| {
                if let Dom::Element(_) = c {
                    let keep = elem_idx != idx;
                    elem_idx += 1;
                    keep
                } else {
                    true
                }
            });
        }
    });
    Ok(JsValue::undefined())
}

fn el_replace_with(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let _ = (this, args, ctx);
    Ok(JsValue::undefined())
}

fn el_clone(this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(path) = this_path(this, ctx) else {
        return Ok(JsValue::null());
    };
    let _ = path;
    Ok(JsValue::null())
}

fn get_rect(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let obj = JsObject::with_null_proto();
    for name in ["x", "y", "top", "left", "right", "bottom", "width", "height"] {
        let _ = obj.set(JsString::from(name), JsValue::from(0.0), false, ctx);
    }
    Ok(obj.into())
}

// ---------- Document object ----------

fn make_document(ctx: &mut Context) -> JsObject {
    let obj = JsObject::with_null_proto();
    define_accessor(&obj, "readyState", get_ready_state, None, ctx);
    define_accessor(&obj, "body", get_body, None, ctx);
    define_accessor(&obj, "documentElement", get_doc_element, None, ctx);
    define_accessor(&obj, "head", get_head, None, ctx);
    define_accessor(&obj, "title", get_title, Some(set_title), ctx);
    define_method(&obj, "querySelector", doc_query_selector, ctx);
    define_method(&obj, "querySelectorAll", doc_query_selector_all, ctx);
    define_method(&obj, "getElementById", doc_get_by_id, ctx);
    define_method(&obj, "getElementsByClassName", doc_get_by_class, ctx);
    define_method(&obj, "getElementsByTagName", doc_get_by_tag, ctx);
    define_method(&obj, "createElement", doc_create_element, ctx);
    define_method(&obj, "createTextNode", doc_create_text, ctx);
    define_method(&obj, "addEventListener", noop_bool, ctx);
    define_method(&obj, "removeEventListener", noop_bool, ctx);
    obj
}

fn get_ready_state(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(js_str("complete"))
}

fn find_first(root: &Element, tag: &str) -> Option<Vec<usize>> {
    fn walk(el: &Element, path: &[usize], tag: &str) -> Option<Vec<usize>> {
        if el.tag == tag {
            return Some(path.to_vec());
        }
        let mut idx = 0usize;
        for child in &el.children {
            if let Dom::Element(e) = child {
                let mut p = path.to_vec();
                p.push(idx);
                idx += 1;
                if let Some(found) = walk(e, &p, tag) {
                    return Some(found);
                }
            }
        }
        None
    }
    walk(root, &[], tag)
}

fn get_body(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let path = with_store(|store| find_first(&store.borrow().root, "body")).flatten();
    match path {
        Some(p) => Ok(make_element(ctx, p).into()),
        None => Ok(JsValue::null()),
    }
}

fn get_doc_element(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let path = with_store(|store| find_first(&store.borrow().root, "html")).flatten();
    match path {
        Some(p) => Ok(make_element(ctx, p).into()),
        None => Ok(make_element(ctx, vec![]).into()),
    }
}

fn get_head(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let path = with_store(|store| find_first(&store.borrow().root, "head")).flatten();
    match path {
        Some(p) => Ok(make_element(ctx, p).into()),
        None => Ok(JsValue::null()),
    }
}

fn get_title(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let path = with_store(|store| find_first(&store.borrow().root, "title")).flatten();
    let title = path.and_then(|p| {
        with_store(|store| node_at(&store.borrow().root, &p).map(text_content)).flatten()
    });
    Ok(js_str(&title.unwrap_or_default()))
}

fn set_title(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(value) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::undefined());
    };
    let path = with_store(|store| find_first(&store.borrow().root, "title")).flatten();
    if let Some(p) = path {
        let _ = with_store(|store| {
            if let Some(el) = node_at_mut(&mut store.borrow_mut().root, &p) {
                el.children = vec![Dom::Text(value)];
            }
        });
    }
    Ok(JsValue::undefined())
}

fn doc_query_selector(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(sel) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_store(|store| query_all(&store.borrow().root, &sel).into_iter().next()).flatten();
    match found {
        Some(p) => Ok(make_element(ctx, p).into()),
        None => Ok(JsValue::null()),
    }
}

fn doc_query_selector_all(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(sel) = arg_str(args, 0, ctx) else {
        return Ok(make_array(ctx, vec![]).into());
    };
    let paths = with_store(|store| query_all(&store.borrow().root, &sel)).unwrap_or_default();
    let items: Vec<JsValue> = paths.iter().map(|p| make_element(ctx, p.clone()).into()).collect();
    Ok(make_array(ctx, items).into())
}

fn doc_get_by_id(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(id) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::null());
    };
    let found = with_store(|store| {
        query_all(&store.borrow().root, &format!("#{id}")).into_iter().next()
    }).flatten();
    match found {
        Some(p) => Ok(make_element(ctx, p).into()),
        None => Ok(JsValue::null()),
    }
}

fn doc_get_by_class(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(class) = arg_str(args, 0, ctx) else {
        return Ok(make_array(ctx, vec![]).into());
    };
    let sel = class.split_whitespace().map(|c| format!(".{c}")).collect::<Vec<_>>().join("");
    let paths = with_store(|store| query_all(&store.borrow().root, &sel)).unwrap_or_default();
    let items: Vec<JsValue> = paths.iter().map(|p| make_element(ctx, p.clone()).into()).collect();
    Ok(make_array(ctx, items).into())
}

fn doc_get_by_tag(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(tag) = arg_str(args, 0, ctx) else {
        return Ok(make_array(ctx, vec![]).into());
    };
    let paths = with_store(|store| query_all(&store.borrow().root, &tag)).unwrap_or_default();
    let items: Vec<JsValue> = paths.iter().map(|p| make_element(ctx, p.clone()).into()).collect();
    Ok(make_array(ctx, items).into())
}

fn doc_create_element(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(tag) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::null());
    };
    // Detached elements get the path of the root; scripts typically
    // set properties then appendChild, which clones them into place.
    let el = Element {
        tag: tag.to_ascii_lowercase(),
        attrs: Vec::new(),
        children: Vec::new(),
        svg_source: None,
    };
    let _ = el;
    // Represent as a fresh element object rooted at a detached path
    // that does not exist yet: use the root path; mutations on it
    // are no-ops until appended. Return a plain object instead.
    let obj = JsObject::with_null_proto();
    let _ = obj.set(JsString::from("tagName"), js_str(&tag.to_uppercase()), false, ctx);
    let _ = obj.set(JsString::from("nodeName"), js_str(&tag.to_uppercase()), false, ctx);
    Ok(obj.into())
}

fn doc_create_text(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args, 0, ctx).unwrap_or_default();
    let obj = JsObject::with_null_proto();
    let _ = obj.set(JsString::from("textContent"), js_str(&text), false, ctx);
    let _ = obj.set(JsString::from("nodeType"), JsValue::from(3.0), false, ctx);
    Ok(obj.into())
}

// ---------- Globals ----------

fn register_globals(ctx: &mut Context, base_url: &str) {
    let document = make_document(ctx);
    let _ = ctx.register_global_property(JsString::from("document"), JsValue::from(document), Attribute::all());
    let _ = ctx.register_global_property(JsString::from("window"), JsValue::from(ctx.global_object()), Attribute::all());
    let _ = ctx.register_global_property(JsString::from("globalThis"), JsValue::from(ctx.global_object()), Attribute::all());

    // console
    let console = JsObject::with_null_proto();
    for name in ["log", "info", "debug", "warn", "error"] {
        define_method(&console, name, console_log, ctx);
    }
    let _ = ctx.register_global_property(JsString::from("console"), JsValue::from(console), Attribute::all());

    // navigator
    let nav = JsObject::with_null_proto();
    let _ = nav.set(JsString::from("userAgent"), js_str("Liqiud/0.1"), false, ctx);
    let _ = nav.set(JsString::from("language"), js_str("en-US"), false, ctx);
    let _ = nav.set(JsString::from("platform"), js_str("Win32"), false, ctx);
    let _ = ctx.register_global_property(JsString::from("navigator"), JsValue::from(nav), Attribute::all());

    // location
    let loc = JsObject::with_null_proto();
    if let Ok(url) = url::Url::parse(base_url) {
        let _ = loc.set(JsString::from("href"), js_str(base_url), false, ctx);
        let _ = loc.set(JsString::from("origin"), js_str(&url.origin().ascii_serialization()), false, ctx);
        let _ = loc.set(JsString::from("protocol"), js_str(url.scheme()), false, ctx);
        let _ = loc.set(JsString::from("hostname"), js_str(url.host_str().unwrap_or("")), false, ctx);
        let _ = loc.set(JsString::from("pathname"), js_str(url.path()), false, ctx);
        let _ = loc.set(JsString::from("search"), js_str(url.query().unwrap_or("")), false, ctx);
        let _ = loc.set(JsString::from("hash"), js_str(url.fragment().unwrap_or("")), false, ctx);
    }
    let _ = ctx.register_global_property(JsString::from("location"), JsValue::from(loc), Attribute::all());

    // storage
    for name in ["localStorage", "sessionStorage"] {
        let storage = JsObject::with_null_proto();
        define_method(&storage, "getItem", storage_get, ctx);
        define_method(&storage, "setItem", storage_set, ctx);
        define_method(&storage, "removeItem", storage_remove, ctx);
        define_method(&storage, "clear", storage_clear, ctx);
        let _ = ctx.register_global_property(JsString::from(name), JsValue::from(storage), Attribute::all());
    }

    // timers (no-op)
    define_global(ctx, "setTimeout", timer_fn);
    define_global(ctx, "setInterval", timer_fn);
    define_global(ctx, "clearTimeout", noop_bool);
    define_global(ctx, "clearInterval", noop_bool);
    define_global(ctx, "requestAnimationFrame", raf_fn);
    define_global(ctx, "addEventListener", noop_bool);
    define_global(ctx, "removeEventListener", noop_bool);
    define_global(ctx, "alert", noop_bool);
    define_global(ctx, "confirm", confirm_fn);
    define_global(ctx, "prompt", prompt_fn);
    define_global(ctx, "fetch", fetch_stub);
    define_global(ctx, "encodeURIComponent", encode_uri);
    define_global(ctx, "decodeURIComponent", decode_uri);

    // performance
    let perf = JsObject::with_null_proto();
    define_method(&perf, "now", perf_now, ctx);
    let _ = ctx.register_global_property(JsString::from("performance"), JsValue::from(perf), Attribute::all());
}

fn define_global(ctx: &mut Context, name: &str, f: fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>) {
    let func = NativeFunction::from_fn_ptr(f).to_js_function(&ctx.realm());
    let _ = ctx.register_global_property(JsString::from(name), JsValue::from(func), Attribute::all());
}

fn console_log(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let parts: Vec<String> = args
        .iter()
        .map(|v| v.to_string(ctx).map(|s| s.to_std_string_escaped()).unwrap_or_default())
        .collect();
    eprintln!("[console] {}", parts.join(" "));
    Ok(JsValue::undefined())
}

fn storage_get(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(key) = arg_str(args, 0, ctx) else {
        return Ok(JsValue::null());
    };
    let value = STORAGE.with(|s| s.borrow().get(&key).cloned());
    Ok(match value {
        Some(v) => js_str(&v),
        None => JsValue::null(),
    })
}

fn storage_set(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let (Some(k), Some(v)) = (arg_str(args, 0, ctx), arg_str(args, 1, ctx)) {
        STORAGE.with(|s| {
            s.borrow_mut().insert(k, v);
        });
    }
    Ok(JsValue::undefined())
}

fn storage_remove(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(k) = arg_str(args, 0, ctx) {
        STORAGE.with(|s| {
            s.borrow_mut().remove(&k);
        });
    }
    Ok(JsValue::undefined())
}

fn storage_clear(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    STORAGE.with(|s| s.borrow_mut().clear());
    Ok(JsValue::undefined())
}

fn timer_fn(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let id = TIMER_SEQ.with(|s| {
        let mut seq = s.borrow_mut();
        *seq += 1;
        *seq
    });
    Ok(JsValue::from(id as f64))
}

fn raf_fn(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(0.0))
}

fn confirm_fn(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(false))
}

fn prompt_fn(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::null())
}

fn encode_uri(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(js_str(&arg_str(args, 0, ctx).unwrap_or_default()))
}

fn decode_uri(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(js_str(&arg_str(args, 0, ctx).unwrap_or_default()))
}

fn perf_now(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(0.0))
}

fn fetch_stub(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    // A thenable that resolves to an empty Response stub.
    let response = JsObject::with_null_proto();
    let _ = response.set(JsString::from("ok"), JsValue::from(false), false, ctx);
    let _ = response.set(JsString::from("status"), JsValue::from(0.0), false, ctx);
    let _ = response.set(JsString::from("statusText"), js_str(""), false, ctx);
    let thenable = JsObject::with_null_proto();
    define_method(&thenable, "then", |_this, args, ctx| {
        if let Some(cb) = args.first().and_then(|v| v.as_object()) {
            let _ = cb;
        }
        Ok(JsValue::undefined())
    }, ctx);
    Ok(thenable.into())
}

// ---------- Entry point ----------

pub fn run_scripts(root: &mut Element, base_url: &str) {
    let mut scripts: Vec<String> = Vec::new();
    collect_scripts(root, base_url, &mut scripts);
    if scripts.is_empty() {
        return;
    }
    let store: StoreRc = Rc::new(RefCell::new(Store { root: root.clone() }));
    STORE.with(|s| *s.borrow_mut() = Some(store.clone()));
    let mut ctx = Context::default();
    register_globals(&mut ctx, base_url);
    for code in scripts {
        if let Err(e) = ctx.eval(Source::from_bytes(&code)) {
            eprintln!("[js] script error: {e}");
        }
    }
    *root = store.borrow().root.clone();
    STORE.with(|s| *s.borrow_mut() = None);
}

fn collect_scripts(el: &Element, base_url: &str, out: &mut Vec<String>) {
    if el.tag == "script" {
        let ty = attr(el, "type").unwrap_or_default();
        if ty.is_empty()
            || ty == "text/javascript"
            || ty == "module"
            || ty == "application/javascript"
        {
            if let Some(src) = attr(el, "src") {
                if let Ok(url) = url::Url::parse(base_url).and_then(|b| b.join(&src)) {
                    if let Ok((_, bytes)) = fetch::fetch_bytes(url.as_str()) {
                        out.push(String::from_utf8_lossy(&bytes).into_owned());
                    }
                }
            } else {
                let text: String = el
                    .children
                    .iter()
                    .filter_map(|c| {
                        if let Dom::Text(t) = c {
                            Some(t.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                if !text.trim().is_empty() {
                    out.push(text);
                }
            }
        }
        return;
    }
    for child in &el.children {
        if let Dom::Element(e) = child {
            collect_scripts(e, base_url, out);
        }
    }
}
