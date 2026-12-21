//! Liqiud GUI — 100% Rust.
//!
//! The rendering engine (HTML + CSS + layout + painting) lives in
//! `liqiud::engine`. Pages are fetched, parsed, styled and laid out
//! by Rust code, then painted with egui. No WebView, no Chromium,
//! no JavaScript engine — scripts are not executed.
//!
//! ```text
//! cargo run --features gui --bin liqiud-gui
//! ```

use eframe::egui;
use liqiud::addr::{Engine, resolve};
use liqiud::engine::layout::{Layout, LayoutBox, TextMeasurer};
use liqiud::engine::{LoadedPage, compute_styles, layout_document, load as engine_load};
use liqiud::search::{SearchOutcome, search};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

const ACCENT: egui::Color32 = egui::Color32::from_rgb(64, 169, 255);

struct EguiMeasurer<'a> {
    ctx: &'a egui::Context,
}

impl TextMeasurer for EguiMeasurer<'_> {
    fn measure(&self, text: &str, font_size: f32, _bold: bool) -> f32 {
        let font = egui::FontId::new(font_size, egui::FontFamily::Proportional);
        self.ctx
            .fonts_mut(|f| text.chars().map(|c| f.glyph_width(&font, c)).sum())
    }
}

enum Job {
    Page(LoadedPage),
    Search(SearchOutcome),
    Error(String),
}

