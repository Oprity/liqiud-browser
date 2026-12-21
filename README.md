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

## GUI

`liqiud-gui` (feature `gui`) has a modern dark chrome (address pill,
back/forward/reload/home, loading spinner, status bar) and two modes:

- **Web** (default): a real Chromium engine (WebView2 via `wry`)
  embedded in the window. Google search, JavaScript, animations and
  full page layout all work — e.g. https://botuptime.net/ renders
  exactly as in a normal browser.
- **Reader**: the pure-Rust reader (fetch + extract + render as
  text). Used automatically if WebView2 is unavailable.

Web mode needs the WebView2 Runtime (bundled with Edge on Windows).

## Architecture

| Module | Responsibility |
|---|---|
| `src/addr.rs` | Address-bar resolution: URL vs. search query, engine prefixes |
| `src/fetch.rs` | HTTPS fetching (`ureq` + rustls), charset decoding |
| `src/html.rs` | HTML → readable `Page` (blocks, links, images) |
| `src/search.rs` | Google/Brave/Bing/DuckDuckGo search-result parsing |
| `src/browser.rs` | History (back/forward/reload) + page cache |
| `src/main.rs` | CLI + REPL |
| `src/bin/gui.rs` | egui GUI (WebView2 Web mode + Reader mode) |

## Limitations

- **No JavaScript execution** — JS-heavy sites render as their
  static HTML shell. That's why search falls back to engines that
  serve parseable HTML.
- No cookies persistence, no images rendering (listed as alt text +
  URL), no forms, no CSS layout. This is a *reader* browser, not a
  full rendering engine.
- Search engines rate-limit automated requests (e.g. Brave may
  return 429); the fallback chain handles that by trying the next
  engine.
