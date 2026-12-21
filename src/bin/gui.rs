//! Liqiud GUI — modern chrome in egui, full pages in WebView2.
//!
//! ```text
//! cargo run --features gui --bin liqiud-gui
//! ```
//!
//! The default "Web" mode embeds a real Chromium engine (WebView2),
//! so Google search, JavaScript and animations work exactly like a
//! normal browser. The "Reader" mode falls back to the pure-Rust
//! reader (fetch + extract + render as text) — useful when WebView2
//! is unavailable or you want a clean text view.

use eframe::egui;
use liqiud::addr::{Engine, resolve};
use liqiud::fetch;
use liqiud::html::{Block, Page, extract_page};
use liqiud::search::{SearchOutcome, search};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use wry::{PageLoadEvent, Rect, WebView, WebViewBuilder, dpi};

const TOOLBAR_H: f32 = 56.0;
const STATUS_H: f32 = 28.0;
const ACCENT: egui::Color32 = egui::Color32::from_rgb(64, 169, 255);

/// State shared between the WebView2 event handlers (COM thread)
/// and the egui update loop.
#[derive(Default)]
struct Shared {
    url: String,
    title: String,
    loading: bool,
    /// Set when a navigation finishes; consumed by the update loop
    /// to update history + address bar.
    finished_url: Option<String>,
    /// Set when a page requests a new window; opened in this tab.
    new_window_url: Option<String>,
}

enum View {
    Welcome,
    Page(Page),
    Search(SearchOutcome),
    Error(String),
}

enum Job {
    Page(Page),
    Search(SearchOutcome),
    Error(String),
}

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Web,
    Reader,
}

