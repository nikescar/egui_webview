<!-- Header -->
<div align="center">
  <h1>egui_webview</h1>
  <p>Embed a system WebView inside an <a href="https://github.com/emilk/egui">egui</a> application</p>

  <!-- Badges -->
  ![Rust](https://img.shields.io/badge/rust-%23000000.svg?style=for-the-badge&logo=rust&logoColor=white)
  [![License](https://img.shields.io/badge/license-MIT%20%7C%20Apache--2.0-blue?style=for-the-badge)](LICENSE)
  [![egui](https://img.shields.io/badge/egui-0.33-blue?style=for-the-badge)](https://github.com/emilk/egui)
  [![wry](https://img.shields.io/badge/wry-0.56-orange?style=for-the-badge)](https://github.com/tauri-apps/wry)
</div>

---

## Overview

`egui_webview` integrates a native system WebView into egui UIs via [wry](https://github.com/tauri-apps/wry).
On Linux it uses the **system-provided WebKitGTK** (`webkit2gtk`) — no bundled browser engine, no extra download.
The WebView is positioned as a child window overlaid on the egui canvas.

**Based on** [hello_egui/egui_webview](https://github.com/lucasmerlin/hello_egui/tree/main/crates/egui_webview).

---

## Features

- Embed live web content inside any egui panel or window
- Bidirectional IPC — JavaScript ↔ Rust via `window.ipc.postMessage` / `evaluate_script`
- Page load events (`Loaded`, `Loading`)
- Focus / blur tracking
- Navigation controls (`back`, `forward`)
- Lazy tab management with bounds-only repositioning (no flicker)
- **Userscript engine** — load scripts from `~/.config/tabbrowser/userscripts/*.js` with Greasemonkey-compatible metadata (`@match`, `@run-at`, `@grant`, `@noframes`) and `GM_getValue` / `GM_setValue` / `GM_addStyle`

---

## Platform Support

| Platform | Backend | Status |
|----------|---------|--------|
| Linux    | WebKitGTK (system) | ✅ Supported |
| macOS    | WKWebView | ✅ Supported |
| Windows  | WebView2 | ✅ Supported |
| Android  | Android WebView (JNI) | 🧪 Experimental |
| iOS      | — | ❌ Not supported |

### Android limitations

Android `WebView` is a native `android.webkit.WebView` that lives in Android's View hierarchy, composited by Android's compositor as a **separate layer above** egui's `GLSurfaceView`. The two renderers are independent stacks.

| Capability | Available |
|------------|-----------|
| Full-screen or fixed-rect overlay | ✅ |
| Floating egui `Window` containing a WebView | ❌ |
| Clipping WebView to egui panel bounds | ❌ |
| WebView respecting egui draw order (behind other widgets) | ❌ |

True embedding (clip, scroll, composited draw order) would require capturing the WebView output to a `Bitmap`/texture and uploading it as an egui `TextureHandle` — not currently implemented.

wry also requires `WryActivity` as the main `Activity`, meaning the WebView is activity-scoped and cannot be scoped to a sub-window of egui.

---

## Requirements

### Linux

```bash
# Debian / Ubuntu
sudo apt-get install libwebkit2gtk-4.1-dev libgtk-3-dev

# Fedora
sudo dnf install webkit2gtk4.1-devel gtk3-devel

# Arch
sudo pacman -S webkit2gtk-4.1 gtk3
```

### macOS / Windows

No additional system dependencies.

---

## Usage

### Basic

```rust
use egui_webview::{EguiWebView, WebViewEvent, init_webview, webview_end_frame};

struct App {
    webview: Option<EguiWebView>,
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        init_webview(ctx);

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.webview.is_none() {
                self.webview = Some(EguiWebView::new(
                    ctx,
                    "main",
                    frame.window_handle().unwrap(),
                    |b| b.with_url("https://example.com"),
                ));
            }
            if let Some(view) = &mut self.webview {
                let res = view.ui(ui, ui.available_size());
                for event in res.events {
                    if let WebViewEvent::Loaded(url) = event {
                        println!("Loaded: {url}");
                    }
                }
            }
        });

        webview_end_frame(ctx);
    }
}
```

### GTK container (Linux)

For better rendering performance on Linux, use `new_with_container` with a `gtk::Fixed`:

```rust
use egui_webview::{EguiWebView, create_gtk_container};

let container = create_gtk_container();
// attach container to your GTK window, then:
let view = EguiWebView::new_with_container(ctx, "main", &container, |b| {
    b.with_url("https://example.com")
});
```

---

## Examples

### Tab Browser

A full-featured browser example with:

- Multi-tab browsing with lazy loading
- Session restore (last open tabs saved to `~/.config/tabbrowser/lasttab`)
- Favorites sidebar
- Userscript support

```bash
cargo run --example tabbrowser
```

#### Userscripts

Place any Greasemonkey-compatible `.js` file in `~/.config/tabbrowser/userscripts/`.
Per-script key/value storage is saved to `~/.config/tabbrowser/userscripts/<id>.json`.

Example script header:

```javascript
// ==UserScript==
// @name        My Script
// @namespace   https://example.com
// @match       https://example.com/*
// @run-at      document-idle
// @grant       GM_getValue
// @grant       GM_setValue
// ==/UserScript==

GM.setValue("visits", (GM.getValue("visits", 0)) + 1);
console.log("Visit count:", GM.getValue("visits", 0));
```

Supported `@grant` values: `GM_getValue`, `GM_setValue`, `GM_deleteValue`, `GM_listValues`, `GM_addStyle`.

---

## IPC

Send messages from JavaScript to Rust:

```javascript
window.ipc.postMessage(JSON.stringify({ type: "my_event", data: "hello" }));
```

Receive in Rust:

```rust
if let WebViewEvent::Ipc(msg) = event {
    println!("IPC: {msg}");
}
```

---

## License

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your option.
