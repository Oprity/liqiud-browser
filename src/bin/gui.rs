//! Liqiud GUI — 100% Rust.
//!
//! The rendering engine (HTML + CSS + layout + painting) lives in
//! `liqiud::engine`. Pages are fetched, parsed, styled and laid out
//! by Rust code, then painted with egui. No WebView, no Chromium,
//! no JavaScript engine — scripts are not executed.
//!
//! ```text
//! cargo run --features gui --bin liqiud-gui [url]
//! ```

use eframe::egui;
use liqiud::addr::{Engine, resolve};
use liqiud::engine::layout::{Layout, LayoutBox, TextMeasurer};
use liqiud::engine::{LoadedPage, compute_styles, layout_document, load as engine_load};
use liqiud::fetch::fetch_bytes;
use liqiud::profile::Profile;
use liqiud::search::{SearchOutcome, search};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

const ACCENT: egui::Color32 = egui::Color32::from_rgb(64, 169, 255);
const DOWNLOAD_EXTS: [&str; 8] = ["zip", "tar", "gz", "rar", "7z", "exe", "msi", "dmg"];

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

enum JobKind {
    Page(LoadedPage),
    Search(SearchOutcome),
    Error(String),
    Downloaded(String),
}

struct Job {
    tab_id: usize,
    kind: JobKind,
}

#[derive(Default)]
struct Tab {
    id: usize,
    address: String,
    loading: bool,
    history: Vec<String>,
    history_index: Option<usize>,
    page: Option<LoadedPage>,
    layout: Option<Layout>,
    layout_width: f32,
    search_result: Option<SearchOutcome>,
    error: Option<String>,
    status: Option<String>,
}

impl Tab {
    fn new(id: usize) -> Self {
        Tab {
            id,
            ..Default::default()
        }
    }

    fn push_history(&mut self, url: String) {
        if let Some(i) = self.history_index {
            self.history.truncate(i + 1);
        }
        self.history.push(url);
        self.history_index = Some(self.history.len() - 1);
    }

    fn title(&self) -> String {
        self.page
            .as_ref()
            .map(|p| p.title.clone())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| self.address.clone())
    }
}

struct App {
    tabs: Vec<Tab>,
    active: usize,
    next_id: usize,
    profile: Profile,
    textures: HashMap<String, egui::TextureHandle>,
    rx: Receiver<Job>,
    tx: Sender<Job>,
    show_history: bool,
    show_settings: bool,
    import_msg: Option<String>,
}