struct App {
    address: String,
    mode: Mode,
    webview: Option<WebView>,
    webview_failed: bool,
    shared: Arc<Mutex<Shared>>,
    history: Vec<String>,
    history_index: Option<usize>,
    // Reader mode state
    view: View,
    rx: Receiver<Job>,
    tx: Sender<Job>,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        App {
            address: String::new(),
            mode: Mode::Web,
            webview: None,
            webview_failed: false,
            shared: Arc::new(Mutex::new(Shared::default())),
            history: Vec::new(),
            history_index: None,
            view: View::Welcome,
            rx,
            tx,
        }
    }

    fn ensure_webview(&mut self, frame: &mut eframe::Frame) {
        if self.webview.is_some() || self.webview_failed {
            return;
        }
        let shared = self.shared.clone();
        let on_load_shared = shared.clone();
        let new_window_shared = shared.clone();
        let builder = WebViewBuilder::new()
            .with_html(HOME_HTML)
            .with_on_page_load_handler(move |event, url| {
                let mut s = on_load_shared.lock().unwrap();
                match event {
                    PageLoadEvent::Started => {
                        s.loading = true;
                        s.url = url.clone();
                    }
                    PageLoadEvent::Finished => {
                        s.loading = false;
                        s.finished_url = Some(url.clone());
                    }
                }
            })
            .with_document_title_changed_handler(move |title| {
                shared.lock().unwrap().title = title;
            })
            .with_new_window_req_handler(move |url, _features| {
                new_window_shared.lock().unwrap().new_window_url = Some(url);
                wry::NewWindowResponse::Deny
            })
            .with_navigation_handler(|_url| true)
            .with_bounds(Rect {
                position: dpi::PhysicalPosition::new(0.0, TOOLBAR_H).into(),
                size: dpi::PhysicalSize::new(800.0, 600.0).into(),
            });
        match builder.build_as_child(frame) {
            Ok(wv) => self.webview = Some(wv),
            Err(e) => {
                eprintln!("WebView2 unavailable ({e}); falling back to Reader mode");
                self.webview_failed = true;
                self.mode = Mode::Reader;
            }
        }
    }

    fn sync_webview_bounds(&self, ctx: &egui::Context) {
        let Some(wv) = &self.webview else { return };
        let rect = ctx.viewport_rect();
        let _ = wv.set_bounds(Rect {
            position: dpi::PhysicalPosition::new(rect.min.x, TOOLBAR_H).into(),
            size: dpi::PhysicalSize::new(
                rect.width(),
                (rect.height() - TOOLBAR_H - STATUS_H).max(10.0),
            )
            .into(),
        });
        let _ = wv.set_visible(self.mode == Mode::Web);
    }

    fn push_history(&mut self, url: String) {
        if url == "about:blank" || url.is_empty() {
            return;
        }
        if let Some(i) = self.history_index {
            self.history.truncate(i + 1);
        }
        self.history.push(url);
        self.history_index = Some(self.history.len() - 1);
    }

    fn navigate_web(&mut self, input: &str) {
        let Some(resolved) = resolve(input, Engine::Google) else {
            return;
        };
        if let Some(wv) = &self.webview {
            let _ = wv.load_url(&resolved.url);
        }
    }

    fn navigate_reader(&mut self, input: &str) {
        let input = input.trim().to_string();
        if input.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let job = match resolve(&input, Engine::Google) {
                None => Job::Error("empty address".into()),
                Some(resolved) if resolved.is_search => {
                    match search(
                        resolved.query.as_deref().unwrap_or_default(),
                        Engine::Google,
                    ) {
                        Ok(outcome) => Job::Search(outcome),
                        Err(e) => Job::Error(format!("{e:#}")),
                    }
                }
                Some(resolved) => match fetch::fetch(&resolved.url) {
                    Ok(fetched) if fetched.status < 400 => {
                        let page = if fetched.is_html {
                            extract_page(&fetched.body, &fetched.final_url)
                        } else {
                            Page {
                                title: fetched.final_url.clone(),
                                url: fetched.final_url.clone(),
                                blocks: vec![Block::Paragraph(fetched.body)],
                                links: Vec::new(),
                                images: Vec::new(),
                            }
                        };
                        Job::Page(page)
                    }
                    Ok(fetched) => Job::Error(format!(
                        "HTTP {} from {}",
                        fetched.status, fetched.final_url
                    )),
                    Err(e) => Job::Error(format!("{e:#}")),
                },
            };
            let _ = tx.send(job);
        });
    }

    fn go_back(&mut self) {
        if let Some(i) = self.history_index && i > 0 {
            self.history_index = Some(i - 1);
            let url = self.history[i - 1].clone();
            if let Some(wv) = &self.webview {
                let _ = wv.load_url(&url);
            }
            self.address = url;
        }
    }

    fn go_forward(&mut self) {
        if let Some(i) = self.history_index && i + 1 < self.history.len() {
            self.history_index = Some(i + 1);
            let url = self.history[i + 1].clone();
            if let Some(wv) = &self.webview {
                let _ = wv.load_url(&url);
            }
            self.address = url;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.ensure_webview(frame);

        // Consume shared state produced by WebView2 handlers.
        let (finished, new_window) = {
            let mut s = self.shared.lock().unwrap();
            (s.finished_url.take(), s.new_window_url.take())
        };
        if let Some(url) = finished {
            self.push_history(url.clone());
            self.address = url;
        }
        if let Some(url) = new_window {
            self.navigate_web(&url);
            return;
        }

        // Poll reader-mode worker.
        while let Ok(job) = self.rx.try_recv() {
            match job {
                Job::Page(page) => {
                    self.address = page.url.clone();
                    self.view = View::Page(page);
                }
                Job::Search(outcome) => {
                    self.view = View::Search(outcome);
                }
                Job::Error(e) => {
                    self.view = View::Error(e);
                }
            }
        }

        // Keep the webview sized to the area below the toolbar.
        self.sync_webview_bounds(ctx);
        if self.webview.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        let loading = self.shared.lock().unwrap().loading;
        let title = self.shared.lock().unwrap().title.clone();
        let can_back = self.history_index.is_some_and(|i| i > 0);
        let can_forward = self
            .history_index
            .is_some_and(|i| i + 1 < self.history.len());

        egui::TopBottomPanel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(24, 27, 34))
                    .inner_margin(egui::Margin::symmetric(10, 8)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("◆ Liqiud").strong().color(ACCENT));
                    ui.separator();
                    ui.add_enabled_ui(can_back, |ui| {
                        if ui.button("←").clicked() {
                            self.go_back();
                        }
                    });
                    ui.add_enabled_ui(can_forward, |ui| {
                        if ui.button("→").clicked() {
                            self.go_forward();
                        }
                    });
                    if ui.button("⟳").clicked() {
                        if let Some(wv) = &self.webview {
                            let _ = wv.reload();
                        } else {
                            let a = self.address.clone();
                            self.navigate_reader(&a);
                        }
                    }
                    if ui.button("⌂").clicked() {
                        self.address.clear();
                        if let Some(wv) = &self.webview {
                            let _ = wv.load_html(HOME_HTML);
                        }
                    }
                    // Address pill.
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.address)
                            .hint_text("Search Google or type a URL…")
                            .desired_width(420.0),
                    );
                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        self.submit();
                    }
                    if ui
                        .button(egui::RichText::new("Go").color(egui::Color32::WHITE))
                        .clicked()
                    {
                        self.submit();
                    }
                    // Mode toggle.
                    ui.separator();
                    ui.selectable_value(&mut self.mode, Mode::Web, "Web");
                    ui.selectable_value(&mut self.mode, Mode::Reader, "Reader");
                    if loading {
                        ui.spinner();
                    }
                });
            });

        if self.mode == Mode::Reader {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| match &self.view {
                    View::Welcome => {
                        ui.heading("Liqiud Reader");
                        ui.label("Pure-Rust page reader: fetch + extract + render as text.");
                        ui.label("Type a URL or search query above. Searches go to Google, falling back to Brave/Bing when Google only serves a JavaScript page.");
                    }
                    View::Page(page) => {
                        render_page(ui, page);
                    }
                    View::Search(outcome) => {
                        render_search(ui, outcome);
                    }
                    View::Error(e) => {
                        ui.heading("Couldn't load page");
                        ui.label(e);
                    }
                });
            });
        }
        // In Web mode the webview child window draws the content.

        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(20, 23, 29))
                    .inner_margin(egui::Margin::symmetric(10, 5)),
            )
            .show(ctx, |ui| {
                let status = if loading {
                    "Loading…".to_string()
                } else if !title.is_empty() {
                    title
                } else {
                    self.address.clone()
                };
                ui.label(egui::RichText::new(status).color(egui::Color32::from_gray(160)));
            });
    }
}

