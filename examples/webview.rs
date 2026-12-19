#![allow(clippy::needless_pass_by_value)] // It's ok here as it is an example
use eframe::{emath::Align, NativeOptions};
use egui::{CentralPanel, Context, Id, Layout, Popup, TextEdit, Widget, Window};
use wry::raw_window_handle::HasWindowHandle;

use egui_webview::{init_webview, webview_end_frame, EguiWebView, WebViewEvent};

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

        Self {
            id,
            url_bar: url.to_string(),
            view,
        }
    }

    pub fn ui(&mut self, ctx: &Context) -> bool {
        let mut open = true;
        Window::new("Browser")
            .id(self.id)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    // Button icon arrow left
                    if ui.button("◀").clicked() {
                        self.view.back();
                    }

                    if ui.button("▶").clicked() {
                        self.view.forward();
                    }
                    ui.label("URL:");

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let menu_button = ui.button("☰");

                        Popup::menu(&menu_button).show(|ui| {
                            ui.set_width(ui.min_size().x + 200.0);
                            let _ = ui.button("I have no function");
                            let _ = ui.button("My existence is meaningless");
                            if ui.button("Why did you click me?").clicked() {
                                self.view
                                    .view
                                    .load_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ")
                                    .unwrap();
                            }
                        });

                        let btn_resp = ui.button("Open");
                        let text_resp = TextEdit::singleline(&mut self.url_bar)
                            .desired_width(ui.available_width())
                            .ui(ui);

                        if text_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            || btn_resp.clicked()
                        {
                            self.view.view.load_url(&self.url_bar).unwrap();
                        }
                    });
                });

                self.view
                    .ui(ui, ui.available_size())
                    .events
                    .into_iter()
                    .for_each(|e| {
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

pub fn main() -> eframe::Result<()> {
    // wry's webkitgtk backend can only embed a child WebView into an X11 window (via XEmbed);
    // under a native Wayland session `build_as_child` fails with `UnsupportedWindowHandle`.
    // Force winit and GTK onto X11 (via XWayland) before any window/display is created.
    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    ))]
    // Safety: called at the very start of `main`, before any other threads exist.
    unsafe {
        std::env::remove_var("WAYLAND_DISPLAY");
        std::env::set_var("GDK_BACKEND", "x11");
    }

    // Initialize GTK for webview support on Linux/OpenBSD
    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    ))]
    gtk::init().expect("Failed to initialize GTK");

    let default_urls = [
        "https://www.rust-lang.org",
        "https://www.egui.rs",
        "https://www.reddit.com/r/rust",
        "https://www.github.com/lucasmerlin/hello_egui",
        "https://news.ycombinator.com",
    ];

    let mut windows = vec![];
    let mut count = 0;
    let mut initialized = false;
    let start = std::time::Instant::now();

    eframe::run_ui_native(
        "Dnd Example App",
        NativeOptions::default(),
        move |ui, frame| {
            // Process GTK events for webview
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

            if !initialized {
                egui_extras::install_image_loaders(ui.ctx());
                initialized = true;
            }

            // 16ms during 2s warmup (GLX init), then 100ms (~10fps idle)
            #[cfg(any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd",
            ))]
            {
                let interval = if start.elapsed() < std::time::Duration::from_secs(2) { 16 } else { 100 };
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(interval));
            }
            #[cfg(not(any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd",
            )))]
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(5));

            CentralPanel::default().show(ui, |ui| {
                if windows.is_empty() || ui.button("New Window").clicked() {
                    init_webview(ui.ctx());

                    let url = default_urls[count % default_urls.len()];

                    windows.push(WebBrowser::new(
                        ui.ctx(),
                        Id::new(format!("Window {count}")),
                        url,
                        frame,
                    ));
                    count += 1;
                }
            });

            let before_count = windows.len();
            windows.retain_mut(|w| w.ui(ui.ctx()));
            let after_count = windows.len();

            if before_count != after_count {
                println!("📊 Windows: {} → {} (removed {})", before_count, after_count, before_count - after_count);
            }

            webview_end_frame(ui.ctx());
        },
    )
}