impl App {
    fn new() -> Self {
        let (tx, rx) = channel();
        App {
            tabs: vec![Tab::new(0)],
            active: 0,
            next_id: 1,
            profile: Profile::load(),
            textures: HashMap::new(),
            rx,
            tx,
            show_history: false,
            show_settings: false,
            import_msg: None,
        }
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    fn engine(&self) -> Engine {
        match self.profile.settings.engine.as_str() {
            "bing" => Engine::Bing,
            "duckduckgo" => Engine::DuckDuckGo,
            _ => Engine::Google,
        }
    }

    fn new_tab(&mut self, url: Option<String>) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab::new(id));
        self.active = self.tabs.len() - 1;
        if let Some(url) = url {
            self.tab_mut().address = url.clone();
            self.navigate(&url);
        }
    }

    fn close_tab(&mut self, idx: usize) {
        if self.tabs.len() <= 1 {
            self.tabs[idx] = Tab::new(self.tabs[idx].id);
            return;
        }
        self.tabs.remove(idx);
        if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
    }

    fn navigate(&mut self, input: &str) {
        let input = input.trim().to_string();
        if input.is_empty() {
            return;
        }
        let tab_id = self.tab_mut().id;
        let engine = self.engine();
        let tx = self.tx.clone();
        self.tab_mut().loading = true;
        self.tab_mut().error = None;
        self.tab_mut().search_result = None;
        self.tab_mut().status = None;
        std::thread::spawn(move || {
            let kind = match resolve(&input, engine) {
                None => JobKind::Error("empty address".into()),
                Some(resolved) if resolved.is_search => {
                    match search(resolved.query.as_deref().unwrap_or_default(), engine) {
                        Ok(outcome) => JobKind::Search(outcome),
                        Err(e) => JobKind::Error(format!("{e:#}")),
                    }
                }
                Some(resolved) if is_download(&resolved.url) => download(&resolved.url),
                Some(resolved) => match engine_load(&resolved.url) {
                    Ok(page) => JobKind::Page(page),
                    Err(e) => JobKind::Error(format!("{e:#}")),
                },
            };
            let _ = tx.send(Job { tab_id, kind });
        });
    }

    fn go_back(&mut self) {
        if let Some(i) = self.tab_mut().history_index
            && i > 0
        {
            let url = self.tab_mut().history[i - 1].clone();
            self.tab_mut().history_index = Some(i - 1);
            self.tab_mut().address = url.clone();
            self.navigate(&url);
        }
    }

    fn go_forward(&mut self) {
        let next = self
            .tab_mut()
            .history_index
            .is_some_and(|i| i + 1 < self.tab_mut().history.len());
        if next {
            let i = self.tab_mut().history_index.unwrap() + 1;
            let url = self.tab_mut().history[i].clone();
            self.tab_mut().history_index = Some(i);
            self.tab_mut().address = url.clone();
            self.navigate(&url);
        }
    }

    fn set_zoom(&mut self, ctx: &egui::Context, zoom: f32) {
        let zoom = zoom.clamp(0.5, 2.0);
        if (self.profile.settings.zoom - zoom).abs() < 0.001 {
            return;
        }
        self.profile.settings.zoom = zoom;
        self.profile.save();
        if self.tab_mut().page.is_some() {
            self.tab_mut().layout = None;
            self.build_layout(ctx);
        }
    }

    fn build_layout(&mut self, ctx: &egui::Context) {
        let Some(page) = self.tab_mut().page.clone() else {
            return;
        };
        let zoom = self.profile.settings.zoom.max(0.1);
        let width = (ctx.viewport_rect().width() / zoom).max(320.0);
        self.tab_mut().layout_width = width;
        let styles = compute_styles(&page.dom, &page.css, width);
        let measurer = EguiMeasurer { ctx };
        let layout = layout_document(&page.dom, &styles, width, &measurer);
        // Rasterize inline SVGs at their laid-out sizes.
        if self.profile.settings.load_images {
            collect_svg_textures(ctx, &layout.root, &mut self.textures);
        }
        self.tab_mut().layout = Some(layout);
        if !self.profile.settings.load_images {
            return;
        }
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

/// Walk a layout tree and rasterize inline SVG boxes with resvg.
fn collect_svg_textures(
    ctx: &egui::Context,
    box_: &LayoutBox,
    textures: &mut HashMap<String, egui::TextureHandle>,
) {
    if let Some(src) = &box_.image_src {
        if let Some(svg) = src.strip_prefix("svg:") {
            let key = src.clone();
            if !textures.contains_key(&key) {
                let w = (box_.width.max(1.0) * 2.0) as u32;
                let h = (box_.height.max(1.0) * 2.0) as u32;
                if let Some(pixmap) = render_svg(svg, w, h) {
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [w as usize, h as usize],
                        pixmap.data(),
                    );
                    textures.insert(
                        key,
                        ctx.load_texture(
                            format!("svg:{}", w),
                            color,
                            egui::TextureOptions::default(),
                        ),
                    );
                }
            }
        }
    }
    for child in &box_.children {
        collect_svg_textures(ctx, child, textures);
    }
}

fn render_svg(svg: &str, w: u32, h: u32) -> Option<tiny_skia::Pixmap> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
    let scale = (w as f32 / tree.size().width().max(1.0))
        .min(h as f32 / tree.size().height().max(1.0));
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(pixmap)
}

