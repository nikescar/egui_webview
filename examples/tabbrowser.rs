#![allow(clippy::needless_pass_by_value)] // It's ok here as it is an example
use eframe::{App, NativeOptions};
use egui::{CentralPanel, Context, Id, ScrollArea, SidePanel, TextEdit, TopBottomPanel, Widget};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use wry::raw_window_handle::HasWindowHandle;

use egui_webview::{init_webview, webview_end_frame, EguiWebView, WebViewEvent};

// --- Persistence ---

#[derive(Serialize, Deserialize, Default)]
struct SessionState {
    tabs: Vec<String>,
    #[serde(default)]
    active: usize,
}

fn config_dir() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".config").join("tabbrowser")
}

fn save_json<T: Serialize>(filename: &str, value: &T) {
    let dir = config_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(json) = serde_json::to_string(value) {
        let _ = std::fs::write(dir.join(filename), json);
    }
}

fn load_json<T: for<'de> Deserialize<'de> + Default>(filename: &str) -> T {
    let path = config_dir().join(filename);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

// --- URL normalization ---

fn normalize_url(url: &str) -> String {
    let lower = url.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

fn tab_label(url: &str) -> String {
    let s = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("www.");
    let end = s
        .char_indices()
        .nth(28)
        .map(|(i, _)| i)
        .unwrap_or(s.len());
    s[..end].to_string()
}

// --- WebBrowser (individual tab, always loaded) ---

pub struct WebBrowser {
    id: Id,
    url_bar: String,
    view: EguiWebView,
}

impl Drop for WebBrowser {
    fn drop(&mut self) {
        println!("🗑️  Dropping WebBrowser {:?}", self.id);
    }
}

impl WebBrowser {
    pub fn new(ctx: &Context, id: Id, url: &str, window: &impl HasWindowHandle) -> Self {
        let view = EguiWebView::new(ctx, id, window, |b| b.with_url(url));
        Self { id, url_bar: url.to_string(), view }
    }

    pub fn ui(&mut self, ctx: &Context) -> bool {
        let mut open = true;
        egui::Window::new("Browser")
            .id(self.id)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.set_width(800.0);
                    ui.set_height(1024.0);

                    if ui.button("◀").clicked() { self.view.back(); }
                    if ui.button("▶").clicked() { self.view.forward(); }
                    ui.label("URL:");

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.menu_button("☰", |ui| {
                            ui.set_min_width(150.0);
                            let _ = ui.button("I have no function");
                            let _ = ui.button("My existence is meaningless");
                            if ui.button("Why did you click me?").clicked() {
                                let _ = self.view.view.load_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ");
                            }
                        });

                        let btn_resp = ui.button("Open");
                        let text_resp = TextEdit::singleline(&mut self.url_bar)
                            .desired_width(ui.available_width())
                            .ui(ui);

                        if text_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            || btn_resp.clicked()
                        {
                            let url = normalize_url(&self.url_bar);
                            self.url_bar = url.clone();
                            let _ = self.view.view.load_url(&url);
                        }
                    });
                });

                self.view.ui(ui, ui.available_size()).events.into_iter().for_each(|e| {
                    if let WebViewEvent::Loaded(url) = e {
                        self.url_bar = url;
                    }
                });
            });

        if !open {
            println!("❌ Window {:?} close requested", self.id);
        }
        open
    }
}

// --- Tab (lazy: view created on first activation) ---

struct Tab {
    id: Id,
    url: String,
    view: Option<WebBrowser>,
}

impl Tab {
    fn unloaded(id: Id, url: String) -> Self {
        Self { id, url, view: None }
    }

    fn loaded(ctx: &Context, id: Id, url: &str, window: &impl HasWindowHandle) -> Self {
        Self { id, url: url.to_string(), view: Some(WebBrowser::new(ctx, id, url, window)) }
    }

    fn ensure_loaded(&mut self, ctx: &Context, window: &impl HasWindowHandle) {
        if self.view.is_none() {
            self.view = Some(WebBrowser::new(ctx, self.id, &self.url, window));
        }
    }

    fn current_url(&self) -> &str {
        self.view.as_ref().map(|b| b.url_bar.as_str()).unwrap_or(&self.url)
    }
}

// --- BrowserApp ---

