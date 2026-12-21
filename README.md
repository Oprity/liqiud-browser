# Liqiud Browser

A small web browser written **entirely in Rust** — no JavaScript
engine, no WebView, no browser embedding. It fetches pages over
HTTPS and renders them as readable text (headings, paragraphs,
lists, tables, links, images), and it can search the web.

## Build & run

```bash
cargo run -- example.com          # read a page
cargo run -- "rust web browser"   # search (Google by default)
cargo run                         # interactive REPL
cargo run --features gui --bin liqiud-gui   # desktop GUI (egui)
cargo test                        # offline unit tests
```

> **Windows note:** the default MSVC toolchain needs Visual Studio's
> C++ tools (`link.exe` + Windows SDK). If those are missing, use the
> MinGW toolchain instead:
> `rustup toolchain install stable-x86_64-pc-windows-gnu` and run
> cargo with `RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-gnu`.

## How search works

The default search engine is **Google**: bare words in the address
bar become `https://www.google.com/search?q=…`, and
`google: <query>` / `g: <query>` force it. Google's results page is
rendered by JavaScript, so a plain HTTP fetch usually returns only a
JS shell (or a bot-check page). Liqiud detects that and, for
readable results, falls back in order to **Brave** and then **Bing**,
both of which serve server-rendered HTML that can be parsed without
JavaScript. The output says which engine actually answered.

```bash
liqiud search servo                     # Google, with fallback
liqiud search servo --engine brave      # only Brave
liqiud search servo --engine bing       # only Bing
liqiud search servo --visit 1           # open the first result
liqiud bing: rust browser               # engine prefix in address bar
```

## Reading pages

```bash
liqiud example.com
liqiud rust-lang.org/tools/install/
liqiud example.com --markdown           # Markdown output
liqiud example.com --json               # structured JSON
liqiud example.com --links-only         # just the link list
```

The extractor prefers `<main>`/`<article>`, drops scripts, styles
and nav chrome, resolves relative links, and decodes character
encodings from the response header or `<meta charset>`.

## Interactive REPL

```text
liqiud> example.com
liqiud> rust web browser
liqiud> search servo
liqiud> back            forward          reload
liqiud> open 3          (visit link #3)
liqiud> engine bing     help             quit
```

## GUI — 100% Rust rendering engine

`liqiud-gui` (feature `gui`) renders pages with Liqiud's own
engine, written entirely in Rust:

- **DOM** parsed from HTML (html5ever), **CSS** parsed from
  `<style>` and linked stylesheets, **cascade** with specificity
- **Layout**: block flow, inline text wrapping, flex, grid, tables,
  absolute overlays
- **Painting** with egui: backgrounds, borders, images (fetched and
  decoded in Rust), and **CSS animations** (`@keyframes` opacity /
  translate) evaluated live

No Chromium, no WebView, no JavaScript execution — pages render
from their static HTML/CSS. Scripts are not run, so JS-driven
content (e.g. Google's results page) is read via the search
fallback chain instead. Inspect the layout headlessly:

```bash
liqiud render https://botuptime.net/   # prints the layout tree
```

## Architecture

| Module | Responsibility |
|---|---|
| `src/addr.rs` | Address-bar resolution: URL vs. search query, engine prefixes |
| `src/fetch.rs` | HTTPS fetching (`ureq` + rustls), charset decoding |
| `src/html.rs` | HTML → readable `Page` (blocks, links, images) |
| `src/search.rs` | Google/Brave/Bing/DuckDuckGo search-result parsing |
| `src/browser.rs` | History (back/forward/reload) + page cache |
| `src/main.rs` | CLI + REPL |
| `src/engine/*` | Pure-Rust rendering engine: DOM, CSS, styles, layout, page loading |
| `src/bin/gui.rs` | egui GUI over the Rust engine |

## Limitations

- **No JavaScript execution** — pages render from static HTML/CSS
  (layout, styling, images, CSS animations). JS-driven content is
  not run; that's why search falls back to engines that serve
  parseable HTML.
- No cookies persistence, no images rendering (listed as alt text +
  URL), no forms, no CSS layout. This is a *reader* browser, not a
  full rendering engine.
- Search engines rate-limit automated requests (e.g. Brave may
  return 429); the fallback chain handles that by trying the next
  engine.