fn is_download(url: &str) -> bool {
    let path = url.split('?').next().unwrap_or(url);
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| DOWNLOAD_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn download(url: &str) -> JobKind {
    match fetch_bytes(url) {
        Ok((_, bytes)) => {
            let name = url
                .split('?')
                .next()
                .unwrap_or(url)
                .rsplit('/')
                .next()
                .filter(|n| !n.is_empty())
                .unwrap_or("download.bin")
                .to_string();
            let dir = std::env::var("USERPROFILE")
                .map(|h| std::path::PathBuf::from(h).join("Downloads"))
                .unwrap_or_else(|_| std::path::PathBuf::from("Downloads"));
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join(&name);
            match std::fs::write(&path, &bytes) {
                Ok(()) => JobKind::Downloaded(path.display().to_string()),
                Err(e) => JobKind::Error(format!("download failed: {e}")),
            }
        }
        Err(e) => JobKind::Error(format!("download failed: {e:#}")),
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Handle keyboard zoom shortcuts.
        let mut zoom_delta: Option<f32> = None;
        ctx.input(|i| {
            if i.modifiers.ctrl || i.modifiers.command {
                if i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus) {
                    zoom_delta = Some(0.1);
                } else if i.key_pressed(egui::Key::Minus) {
                    zoom_delta = Some(-0.1);
                } else if i.key_pressed(egui::Key::Num0) {
                    zoom_delta = Some(0.0);
                }
            }
        });
        if let Some(d) = zoom_delta {
            let z = if d == 0.0 {
                1.0
            } else {
                self.profile.settings.zoom + d
            };
            self.set_zoom(ctx, z);
        }

        while let Ok(job) = self.rx.try_recv() {
            let Some(tab) = self.tabs.iter_mut().find(|t| t.id == job.tab_id) else {
                continue;
            };
            tab.loading = false;
            match job.kind {
                JobKind::Page(page) => {
                    let url = page.url.clone();
                    let title = page.title.clone();
                    self.profile.add_history(url.clone(), title);
                    self.profile.save();
                    tab.push_history(url.clone());
                    tab.address = url;
                    tab.page = Some(page);
                    tab.layout = None;
                }
                JobKind::Search(outcome) => {
                    tab.search_result = Some(outcome);
                }
                JobKind::Error(e) => {
                    tab.error = Some(e);
                }
                JobKind::Downloaded(path) => {
                    tab.status = Some(format!("Downloaded to {path}"));
                    tab.error = None;
                }
            }
        }
        // Rebuild the layout when the viewport width changes
        // (window resize, first-frame race) so the page never
        // stays laid out for a stale size.
        let vw = (ctx.viewport_rect().width() / self.profile.settings.zoom.max(0.1)).max(320.0);
        if self.tab_mut().page.is_some()
            && (self.tab_mut().layout.is_none() || (vw - self.tab_mut().layout_width).abs() > 2.0)
        {
            self.build_layout(ctx);
        }
        let animations_on = self.profile.settings.animations;
        if animations_on
            && self
                .tab_mut()
                .layout
                .as_ref()
                .is_some_and(|l| has_animation(&l.root))
        {
            ctx.request_repaint_after(Duration::from_millis(16));
        }

        // --- Chrome-style tab strip + toolbar ---
        let tab_titles: Vec<String> = self
            .tabs
            .iter()
            .map(|t| {
                if t.loading {
                    "…".to_string()
                } else if t.title().is_empty() {
                    "New tab".to_string()
                } else {
                    t.title()
                }
            })
            .collect();
        let (can_back, can_forward, mut addr) = {
            let tab = self.tab_mut();
            (
                tab.history_index.is_some_and(|i| i > 0),
                tab.history_index.is_some_and(|i| i + 1 < tab.history.len()),
                tab.address.clone(),
            )
        };
        let bookmarked = self.profile.is_bookmarked(&addr);
        let mut go: Option<String> = None;
        let mut action: Option<&str> = None;
        let mut menu_action: Option<&str> = None;
        egui::TopBottomPanel::top("chrome")
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(32, 33, 36))
                    .inner_margin(egui::Margin::symmetric(8, 4)),
            )
            .show(ctx, |ui| {
                // Tab strip (Chrome-style rounded tabs)
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    for (i, title) in tab_titles.iter().enumerate() {
                        let active = i == self.active;
                        let frame = egui::Frame::new()
                            .fill(if active {
                                egui::Color32::from_rgb(60, 64, 67)
                            } else {
                                egui::Color32::from_rgb(32, 33, 36)
                            })
                            .corner_radius(egui::CornerRadius::same(8))
                            .inner_margin(egui::Margin::symmetric(10, 5));
                        let mut tab_clicked = false;
                        let resp = frame.show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("●")
                                        .color(ACCENT)
                                        .size(9.0),
                                );
                                ui.label(
                                    egui::RichText::new(title)
                                        .color(egui::Color32::from_gray(230))
                                        .size(13.0),
                                );
                                if ui.small_button("×").clicked() {
                                    action = Some("close_tab");
                                    self.close_tab(i);
                                }
                            });
                        });
                        if resp.response.clicked() {
                            tab_clicked = true;
                        }
                        if tab_clicked {
                            self.active = i;
                        }
                    }
                    if ui
                        .add(egui::Button::new("+").corner_radius(egui::CornerRadius::same(8)))
                        .clicked()
                    {
                        self.new_tab(None);
                    }
                });
                // Toolbar: nav buttons + pill address bar + menu
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let nav_btn = |ui: &mut egui::Ui, label: &str| {
                        ui.add(
                            egui::Button::new(egui::RichText::new(label).size(15.0))
                                .corner_radius(egui::CornerRadius::same(16)),
                        )
                    };
                    let back = nav_btn(ui, "←");
                    if back.clicked() {
                        action = Some("back");
                    }
                    let fwd = nav_btn(ui, "→");
                    if fwd.clicked() {
                        action = Some("forward");
                    }
                    let rel = nav_btn(ui, "⟳");
                    if rel.clicked() {
                        action = Some("reload");
                    }
                    let _ = (can_back, can_forward);
                    // Address pill
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut addr)
                            .hint_text(format!("Search {} or type a URL", self.engine().name()))
                            .desired_width(560.0)
                            .frame(true),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        go = Some(addr.clone());
                    }
                    if self.tab_mut().loading {
                        ui.spinner();
                    }
                    if ui
                        .add(
                            egui::Button::new(if bookmarked { "★" } else { "☆" })
                                .corner_radius(egui::CornerRadius::same(16)),
                        )
                        .clicked()
                    {
                        action = Some("bookmark");
                    }
                    let menu_resp = ui.add(
                        egui::Button::new("⋮").corner_radius(egui::CornerRadius::same(16)),
                    );
                    egui::containers::Popup::menu(&menu_resp).show(|ui| {
                                ui.set_min_width(260.0);
                                ui.label(egui::RichText::new("Liqiud").strong());
                                ui.label("Signed in as iiSFAH");
                                ui.separator();
                                if ui.button("History").clicked() {
                                    menu_action = Some("history");
                                }
                                if ui.button("Downloads").clicked() {
                                    menu_action = Some("downloads");
                                }
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.label("Zoom");
                                    if ui.button("−").clicked() {
                                        menu_action = Some("zoom_out");
                                    }
                                    ui.label(format!(
                                        "{}%",
                                        (self.profile.settings.zoom * 100.0).round() as i32
                                    ));
                                    if ui.button("+").clicked() {
                                        menu_action = Some("zoom_in");
                                    }
                                });
                                ui.separator();
                                if ui.button("Settings").clicked() {
                                    menu_action = Some("settings");
                                }
                                if ui.button("Flags").clicked() {
                                    menu_action = Some("flags");
                                }
                            });
                });
                // Bookmarks bar
                if self.profile.settings.show_bookmarks_bar && !self.profile.bookmarks.is_empty() {
                    ui.add_space(4.0);
                    let bookmarks = self.profile.bookmarks.clone();
                    ui.horizontal(|ui| {
                        for bm in bookmarks {
                            if ui
                                .add(
                                    egui::Button::new(&bm.name)
                                        .corner_radius(egui::CornerRadius::same(6)),
                                )
                                .clicked()
                            {
                                go = Some(bm.url);
                            }
                        }
                    });
                }
            });
        if self.tab_mut().address != addr {
            self.tab_mut().address = addr.clone();
        }
        match action {
            Some("back") => self.go_back(),
            Some("forward") => self.go_forward(),
            Some("reload") => {
                let a = self.tab_mut().address.clone();
                self.navigate(&a);
            }
            Some("bookmark") => {
                let tab = self.tab_mut();
                let (name, url) = (tab.title(), tab.address.clone());
                self.profile.toggle_bookmark(name, url);
                self.profile.save();
            }
            Some("close_tab") => {}
            _ => {}
        }
        match menu_action {
            Some("history") => {
                self.show_history = true;
                self.show_settings = false;
            }
            Some("settings") | Some("flags") => {
                self.show_settings = true;
                self.show_history = false;
            }
            Some("zoom_out") => {
                let z = self.profile.settings.zoom - 0.1;
                self.set_zoom(ctx, z);
            }
            Some("zoom_in") => {
                let z = self.profile.settings.zoom + 0.1;
                self.set_zoom(ctx, z);
            }
            Some("downloads") => {
                self.tab_mut().status = Some("Downloads are saved to ~/Downloads".to_string());
            }
            _ => {}
        }
        if let Some(url) = go {
            self.navigate(&url);
        }

        // --- Side panel: history or settings ---
        if self.show_history || self.show_settings {
            egui::SidePanel::right("side")
                .default_width(300.0)
                .show(ctx, |ui| {
                    if self.show_history {
                        ui.heading("History");
                        if ui.button("Clear history").clicked() {
                            self.profile.history.clear();
                            self.profile.save();
                        }
                        ui.separator();
                        let history: Vec<(String, String)> = self
                            .profile
                            .history
                            .iter()
                            .rev()
                            .map(|e| (e.title.clone(), e.url.clone()))
                            .collect();
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for (title, url) in history {
                                if ui.button(egui::RichText::new(&title).strong()).clicked() {
                                    self.navigate(&url);
                                }
                                ui.label(egui::RichText::new(&url).color(egui::Color32::GRAY));
                            }
                        });
                    } else {
                        ui.heading("Settings");
                        ui.label("Search engine");
                        for (label, value) in [
                            ("Google", "google"),
                            ("Bing", "bing"),
                            ("DuckDuckGo", "duckduckgo"),
                        ] {
                            if ui
                                .selectable_label(self.profile.settings.engine == value, label)
                                .clicked()
                            {
                                self.profile.settings.engine = value.into();
                                self.profile.save();
                            }
                        }
                        ui.separator();
                        ui.label("Zoom");
                        ui.horizontal(|ui| {
                            let mut z = self.profile.settings.zoom;
                            if ui
                                .add(egui::Slider::new(&mut z, 0.5..=2.0).show_value(true))
                                .changed()
                            {
                                self.set_zoom(ctx, z);
                            }
                        });
                        let mut dirty = false;
                        dirty |= ui
                            .checkbox(&mut self.profile.settings.animations, "CSS animations")
                            .changed();
                        dirty |= ui
                            .checkbox(&mut self.profile.settings.load_images, "Load images")
                            .changed();
                        dirty |= ui
                            .checkbox(
                                &mut self.profile.settings.show_bookmarks_bar,
                                "Bookmarks bar",
                            )
                            .changed();
                        if dirty {
                            self.profile.save();
                            if self.tab_mut().page.is_some() {
                                self.tab_mut().layout = None;
                                self.build_layout(ctx);
                            }
                        }
                        ui.separator();
                        ui.heading("Flags");
                        ui.label("liqiud://flags");
                        flag_row(ui, "CSS animations", self.profile.settings.animations);
                        flag_row(ui, "Image loading", self.profile.settings.load_images);
                        flag_row(ui, "JavaScript execution", false);
                        ui.label(
                            egui::RichText::new(
                                "JavaScript is not implemented in this Rust engine.",
                            )
                            .italics(),
                        );
                        ui.separator();
                        ui.heading("Import");
                        if ui
                            .button("Import bookmarks from Chrome / Edge / Brave")
                            .clicked()
                        {
                            let added = self.profile.import_browser_bookmarks();
                            self.profile.save();
                            self.import_msg = Some(format!("Imported {added} bookmarks"));
                        }
                        if let Some(msg) = &self.import_msg {
                            ui.label(msg);
                        }
                    }
                });
        }

        // --- Page content ---
        let tab_snapshot = self.tabs[self.active].clone_snapshot();
        let mut clicked: Option<String> = None;
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(outcome) = &tab_snapshot.search_result {
                clicked = render_search_results(ui, outcome);
                return;
            }
            if let Some(e) = &tab_snapshot.error {
                ui.heading("Couldn't load page");
                ui.label(e);
                return;
            }
            if let Some(status) = &tab_snapshot.status {
                ui.label(status);
                return;
            }
            if let (Some(page), Some(layout)) =
                (&tab_snapshot.page, &tab_snapshot.layout)
            {
                ui.heading(&page.title);
                ui.label(egui::RichText::new(&page.url).color(egui::Color32::GRAY));
                ui.separator();
                egui::ScrollArea::vertical().show(ui, |ui| {
                    paint_layout(ui, layout, page, &mut self.textures);
                });
            } else {
                // Google-style new tab page
                ui.vertical_centered(|ui| {
                    ui.add_space(120.0);
                    ui.heading(
                        egui::RichText::new("Liqiud")
                            .size(64.0)
                            .color(egui::Color32::WHITE),
                    );
                    ui.add_space(28.0);
                    let mut ntp_addr = self.tab_mut().address.clone();
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut ntp_addr)
                            .hint_text("Search Google or type a URL")
                            .desired_width(640.0)
                            .frame(true),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        self.tab_mut().address = ntp_addr.clone();
                        self.navigate(&ntp_addr);
                    }
                    ui.add_space(28.0);
                    ui.horizontal(|ui| {
                        for (label, url) in [
                            ("Example", "https://example.com"),
                            ("Bot Uptime", "https://botuptime.net/"),
                            ("Rust", "https://www.rust-lang.org"),
                            ("Wikipedia", "https://en.wikipedia.org"),
                        ] {
                            if ui
                                .add(
                                    egui::Button::new(label)
                                        .corner_radius(egui::CornerRadius::same(20))
                                        .min_size(egui::Vec2::new(120.0, 40.0)),
                                )
                                .clicked()
                            {
                                self.navigate(url);
                            }
                        }
                    });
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
                let tab = self.tab_mut();
                let status = if tab.loading {
                    "Loading…".to_string()
                } else if !tab.title().is_empty() {
                    tab.title()
                } else {
                    tab.address.clone()
                };
                ui.label(egui::RichText::new(status).color(egui::Color32::from_gray(160)));
            });
    }
}