pub struct BrowserApp {
    tabs: Vec<Tab>,
    active_tab: Option<usize>,
    sidebar_open: bool,
    url_input: String,
    next_tab_id: usize,
    initialized: bool,
    pending_session: SessionState,
    favorites: Vec<String>,
}

impl BrowserApp {
    pub fn new() -> Self {
        let pending_session = load_json::<SessionState>("lasttab");
        let favorites = load_json::<Vec<String>>("favorites");
        Self {
            tabs: Vec::new(),
            active_tab: None,
            sidebar_open: true,
            url_input: String::new(),
            next_tab_id: 0,
            initialized: false,
            pending_session,
            favorites,
        }
    }

    fn new_tab_id(&mut self) -> Id {
        let id = Id::new(format!("tab_{}", self.next_tab_id));
        self.next_tab_id += 1;
        id
    }

    fn add_tab(&mut self, ctx: &Context, frame: &impl HasWindowHandle, url: &str) {
        let url = normalize_url(url);
        let id = self.new_tab_id();
        self.tabs.push(Tab::loaded(ctx, id, &url, frame));
        self.active_tab = Some(self.tabs.len() - 1);
        self.url_input = url;
    }

    fn close_tab(&mut self, idx: usize) {
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active_tab = None;
            self.url_input.clear();
        } else if let Some(active) = self.active_tab {
            if active >= self.tabs.len() {
                self.active_tab = Some(self.tabs.len() - 1);
            } else if idx <= active && active > 0 {
                self.active_tab = Some(active - 1);
            }
            if let Some(new_active) = self.active_tab {
                self.url_input = self.tabs[new_active].current_url().to_string();
            }
        }
    }

    fn navigate_active(&mut self, url: &str) {
        let url = normalize_url(url);
        self.url_input = url.clone();
        if let Some(idx) = self.active_tab {
            if let Some(browser) = &mut self.tabs[idx].view {
                if let Err(e) = browser.view.view.load_url(&url) {
                    eprintln!("Failed to load URL: {e}");
                }
            }
            self.tabs[idx].url = url;
        }
    }

    fn star_current(&mut self) {
        let url = self.url_input.clone();
        if url.is_empty() { return; }
        self.favorites.retain(|f| f != &url);
        self.favorites.insert(0, url);
        save_json("favorites", &self.favorites);
    }

    pub fn ui(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        // Lazy-create view for active tab (one frame after switch)
        if let Some(idx) = self.active_tab {
            self.tabs[idx].ensure_loaded(ctx, frame);
        }

        // 1. Favorites sidebar
        SidePanel::left("browser_sidebar")
            .resizable(true)
            .default_width(160.0)
            .width_range(80.0..=300.0)
            .show_animated(ctx, self.sidebar_open, |ui| {
                ui.vertical_centered(|ui| {
                    ui.heading("⭐ Favorites");
                });
                ui.separator();

                if self.favorites.is_empty() {
                    ui.label("No favorites yet.");
                    ui.label("Click ★ to add one.");
                } else {
                    let mut load_url: Option<String> = None;
                    ScrollArea::vertical().show(ui, |ui| {
                        for fav in &self.favorites {
                            let label = fav
                                .trim_start_matches("https://")
                                .trim_start_matches("http://");
                            if ui.button(label).clicked() {
                                load_url = Some(fav.clone());
                            }
                        }
                    });
                    if let Some(url) = load_url {
                        self.url_input = url.clone();
                        if let Some(idx) = self.active_tab {
                            if let Some(browser) = &mut self.tabs[idx].view {
                                let _ = browser.view.view.load_url(&url);
                            }
                            self.tabs[idx].url = url;
                        }
                    }
                }
            });

        // 2. Top Toolbar
        TopBottomPanel::top("browser_toolbar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let toggle_label = if self.sidebar_open { "◀◀" } else { "▶▶" };
                if ui.button(toggle_label).clicked() {
                    self.sidebar_open = !self.sidebar_open;
                }

                ui.separator();

                if ui.button("◀").clicked() {
                    if let Some(idx) = self.active_tab {
                        if let Some(b) = &mut self.tabs[idx].view { b.view.back(); }
                    }
                }
                if ui.button("▶").clicked() {
                    if let Some(idx) = self.active_tab {
                        if let Some(b) = &mut self.tabs[idx].view { b.view.forward(); }
                    }
                }

                ui.separator();

                ui.label("URL:");
                let response = ui.add(
                    TextEdit::singleline(&mut self.url_input)
                        .desired_width(ui.available_width() - 80.0)
                );

                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let url = self.url_input.clone();
                    self.navigate_active(&url);
                }

                if ui.button("Go").clicked() {
                    let url = self.url_input.clone();
                    self.navigate_active(&url);
                }

                if ui.button("★").clicked() {
                    self.star_current();
                }
            });
        });

        // 3. Central Panel
        CentralPanel::default().show(ctx, |ui| {
            if self.tabs.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.vertical_centered(|ui| {
                        ui.heading("No tabs open");
                        ui.label("Click '+' to create a new tab.");
                        ui.add_space(20.0);
                        if ui.button("+ New Tab").clicked() {
                            self.add_tab(ui.ctx(), frame, "https://dure.app");
                        }
                    });
                });
            } else {
                egui::ScrollArea::horizontal().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut tab_to_close: Option<usize> = None;
                        let mut tab_to_switch: Option<usize> = None;

                        for (idx, tab) in self.tabs.iter().enumerate() {
                            ui.group(|ui| {
                                ui.horizontal(|ui| {
                                    let label = tab_label(tab.current_url());
                                    if ui.selectable_label(
                                        self.active_tab == Some(idx),
                                        &label,
                                    ).clicked() {
                                        tab_to_switch = Some(idx);
                                    }
                                    if ui.small_button("×").clicked() {
                                        tab_to_close = Some(idx);
                                    }
                                });
                            });
                        }

                        if ui.button("+").clicked() {
                            self.add_tab(ui.ctx(), frame, "https://dure.app");
                        }

                        if let Some(idx) = tab_to_switch {
                            self.active_tab = Some(idx);
                            self.url_input = self.tabs[idx].current_url().to_string();
                        }
                        if let Some(idx) = tab_to_close {
                            self.close_tab(idx);
                        }
                    });
                });

                ui.separator();

                let mut active_loaded_url: Option<String> = None;

                for (idx, tab) in self.tabs.iter_mut().enumerate() {
                    let is_active = Some(idx) == self.active_tab;
                    let size = if is_active { ui.available_size() } else { egui::vec2(0.0, 0.0) };

                    if let Some(browser) = &mut tab.view {
                        let tab_id = browser.id;
                        // Render inside push_id, extract events without keeping closure alive
                        let events = {
                            let view = &mut browser.view;
                            ui.push_id(tab_id, |ui| view.ui(ui, size)).inner.events
                        };
                        for event in events {
                            if let WebViewEvent::Loaded(url) = event {
                                browser.url_bar = url.clone();
                                tab.url = url.clone();
                                if is_active {
                                    active_loaded_url = Some(url);
                                }
                            }
                        }
                    }
                }

                // Only update url_input on actual navigation, not every frame
                if let Some(url) = active_loaded_url {
                    self.url_input = url;
                }
            }
        });
    }
}