struct App {
    address: String,
    loading: bool,
    history: Vec<String>,
    history_index: Option<usize>,
    page: Option<LoadedPage>,
    layout: Option<Layout>,
    search_result: Option<SearchOutcome>,
    error: Option<String>,
    textures: HashMap<String, egui::TextureHandle>,
    rx: Receiver<Job>,
    tx: Sender<Job>,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        App {
            address: String::new(),
            loading: false,
            history: Vec::new(),
            history_index: None,
            page: None,
            layout: None,
            search_result: None,
            error: None,
            textures: HashMap::new(),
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
        self.error = None;
        self.search_result = None;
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
                Some(resolved) => match engine_load(&resolved.url) {
                    Ok(page) => Job::Page(page),
                    Err(e) => Job::Error(format!("{e:#}")),
                },
            };
            let _ = tx.send(job);
        });
    }

    fn push_history(&mut self, url: String) {
        if let Some(i) = self.history_index {
            self.history.truncate(i + 1);
        }
        self.history.push(url);
        self.history_index = Some(self.history.len() - 1);
    }

    fn go_back(&mut self) {
        if let Some(i) = self.history_index
            && i > 0
        {
            self.history_index = Some(i - 1);
            let url = self.history[i - 1].clone();
            self.address = url.clone();
            self.navigate(&url);
        }
    }

    fn go_forward(&mut self) {
        if let Some(i) = self.history_index
            && i + 1 < self.history.len()
        {
            self.history_index = Some(i + 1);
            let url = self.history[i + 1].clone();
            self.address = url.clone();
            self.navigate(&url);
        }
    }

    fn build_layout(&mut self, ctx: &egui::Context) {
        let Some(page) = self.page.clone() else {
            return;
        };
        let width = ctx.viewport_rect().width().max(320.0);
        let styles = compute_styles(&page.dom, &page.css, width);
        let measurer = EguiMeasurer { ctx };
        self.layout = Some(layout_document(&page.dom, &styles, width, &measurer));
        // Decode images into textures.
        for (url, bytes) in &page.images {
            if self.textures.contains_key(url) {
                continue;
            }
            if let Ok(img) = image::load_from_memory(bytes) {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let color = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    rgba.as_raw(),
                );
                self.textures.insert(
                    url.clone(),
                    ctx.load_texture(format!("img:{url}"), color, egui::TextureOptions::default()),
                );
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(job) = self.rx.try_recv() {
            self.loading = false;
            match job {
                Job::Page(page) => {
                    self.push_history(page.url.clone());
                    self.address = page.url.clone();
                    self.page = Some(page);
                    self.layout = None;
                    self.build_layout(ctx);
                }
                Job::Search(outcome) => {
                    self.search_result = Some(outcome);
                }
                Job::Error(e) => {
                    self.error = Some(e);
                }
            }
        }
        if self.page.is_some() && self.layout.is_none() {
            self.build_layout(ctx);
        }
        if self.layout.as_ref().is_some_and(|l| has_animation(&l.root)) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        let can_back = self.history_index.is_some_and(|i| i > 0);
        let can_forward = self
            .history_index
            .is_some_and(|i| i + 1 < self.history.len());
        let title = self
            .page
            .as_ref()
            .map(|p| p.title.clone())
            .unwrap_or_default();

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
                        let a = self.address.clone();
                        self.navigate(&a);
                    }
                    if ui.button("⌂").clicked() {
                        self.address.clear();
                        self.page = None;
                        self.layout = None;
                        self.search_result = None;
                    }
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.address)
                            .hint_text("Search Google or type a URL…")
                            .desired_width(430.0),
                    );
                    if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        let a = self.address.clone();
                        self.navigate(&a);
                    }
                    if ui
                        .button(egui::RichText::new("Go").color(egui::Color32::WHITE))
                        .clicked()
                    {
                        let a = self.address.clone();
                        self.navigate(&a);
                    }
                    if self.loading {
                        ui.spinner();
                    }
                });
            });

        let search_result = self.search_result.clone();
        let page_snapshot = self.page.clone();
        let layout_snapshot = self.layout.clone();
        let error_snapshot = self.error.clone();
        let mut clicked: Option<String> = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(outcome) = search_result {
                clicked = render_search_results(ui, &outcome);
                return;
            }
            if let Some(e) = &error_snapshot {
                ui.heading("Couldn't load page");
                ui.label(e);
                return;
            }
            if let (Some(page), Some(layout)) = (&page_snapshot, &layout_snapshot) {
                ui.heading(&page.title);
                ui.label(egui::RichText::new(&page.url).color(egui::Color32::GRAY));
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    paint_layout(ui, layout, &page, &mut self.textures);
                });
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(60.0);
                    ui.heading(egui::RichText::new("Liqiud").size(48.0).color(ACCENT));
                    ui.label(egui::RichText::new("A web browser rendered by a pure-Rust engine").size(16.0).color(egui::Color32::from_gray(170)));
                    ui.add_space(24.0);
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.address)
                                .hint_text("Search Google or type a URL…")
                                .desired_width(420.0),
                        );
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            let a = self.address.clone();
                            self.navigate(&a);
                        }
                        if ui.button(egui::RichText::new("Search").color(egui::Color32::WHITE)).clicked() {
                            let a = self.address.clone();
                            self.navigate(&a);
                        }
                    });
                    ui.add_space(20.0);
                    ui.horizontal(|ui| {
                        for (label, url) in [
                            ("Example", "https://example.com"),
                            ("Bot Uptime", "https://botuptime.net/"),
                            ("Rust", "https://www.rust-lang.org"),
                            ("Wikipedia", "https://en.wikipedia.org"),
                        ] {
                            if ui.button(label).clicked() {
                                self.navigate(url);
                            }
                        }
                    });
                    ui.add_space(24.0);
                    ui.label(egui::RichText::new("HTML + CSS + layout + painting in Rust. No Chromium, no JavaScript — scripts are not executed.").size(13.0).color(egui::Color32::from_gray(130)));
                });
            }
        });
        if let Some(url) = clicked {
            self.navigate(&url);
        }

        egui::TopBottomPanel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(20, 23, 29))
                    .inner_margin(egui::Margin::symmetric(10, 5)),
            )
            .show(ctx, |ui| {
                let status = if self.loading {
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

fn has_animation(box_: &LayoutBox) -> bool {
    box_.style.animation.is_some() || box_.children.iter().any(has_animation)
}

fn render_search_results(ui: &mut egui::Ui, outcome: &SearchOutcome) -> Option<String> {
    ui.heading(format!("Results for {:?}", outcome.query));
    ui.label(format!("via {}", outcome.engine.name()));
    if let Some(note) = &outcome.note {
        ui.label(egui::RichText::new(note).italics());
    }
    for (i, result) in outcome.results.iter().enumerate() {
        ui.separator();
        let label = format!("{}. {}", i + 1, result.title);
        if ui.button(egui::RichText::new(label).strong()).clicked() {
            return Some(result.visit_url.clone());
        }
        ui.label(egui::RichText::new(&result.display_url).color(egui::Color32::GRAY));
        if !result.snippet.is_empty() {
            ui.label(&result.snippet);
        }
    }
    None
}

/// Paint a layout tree into the egui canvas.
fn paint_layout(
    ui: &mut egui::Ui,
    layout: &Layout,
    page: &LoadedPage,
    textures: &mut HashMap<String, egui::TextureHandle>,
) {
    let (rect, _) = ui.allocate_exact_size(
        egui::Vec2::new(layout.width, layout.height.max(100.0)),
        egui::Sense::hover(),
    );
    let painter = ui.painter().clone();
    let time = ui.input(|i| i.time);
    paint_box(&painter, &layout.root, rect.min, page, textures, time, ui);
}

fn animation_offset(
    style: &liqiud::engine::style::ComputedStyle,
    keyframes: &[liqiud::engine::css::Keyframes],
    time: f64,
) -> (f32, f32, f32) {
    let Some(anim) = &style.animation else {
        return (0.0, 0.0, 1.0);
    };
    let Some(kf) = keyframes.iter().find(|k| k.name == anim.name) else {
        return (0.0, 0.0, 1.0);
    };
    let elapsed = time as f32 - anim.delay;
    if elapsed < 0.0 {
        return (0.0, 0.0, 1.0);
    }
    let t = if anim.infinite {
        (elapsed % anim.duration) / anim.duration
    } else {
        (elapsed / anim.duration).clamp(0.0, 1.0)
    };
    // Interpolate opacity and translate() between surrounding stops.
    let mut opacity = 1.0f32;
    let mut dx = 0.0f32;
    let mut dy = 0.0f32;
    let mut prev: Option<&(f32, Vec<liqiud::engine::css::Declaration>)> = None;
    for stop in &kf.stops {
        if stop.0 >= t {
            let next = stop;
            let (o, x, y) = eval_stop(next);
            if let Some(p) = prev {
                let (po, px, py) = eval_stop(p);
                let span = (next.0 - p.0).max(1e-6);
                let f = ((t - p.0) / span).clamp(0.0, 1.0);
                opacity = po + (o - po) * f;
                dx = px + (x - px) * f;
                dy = py + (y - py) * f;
            } else {
                opacity = o;
                dx = x;
                dy = y;
            }
            return (dx, dy, opacity);
        }
        prev = Some(stop);
    }
    if let Some(last) = kf.stops.last() {
        let (o, x, y) = eval_stop(last);
        return (x, y, o);
    }
    (0.0, 0.0, 1.0)
}

fn eval_stop(stop: &(f32, Vec<liqiud::engine::css::Declaration>)) -> (f32, f32, f32) {
    let mut opacity = 1.0f32;
    let mut dx = 0.0f32;
    let mut dy = 0.0f32;
    for decl in &stop.1 {
        match decl.name.as_str() {
            "opacity" => opacity = decl.value.parse().unwrap_or(1.0),
            "transform" => {
                if let Some(inner) = decl
                    .value
                    .split("translate(")
                    .nth(1)
                    .and_then(|s| s.split(')').next())
                {
                    let parts: Vec<&str> = inner.split(',').collect();
                    dx = parts
                        .first()
                        .and_then(|v| v.trim().trim_end_matches("px").parse().ok())
                        .unwrap_or(0.0);
                    dy = parts
                        .get(1)
                        .and_then(|v| v.trim().trim_end_matches("px").parse().ok())
                        .unwrap_or(0.0);
                }
            }
            _ => {}
        }
    }
    (opacity, dx, dy)
}

fn paint_box(
    painter: &egui::Painter,
    box_: &LayoutBox,
    origin: egui::Pos2,
    page: &LoadedPage,
    textures: &mut HashMap<String, egui::TextureHandle>,
    time: f64,
    ui: &egui::Ui,
) {
    if box_.style.visibility == "hidden" {
        return;
    }
    // Absolutely positioned boxes (menus, popups, decorations) are
    // placed by JS/CSS offsets this engine does not resolve; painting
    // them at flow position only creates overlap. Skip them.
    if box_.style.position == "absolute" || box_.style.position == "fixed" {
        return;
    }
    let (dx, dy, opacity) = animation_offset(&box_.style, &page.css.keyframes, time);
    let rect = egui::Rect::from_min_size(
        egui::Pos2::new(origin.x + box_.x + dx, origin.y + box_.y + dy),
        egui::Vec2::new(box_.width, box_.height),
    );
    if box_.width <= 0.0 || box_.height <= 0.0 {
        return;
    }
    let radius = egui::CornerRadius::same(box_.style.border_radius as u8);
    if let Some(bg) = box_.style.background {
        let mut color = egui::Color32::from_rgba_unmultiplied(bg[0], bg[1], bg[2], bg[3]);
        color = color.gamma_multiply(opacity);
        painter.rect_filled(rect, radius, color);
    }
    if box_.style.border_width.top.resolve(0.0) > 0.0
        || box_.style.border_width.left.resolve(0.0) > 0.0
    {
        let c = box_.style.border_color;
        painter.rect_stroke(
            rect,
            radius,
            egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]),
            ),
            egui::StrokeKind::Inside,
        );
    }
    if let Some(src) = &box_.image_src {
        if let Some(tex) = textures.get(src) {
            painter.image(
                tex.id(),
                rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        }
    }
    for child in &box_.children {
        paint_box(painter, child, origin, page, textures, time, ui);
    }
    for run in &box_.text_runs {
        let pos = egui::Pos2::new(origin.x + run.x + dx, origin.y + run.y + dy);
        let font = egui::FontId::new(run.font_size, egui::FontFamily::Proportional);
        let color = egui::Color32::from_rgba_unmultiplied(
            run.color[0],
            run.color[1],
            run.color[2],
            run.color[3],
        )
        .gamma_multiply(opacity);
        painter.text(pos, egui::Align2::LEFT_TOP, &run.text, font, color);
    }
}

fn main() -> eframe::Result {
    let initial_url = std::env::args().nth(1);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1900.0, 1000.0])
            .with_title("Liqiud"),
        ..Default::default()
    };
    eframe::run_native(
        "Liqiud",
        options,
        Box::new(move |cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.window_corner_radius = egui::CornerRadius::same(10);
            visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(8);
            visuals.widgets.active.corner_radius = egui::CornerRadius::same(8);
            visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(8);
            cc.egui_ctx.set_visuals(visuals);
            let mut app = App::new();
            if let Some(url) = initial_url {
                app.address = url.clone();
                app.navigate(&url);
            }
            Ok(Box::new(app))
        }),
    )
}