fn flag_row(ui: &mut egui::Ui, name: &str, enabled: bool) {
    ui.horizontal(|ui| {
        ui.label(name);
        ui.label(if enabled { "Enabled" } else { "Disabled" });
    });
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

impl Tab {
    fn clone_snapshot(&self) -> TabSnapshot {
        TabSnapshot {
            address: self.address.clone(),
            page: self.page.clone(),
            layout: self.layout.clone(),
            layout_width: self.layout_width,
            search_result: self.search_result.clone(),
            error: self.error.clone(),
            status: self.status.clone(),
        }
    }
}

struct TabSnapshot {
    address: String,
    page: Option<LoadedPage>,
    layout: Option<Layout>,
    layout_width: f32,
    search_result: Option<SearchOutcome>,
    error: Option<String>,
    status: Option<String>,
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
        painter.text(pos, egui::Align2::LEFT_TOP, &run.text, font.clone(), color);
        if run.bold {
            // The default font has no bold variant; embolden by
            // painting the run once more, offset by a fraction of
            // a pixel.
            let bold_pos = egui::Pos2::new(pos.x + 0.8, pos.y);
            painter.text(bold_pos, egui::Align2::LEFT_TOP, &run.text, font, color);
        }
    }
}

fn main() -> eframe::Result {
    let initial_url = std::env::args().nth(1);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1900.0, 1000.0])
            .with_title("Liqiud"),
        // No persisted window/scroll state: every launch starts
        // fresh at the top of the page.
        persistence_path: None,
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
                app.tab_mut().address = url.clone();
                app.navigate(&url);
            }
            Ok(Box::new(app))
        }),
    )
}