impl App for BrowserApp {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        #[cfg(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
        ))]
        {
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
        }

        if !self.initialized {
            init_webview(ctx);
            egui_extras::install_image_loaders(ctx);
            self.initialized = true;

            let session = std::mem::take(&mut self.pending_session);
            if session.tabs.is_empty() {
                // No saved session — open default tab (loaded immediately)
                let id = self.new_tab_id();
                self.tabs.push(Tab::loaded(ctx, id, "https://dure.app", frame));
                self.active_tab = Some(0);
                self.url_input = "https://dure.app".to_string();
            } else {
                let active = session.active.min(session.tabs.len().saturating_sub(1));
                for (i, url) in session.tabs.into_iter().enumerate() {
                    let id = self.new_tab_id();
                    if i == active {
                        // Only the active tab loads immediately
                        self.tabs.push(Tab::loaded(ctx, id, &url, frame));
                    } else {
                        self.tabs.push(Tab::unloaded(id, url));
                    }
                }
                self.active_tab = Some(active);
                self.url_input = self.tabs[active].current_url().to_string();
            }
        }

        ctx.request_repaint();
        self.ui(ctx, frame);
        webview_end_frame(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let session = SessionState {
            tabs: self.tabs.iter().map(|t| t.current_url().to_string()).collect(),
            active: self.active_tab.unwrap_or(0),
        };
        save_json("lasttab", &session);
        save_json("favorites", &self.favorites);

        // Hide and drop webviews before winit's X11 XIM cleanup.
        // Without this, winit panics with GLXBadWindow when unfocusing
        // the input context on a child GLX window that's already gone.
        for tab in &mut self.tabs {
            if let Some(b) = &mut tab.view {
                b.view.view.set_visible(false).ok();
            }
        }
        self.tabs.clear();
    }
}