impl App {
    fn submit(&mut self) {
        let input = self.address.clone();
        if input.trim().is_empty() {
            return;
        }
        match self.mode {
            Mode::Web => self.navigate_web(&input),
            Mode::Reader => self.navigate_reader(&input),
        }
    }
}

fn render_page(ui: &mut egui::Ui, page: &Page) {
    if !page.title.is_empty() {
        ui.heading(&page.title);
    }
    ui.label(egui::RichText::new(&page.url).color(egui::Color32::GRAY));
    ui.separator();
    for block in &page.blocks {
        match block {
            Block::Heading(level, text) => {
                let size = match level {
                    1 => 22.0,
                    2 => 19.0,
                    3 => 17.0,
                    _ => 15.0,
                };
                ui.heading(egui::RichText::new(text).size(size));
            }
            Block::Paragraph(text) => {
                ui.label(egui::RichText::new(text).size(15.0));
            }
            Block::ListItem(text) => {
                ui.horizontal(|ui| {
                    ui.label("•");
                    ui.label(egui::RichText::new(text).size(15.0));
                });
            }
            Block::Quote(text) => {
                ui.label(
                    egui::RichText::new(format!("“{text}”"))
                        .italics()
                        .size(15.0),
                );
            }
            Block::Code(text) => {
                ui.code(egui::RichText::new(text).monospace());
            }
            Block::Table(rows) => {
                for row in rows {
                    ui.label(
                        egui::RichText::new(row.join("  |  "))
                            .monospace()
                            .size(13.0),
                    );
                }
            }
            Block::Divider => {
                ui.separator();
            }
            Block::Image(alt, src) => {
                ui.label(
                    egui::RichText::new(format!("[image: {alt}] {src}")).color(egui::Color32::GRAY),
                );
            }
        }
    }
    if !page.links.is_empty() {
        ui.separator();
        ui.heading("Links");
        for (i, link) in page.links.iter().enumerate() {
            ui.label(format!("{}. {} — {}", i + 1, link.text, link.url));
        }
    }
}

fn render_search(ui: &mut egui::Ui, outcome: &SearchOutcome) {
    ui.heading(format!("Results for {:?}", outcome.query));
    ui.label(format!("via {}", outcome.engine.name()));
    if let Some(note) = &outcome.note {
        ui.label(egui::RichText::new(note).italics());
    }
    for (i, result) in outcome.results.iter().enumerate() {
        ui.separator();
        ui.label(egui::RichText::new(format!("{}. {}", i + 1, result.title)).strong());
        ui.label(egui::RichText::new(&result.display_url).color(egui::Color32::GRAY));
        if !result.snippet.is_empty() {
            ui.label(&result.snippet);
        }
    }
}

const HOME_HTML: &str = r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<title>Liqiud</title>
<style>
  * { box-sizing: border-box; margin: 0; }
  body { background: #0b0e14; color: #e6edf3; font-family: system-ui, sans-serif; min-height: 100vh; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 28px; }
  h1 { font-size: 64px; font-weight: 800; letter-spacing: -1px; }
  h1 span { color: #40a9ff; }
  p { color: #8b949e; }
  form { display: flex; gap: 8px; width: min(560px, 90vw); }
  input { flex: 1; padding: 14px 18px; border-radius: 999px; border: 1px solid #30363d; background: #161b22; color: #e6edf3; font-size: 16px; outline: none; }
  input:focus { border-color: #40a9ff; }
  button { padding: 14px 22px; border-radius: 999px; border: none; background: #40a9ff; color: white; font-size: 15px; font-weight: 600; cursor: pointer; }
  .grid { display: flex; gap: 12px; flex-wrap: wrap; justify-content: center; }
  .grid a { color: #e6edf3; text-decoration: none; background: #161b22; border: 1px solid #30363d; padding: 12px 18px; border-radius: 12px; }
  .grid a:hover { border-color: #40a9ff; }
</style></head><body>
  <h1>Liqiud<span>.</span></h1>
  <p>A small web browser written entirely in Rust.</p>
  <form action="https://www.google.com/search" method="GET">
    <input name="q" placeholder="Search Google or type a URL" autofocus>
    <button type="submit">Search</button>
  </form>
  <div class="grid">
    <a href="https://example.com">Example</a>
    <a href="https://botuptime.net">Bot Uptime</a>
    <a href="https://www.rust-lang.org">Rust</a>
    <a href="https://en.wikipedia.org">Wikipedia</a>
    <a href="https://github.com">GitHub</a>
  </div>
</body></html>"#;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 780.0])
            .with_title("Liqiud"),
        ..Default::default()
    };
    eframe::run_native(
        "Liqiud",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.window_corner_radius = egui::CornerRadius::same(10);
            visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(8);
            visuals.widgets.active.corner_radius = egui::CornerRadius::same(8);
            visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(8);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(App::new()))
        }),
    )
}
