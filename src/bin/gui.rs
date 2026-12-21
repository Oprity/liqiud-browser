//! Liqiud GUI — an egui browser built on the same core as the CLI.
//!
//! ```text
//! cargo run --features gui --bin liqiud-gui
//! ```
//!
//! Pages are fetched in a worker thread and rendered as readable
//! text (headings, paragraphs, lists, tables). Bare words in the
//! address bar are Google searches; when Google only serves its
//! JavaScript shell, the search reader falls back to Brave/Bing.

use eframe::egui;
use liqiud::addr::{Engine, resolve};
use liqiud::fetch;
use liqiud::html::{Block, Page, extract_page};
use liqiud::search::{SearchOutcome, search};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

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

struct App {
    address: String,
    view: View,
    history: Vec<(String, String)>, // (url, title)
    index: Option<usize>,
    cache: HashMap<String, Page>,
    loading: bool,
    status: String,
    rx: Receiver<Job>,
    tx: Sender<Job>,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        App {
            address: String::new(),
            view: View::Welcome,
            history: Vec::new(),
            index: None,
            cache: HashMap::new(),
            loading: false,
            status: "Type a URL or search query, then press Enter.".into(),
            rx,
            tx,
        }
    }

    fn navigate(&mut self, input: &str) {
        let input = input.trim().to_string();
        if input.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        self.loading = true;
        self.status = format!("Loading {input}…");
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

    fn record_history(&mut self, url: String, title: String) {
        if let Some(i) = self.index {
            self.history.truncate(i + 1);
        }
        self.history.push((url, title));
        self.index = Some(self.history.len() - 1);
    }

    fn go_back(&mut self) {
        if self.index.is_some_and(|i| i > 0) {
            self.index = Some(self.index.unwrap() - 1);
            self.show_cached();
        }
    }

    fn go_forward(&mut self) {
        if self.index.is_some_and(|i| i + 1 < self.history.len()) {
            self.index = Some(self.index.unwrap() + 1);
            self.show_cached();
        }
    }

    fn show_cached(&mut self) {
        let Some((url, _)) = self.index.and_then(|i| self.history.get(i)).cloned() else {
            return;
        };
        if let Some(page) = self.cache.get(&url).cloned() {
            self.view = View::Page(page);
            self.address = url;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Poll for a finished navigation.
        while let Ok(job) = self.rx.try_recv() {
            self.loading = false;
            match job {
                Job::Page(page) => {
                    self.address = page.url.clone();
                    self.cache.insert(page.url.clone(), page.clone());
                    self.record_history(page.url.clone(), page.title.clone());
                    self.status = format!("{} — {}", page.title, page.url);
                    self.view = View::Page(page);
                }
                Job::Search(outcome) => {
                    self.record_history(
                        outcome.query.clone(),
                        format!("Search: {}", outcome.query),
                    );
                    self.status = format!(
                        "{} results for {:?} (via {})",
                        outcome.results.len(),
                        outcome.query,
                        outcome.engine.name()
                    );
                    self.view = View::Search(outcome);
                }
                Job::Error(e) => {
                    self.status = format!("Error: {e}");
                    self.view = View::Error(e);
                }
            }
        }
        if self.loading {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        egui::TopBottomPanel::top("toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!self.loading, |ui| {
                    if ui.button("←").clicked() {
                        self.go_back();
                    }
                    if ui.button("→").clicked() {
                        self.go_forward();
                    }
                    if ui.button("⟳").clicked() {
                        let current = self.address.clone();
                        self.navigate(&current);
                    }
                });
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.address)
                        .hint_text("URL or search (Google)…")
                        .desired_width(f32::INFINITY),
                );
                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let address = self.address.clone();
                    self.navigate(&address);
                }
                if ui.button("Go").clicked() {
                    let address = self.address.clone();
                    self.navigate(&address);
                }
            });
        });

        let mut navigation: Option<String> = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match &self.view {
                View::Welcome => {
                    ui.heading("Liqiud");
                    ui.label("A small web browser written entirely in Rust.");
                    ui.label("Enter a URL (example.com) or a search query — searches go to Google, falling back to Brave/Bing when Google only serves a JavaScript page.");
                    ui.label("Pages render as readable text: headings, paragraphs, lists and tables. Click a link to follow it.");
                }
                View::Page(page) => navigation = render_page(ui, page),
                View::Search(outcome) => navigation = render_search(ui, outcome),
                View::Error(e) => {
                    ui.heading("Couldn't load page");
                    ui.label(e);
                }
            });
        });
        if let Some(target) = navigation {
            self.navigate(&target);
        }

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.label(if self.loading {
                "Loading…"
            } else {
                &self.status
            });
        });
    }
}

/// Renders a page; returns the URL of a clicked link, if any.
fn render_page(ui: &mut egui::Ui, page: &Page) -> Option<String> {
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
            if ui
                .button(format!("{}. {} — {}", i + 1, link.text, link.url))
                .clicked()
            {
                return Some(link.url.clone());
            }
        }
    }
    None
}

fn render_search(ui: &mut egui::Ui, outcome: &SearchOutcome) -> Option<String> {
    ui.heading(format!("Results for {:?}", outcome.query));
    ui.label(format!("via {}", outcome.engine.name()));
    if let Some(note) = &outcome.note {
        ui.label(egui::RichText::new(note).italics());
    }
    for (i, result) in outcome.results.iter().enumerate() {
        ui.separator();
        if ui.button(format!("{}. {}", i + 1, result.title)).clicked() {
            return Some(result.visit_url.clone());
        }
        ui.label(egui::RichText::new(&result.display_url).color(egui::Color32::GRAY));
        if !result.snippet.is_empty() {
            ui.label(&result.snippet);
        }
    }
    None
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 700.0])
            .with_title("Liqiud"),
        ..Default::default()
    };
    eframe::run_native("Liqiud", options, Box::new(|_cc| Ok(Box::new(App::new()))))
}