pub fn main() -> eframe::Result<()> {
    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    ))]
    gtk::init().expect("Failed to initialize GTK");

    let native_options = NativeOptions::default();
    eframe::run_native(
        "Tabbed Browser",
        native_options,
        Box::new(|_cc| Ok(Box::new(BrowserApp::new()))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_adds_https() {
        assert_eq!(normalize_url("example.com"), "https://example.com");
    }

    #[test]
    fn normalize_keeps_https() {
        assert_eq!(normalize_url("https://example.com"), "https://example.com");
    }

    #[test]
    fn normalize_keeps_http() {
        assert_eq!(normalize_url("http://example.com"), "http://example.com");
    }

    #[test]
    fn normalize_uppercase_scheme_preserved() {
        assert_eq!(normalize_url("HTTPS://example.com"), "HTTPS://example.com");
    }

    #[test]
    fn normalize_empty_string() {
        assert_eq!(normalize_url(""), "https://");
    }

    #[test]
    fn normalize_path_only_url() {
        assert_eq!(normalize_url("dure.app/path"), "https://dure.app/path");
    }

    #[test]
    fn tab_label_strips_scheme() {
        assert_eq!(tab_label("https://example.com/path"), "example.com/path");
    }

    #[test]
    fn tab_label_strips_http() {
        assert_eq!(tab_label("http://example.com"), "example.com");
    }

    #[test]
    fn tab_label_strips_www() {
        assert_eq!(tab_label("https://www.example.com"), "example.com");
    }

    #[test]
    fn tab_label_truncates_long_url() {
        let url = "https://example.com/a/very/long/path/that/exceeds/limit";
        assert!(tab_label(url).chars().count() <= 28);
    }

    #[test]
    fn session_state_roundtrip() {
        let s = SessionState {
            tabs: vec!["https://a.com".to_string(), "https://b.com".to_string()],
            active: 1,
        };
        let json = serde_json::to_string(&s).unwrap();
        let parsed: SessionState = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.tabs, s.tabs);
        assert_eq!(parsed.active, 1);
    }

    #[test]
    fn session_state_default_on_bad_json() {
        let result: SessionState = serde_json::from_str("not json").unwrap_or_default();
        assert!(result.tabs.is_empty());
        assert_eq!(result.active, 0);
    }

    #[test]
    fn session_active_clamps_to_last() {
        // If active index is out of bounds, min() clamps it
        let tabs = vec!["https://a.com".to_string()];
        let active = 5usize.min(tabs.len().saturating_sub(1));
        assert_eq!(active, 0);
    }

    #[test]
    fn favorites_latest_first() {
        let mut favs = vec!["https://a.com".to_string()];
        let url = "https://b.com".to_string();
        favs.retain(|f| f != &url);
        favs.insert(0, url);
        assert_eq!(favs[0], "https://b.com");
        assert_eq!(favs[1], "https://a.com");
    }

    #[test]
    fn favorites_dedup_moves_to_front() {
        let mut favs = vec!["https://b.com".to_string(), "https://a.com".to_string()];
        let url = "https://a.com".to_string();
        favs.retain(|f| f != &url);
        favs.insert(0, url);
        assert_eq!(favs, vec!["https://a.com", "https://b.com"]);
    }

    #[test]
    fn favorites_no_duplicate_after_re_add() {
        let mut favs = vec!["https://a.com".to_string(), "https://b.com".to_string()];
        let url = "https://a.com".to_string();
        favs.retain(|f| f != &url);
        favs.insert(0, url);
        assert_eq!(favs.len(), 2);
    }
}
