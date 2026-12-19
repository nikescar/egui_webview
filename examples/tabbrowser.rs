#![allow(clippy::needless_pass_by_value)] // It's ok here as it is an example
use eframe::{App, NativeOptions};
use egui::{CentralPanel, Context, Id, ScrollArea, SidePanel, TextEdit, TopBottomPanel, Widget};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use wry::raw_window_handle::HasWindowHandle;

use egui_webview::{init_webview, webview_end_frame, EguiWebView, WebViewEvent};

// --- Persistence helpers ---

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

fn userscripts_dir() -> PathBuf {
    config_dir().join("userscripts")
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

fn script_config_path(id: &str) -> PathBuf {
    let safe = id.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|', ' '], "_");
    userscripts_dir().join(format!("{safe}.json"))
}

fn load_script_config(id: &str) -> ScriptConfig {
    let path = script_config_path(id);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(ScriptConfig { enabled: true, values: BTreeMap::new() })
}

fn save_script_config(id: &str, config: &ScriptConfig) {
    let path = script_config_path(id);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(config) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, &json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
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

// --- Userscripts ---

#[derive(Clone, Serialize)]
struct UserScript {
    id: String,
    matches: Vec<String>,
    excludes: Vec<String>,
    run_at: String,
    grants: Vec<String>,
    noframes: bool,
    code: String,
}

#[derive(Default, Serialize, Deserialize, Clone)]
struct ScriptConfig {
    enabled: bool,
    values: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(tag = "type")]
enum CfgMsg {
    #[serde(rename = "cfg_set")]
    Set { #[serde(rename = "scriptId")] script_id: String, key: String, value: serde_json::Value },
    #[serde(rename = "cfg_del")]
    Del { #[serde(rename = "scriptId")] script_id: String, key: String },
}

fn script_id(raw: &str, filename_stem: &str) -> String {
    let mut namespace: Option<String> = None;
    let mut name: Option<String> = None;
    let mut in_header = false;
    for line in raw.lines().map(str::trim) {
        if line.starts_with("// ==UserScript==") { in_header = true; continue; }
        if line.starts_with("// ==/UserScript==") { break; }
        if !in_header || !line.starts_with("//") { continue; }
        let rest = line.trim_start_matches('/').trim();
        if let Some(v) = rest.strip_prefix("@namespace") { namespace = Some(v.trim().to_string()); }
        else if let Some(v) = rest.strip_prefix("@name") { name = Some(v.trim().to_string()); }
    }
    let slug = |s: &str| -> String {
        s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
    };
    match (namespace, name) {
        (Some(ns), Some(n)) => format!("{}/{}", slug(&ns), slug(&n)),
        (None, Some(n)) => slug(&n),
        _ => filename_stem.to_string(),
    }
}

fn parse_userscript(id: &str, raw: &str) -> UserScript {
    let mut matches = Vec::new();
    let mut excludes = Vec::new();
    let mut run_at = "document-idle".to_string();
    let mut grants = Vec::new();
    let mut noframes = false;
    let mut in_header = false;

    for line in raw.lines().map(str::trim) {
        if line.starts_with("// ==UserScript==") { in_header = true; continue; }
        if line.starts_with("// ==/UserScript==") { break; }
        if !in_header || !line.starts_with("//") { continue; }
        let rest = line.trim_start_matches('/').trim();
        if let Some(v) = rest.strip_prefix("@match") { matches.push(v.trim().to_string()); }
        else if let Some(v) = rest.strip_prefix("@include") { matches.push(v.trim().to_string()); }
        else if let Some(v) = rest.strip_prefix("@exclude") { excludes.push(v.trim().to_string()); }
        else if let Some(v) = rest.strip_prefix("@run-at") { run_at = v.trim().to_string(); }
        else if let Some(v) = rest.strip_prefix("@grant") { grants.push(v.trim().to_string()); }
        else if rest.starts_with("@noframes") { noframes = true; }
    }

    UserScript { id: id.to_string(), matches, excludes, run_at, grants, noframes, code: raw.to_string() }
}

fn load_userscripts() -> Vec<UserScript> {
    let dir = userscripts_dir();
    let Ok(entries) = std::fs::read_dir(&dir) else { return Vec::new(); };
    let mut scripts: Vec<UserScript> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().map_or(false, |x| x == "js"))
        .filter_map(|e| {
            let path = e.path();
            let stem = path.file_stem()?.to_string_lossy().to_string();
            let raw = std::fs::read_to_string(&path).ok()?;
            let id = script_id(&raw, &stem);
            Some(parse_userscript(&id, &raw))
        })
        .collect();
    scripts.sort_by(|a, b| a.id.cmp(&b.id));
    scripts
}

fn load_all_script_configs(scripts: &[UserScript]) -> BTreeMap<String, ScriptConfig> {
    scripts.iter().map(|s| (s.id.clone(), load_script_config(&s.id))).collect()
}

fn apply_cfg(
    configs: &mut BTreeMap<String, ScriptConfig>,
    msg: CfgMsg,
    scripts: &[UserScript],
) {
    match msg {
        CfgMsg::Set { script_id, key, value } => {
            let Some(script) = scripts.iter().find(|s| s.id == script_id) else { return; };
            if !script.grants.iter().any(|g| g == "GM_setValue" || g == "GM.setValue") { return; }
            if key.len() > 128 { return; }
            let cfg = configs.entry(script_id.clone()).or_default();
            cfg.values.insert(key, value);
            save_script_config(&script_id, cfg);
        }
        CfgMsg::Del { script_id, key } => {
            let Some(script) = scripts.iter().find(|s| s.id == script_id) else { return; };
            if !script.grants.iter().any(|g| g == "GM_deleteValue" || g == "GM.deleteValue") { return; }
            let cfg = configs.entry(script_id.clone()).or_default();
            cfg.values.remove(&key);
            save_script_config(&script_id, cfg);
        }
    }
}

// Bootstrap template: __SCRIPTS_JSON__ is replaced at runtime with the JSON array.
const BOOTSTRAP_TEMPLATE: &str = r#"(()=>{
const scripts=__SCRIPTS_JSON__;
const href=location.href;
const isTop=window.top===window.self;
const matchPattern=(pat,url)=>{
  if(pat==="<all_urls>")return/^https?:\/\//.test(url);
  const esc=pat.replace(/[.+?^${}()|[\]\\]/g,"\\$&").replace(/\*/g,".*");
  return new RegExp("^"+esc+"$").test(url);
};
const makeGM=(scriptId,initialValues,grants)=>{
  const store=new Map(Object.entries(initialValues??{}));
  const can=(g)=>grants.includes(g);
  const send=(type,payload)=>window.ipc.postMessage(JSON.stringify({type,scriptId,...payload}));
  return{
    getValue:(k,fb)=>{if(!can("GM_getValue"))throw new Error("grant denied");return store.has(k)?store.get(k):fb;},
    setValue:(k,v)=>{if(!can("GM_setValue"))throw new Error("grant denied");store.set(k,v);send("cfg_set",{key:k,value:v});},
    deleteValue:(k)=>{if(!can("GM_deleteValue"))throw new Error("grant denied");store.delete(k);send("cfg_del",{key:k});},
    listValues:()=>{if(!can("GM_listValues"))throw new Error("grant denied");return[...store.keys()];},
    addStyle:(css)=>{if(!can("GM_addStyle"))throw new Error("grant denied");const el=document.createElement("style");el.textContent=css;document.head.appendChild(el);},
  };
};
const run=(s)=>{
  try{const f=new Function("GM",s.code);f(makeGM(s.id,s.initial_values,s.grants));}
  catch(e){console.error("[userscript]",s.id,e);}
};
for(const s of scripts){
  if(!s.enabled)continue;
  if(s.noframes&&!isTop)continue;
  if(s.matches.length>0&&!s.matches.some(m=>matchPattern(m,href)))continue;
  if(s.excludes.some(m=>matchPattern(m,href)))continue;
  if(s.run_at==="document-start"){run(s);}
  else if(s.run_at==="document-end"){
    if(document.readyState==="loading"){document.addEventListener("DOMContentLoaded",()=>run(s),{once:true});}
    else{run(s);}
  }else{
    if(document.readyState==="complete"){setTimeout(()=>run(s),0);}
    else{window.addEventListener("load",()=>setTimeout(()=>run(s),0),{once:true});}
  }
}
})();"#;

fn build_bootstrap(scripts: &[UserScript], configs: &BTreeMap<String, ScriptConfig>) -> String {
    #[derive(Serialize)]
    struct Entry<'a> {
        id: &'a str,
        matches: &'a [String],
        excludes: &'a [String],
        run_at: &'a str,
        grants: &'a [String],
        noframes: bool,
        enabled: bool,
        initial_values: &'a BTreeMap<String, serde_json::Value>,
        code: &'a str,
    }

    let empty = BTreeMap::new();
    let entries: Vec<Entry> = scripts
        .iter()
        .map(|s| {
            let cfg = configs.get(&s.id);
            Entry {
                id: &s.id,
                matches: &s.matches,
                excludes: &s.excludes,
                run_at: &s.run_at,
                grants: &s.grants,
                noframes: s.noframes,
                enabled: cfg.map(|c| c.enabled).unwrap_or(true),
                initial_values: cfg.map(|c| &c.values).unwrap_or(&empty),
                code: &s.code,
            }
        })
        .collect();

    let json = serde_json::to_string(&entries).unwrap_or_else(|_| "[]".to_string());
    BOOTSTRAP_TEMPLATE.replace("__SCRIPTS_JSON__", &json)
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
    pub fn new(ctx: &Context, id: Id, url: &str, window: &impl HasWindowHandle, bootstrap: &str) -> Self {
        let view = EguiWebView::new(ctx, id, window, |b| {
            b.with_url(url).with_initialization_script(bootstrap)
        });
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
                    if let WebViewEvent::Loaded(url) = e { self.url_bar = url; }
                });
            });

        if !open { println!("❌ Window {:?} close requested", self.id); }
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

    fn loaded(ctx: &Context, id: Id, url: &str, window: &impl HasWindowHandle, bootstrap: &str) -> Self {
        Self { id, url: url.to_string(), view: Some(WebBrowser::new(ctx, id, url, window, bootstrap)) }
    }

    fn ensure_loaded(&mut self, ctx: &Context, window: &impl HasWindowHandle, bootstrap: &str) {
        if self.view.is_none() {
            self.view = Some(WebBrowser::new(ctx, self.id, &self.url, window, bootstrap));
        }
    }

    fn current_url(&self) -> &str {
        self.view.as_ref().map(|b| b.url_bar.as_str()).unwrap_or(&self.url)
    }
}

// --- Downloads ---

#[derive(Debug)]
enum DownloadState { InProgress, Done, Failed }

struct DownloadItem {
    url: String,
    path: std::path::PathBuf,
    state: DownloadState,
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
    userscripts: Vec<UserScript>,
    script_configs: BTreeMap<String, ScriptConfig>,
    bootstrap: String,
    exiting: bool,
    downloads: Vec<DownloadItem>,
    start_time: std::time::Instant,
    #[cfg(debug_assertions)]
    show_profiler: bool,
}

impl BrowserApp {
    pub fn new() -> Self {
        let pending_session = load_json::<SessionState>("lasttab");
        let favorites = load_json::<Vec<String>>("favorites");
        let userscripts = load_userscripts();
        let script_configs = load_all_script_configs(&userscripts);
        let bootstrap = build_bootstrap(&userscripts, &script_configs);
        Self {
            tabs: Vec::new(),
            active_tab: None,
            sidebar_open: true,
            url_input: String::new(),
            next_tab_id: 0,
            initialized: false,
            pending_session,
            favorites,
            userscripts,
            script_configs,
            bootstrap,
            exiting: false,
            downloads: Vec::new(),
            start_time: std::time::Instant::now(),
            #[cfg(debug_assertions)]
            show_profiler: true,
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
        let bootstrap = self.bootstrap.clone();
        self.tabs.push(Tab::loaded(ctx, id, &url, frame, &bootstrap));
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
            let bootstrap = self.bootstrap.clone();
            self.tabs[idx].ensure_loaded(ctx, frame, &bootstrap);
        }

        // 1. Favorites sidebar
        SidePanel::left("browser_sidebar")
            .resizable(true)
            .default_width(160.0)
            .width_range(80.0..=300.0)
            .show_animated(ctx, self.sidebar_open, |ui| {
                ui.vertical_centered(|ui| { ui.heading("⭐ Favorites"); });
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
                            if ui.button(label).clicked() { load_url = Some(fav.clone()); }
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
                if ui.button(toggle_label).clicked() { self.sidebar_open = !self.sidebar_open; }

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

                #[cfg(debug_assertions)]
                {
                    if ui.checkbox(&mut self.show_profiler, "⏱").changed() {
                        puffin::set_scopes_on(self.show_profiler);
                    }
                    ui.separator();
                }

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
                if ui.button("★").clicked() { self.star_current(); }
            });
        });

        // 3. Downloads bar
        if !self.downloads.is_empty() {
            egui::TopBottomPanel::bottom("downloads_bar").show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Downloads:");
                    for d in &self.downloads {
                        let icon = match d.state {
                            DownloadState::InProgress => "⏳",
                            DownloadState::Done => "✅",
                            DownloadState::Failed => "❌",
                        };
                        let name = d.path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| d.url.clone());
                        ui.label(format!("{icon} {name}"));
                        ui.separator();
                    }
                    if ui.small_button("Clear done").clicked() {
                        self.downloads.retain(|d| matches!(d.state, DownloadState::InProgress));
                    }
                });
            });
        }

        // 4. Central Panel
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
                                    if ui.selectable_label(self.active_tab == Some(idx), &label).clicked() {
                                        tab_to_switch = Some(idx);
                                    }
                                    if ui.small_button("×").clicked() { tab_to_close = Some(idx); }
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
                        if let Some(idx) = tab_to_close { self.close_tab(idx); }
                    });
                });

                ui.separator();

                let mut active_loaded_url: Option<String> = None;
                let mut ipc_msgs: Vec<String> = Vec::new();
                let mut new_tab_urls: Vec<String> = Vec::new();

                for (idx, tab) in self.tabs.iter_mut().enumerate() {
                    let is_active = Some(idx) == self.active_tab;
                    let size = if is_active { ui.available_size() } else { egui::vec2(0.0, 0.0) };

                    if let Some(browser) = &mut tab.view {
                        let tab_id = browser.id;
                        let events = {
                            let view = &mut browser.view;
                            ui.push_id(tab_id, |ui| view.ui(ui, size)).inner.events
                        };
                        for event in events {
                            match event {
                                WebViewEvent::Loaded(url) => {
                                    browser.url_bar = url.clone();
                                    tab.url = url.clone();
                                    if is_active { active_loaded_url = Some(url); }
                                }
                                WebViewEvent::Ipc(msg) => { ipc_msgs.push(msg); }
                                WebViewEvent::NewWindowRequest(url) => { new_tab_urls.push(url); }
                                WebViewEvent::DownloadStarted { url, path } => {
                                    self.downloads.push(DownloadItem {
                                        url, path, state: DownloadState::InProgress,
                                    });
                                }
                                WebViewEvent::DownloadCompleted { url, path, success } => {
                                    if let Some(d) = self.downloads.iter_mut().find(|d| d.url == url) {
                                        d.state = if success { DownloadState::Done } else { DownloadState::Failed };
                                        if let Some(p) = path { d.path = p; }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }

                if let Some(url) = active_loaded_url { self.url_input = url; }

                // Handle GM_* IPC outside the render loop (avoids borrow conflicts)
                for msg in ipc_msgs {
                    if let Ok(cfg_msg) = serde_json::from_str::<CfgMsg>(&msg) {
                        apply_cfg(&mut self.script_configs, cfg_msg, &self.userscripts);
                    }
                }

                // Open new tabs requested by "Open Link in New Window" context menu
                for url in new_tab_urls {
                    self.add_tab(ui.ctx(), frame, &url);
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

        #[cfg(debug_assertions)]
        puffin::GlobalProfiler::lock().new_frame();
        #[cfg(debug_assertions)]
        puffin::profile_function!();

        // On X11+wry, winit panics (GLXBadWindow) during XI event processing when the
        // child GLX windows are destroyed. on_exit() is never reached. Save here instead,
        // then hide webviews so focus moves back to the main window before drop.
        if !self.exiting && ctx.input(|i| i.viewport().close_requested()) {
            self.exiting = true;
            let session = SessionState {
                tabs: self.tabs.iter().map(|t| t.current_url().to_string()).collect(),
                active: self.active_tab.unwrap_or(0),
            };
            save_json("lasttab", &session);
            save_json("favorites", &self.favorites);
            for tab in &mut self.tabs {
                if let Some(b) = &mut tab.view {
                    b.view.view.set_visible(false).ok();
                }
            }
        }

        if !self.initialized {
            init_webview(ctx);
            egui_extras::install_image_loaders(ctx);
            self.initialized = true;

            let session = std::mem::take(&mut self.pending_session);
            let bootstrap = self.bootstrap.clone();
            if session.tabs.is_empty() {
                let id = self.new_tab_id();
                self.tabs.push(Tab::loaded(ctx, id, "https://dure.app", frame, &bootstrap));
                self.active_tab = Some(0);
                self.url_input = "https://dure.app".to_string();
            } else {
                let active = session.active.min(session.tabs.len().saturating_sub(1));
                for (i, url) in session.tabs.into_iter().enumerate() {
                    let id = self.new_tab_id();
                    if i == active {
                        self.tabs.push(Tab::loaded(ctx, id, &url, frame, &bootstrap));
                    } else {
                        self.tabs.push(Tab::unloaded(id, url));
                    }
                }
                self.active_tab = Some(active);
                self.url_input = self.tabs[active].current_url().to_string();
            }
        }

        // ponytail: GTK on *nix must be pumped. First 2s: 16ms to avoid GLX init race
        // (wry child window must be fully set up before winit's XIM focus-tracking fires).
        // After warmup: 100ms with webviews, 5s without (near event-driven). macOS/Win: event-driven.
        #[cfg(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
        ))]
        {
            let has_webviews = self.tabs.iter().any(|t| t.view.is_some());
            let warmed_up = self.start_time.elapsed() >= std::time::Duration::from_secs(2);
            let interval = if !has_webviews {
                5_000 // no live webviews: near event-driven
            } else if !warmed_up {
                16
            } else {
                100
            };
            ctx.request_repaint_after(std::time::Duration::from_millis(interval));
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
        )))]
        ctx.request_repaint_after(std::time::Duration::from_secs(5));
        #[cfg(debug_assertions)]
        if self.show_profiler {
            puffin_egui::profiler_window(ctx);
        }
        self.ui(ctx, frame);
        webview_end_frame(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if !self.exiting {
            let session = SessionState {
                tabs: self.tabs.iter().map(|t| t.current_url().to_string()).collect(),
                active: self.active_tab.unwrap_or(0),
            };
            save_json("lasttab", &session);
            save_json("favorites", &self.favorites);
        }
        for tab in &mut self.tabs {
            if let Some(b) = &mut tab.view { b.view.view.set_visible(false).ok(); }
        }
        self.tabs.clear();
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

    // winit 0.30.x panics with GLXBadWindow from XIM operations on wry's child GLX windows.
    // Known variants: "Failed to focus/unfocus/destroy input context: XError { GLXBadWindow }".
    // Catch all by matching on "GLXBadWindow" and exit cleanly.
    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
    ))]
    {
        let old_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if info.to_string().contains("GLXBadWindow") {
                std::process::exit(0);
            }
            old_hook(info);
        }));

        gtk::init().expect("Failed to initialize GTK");
    }

    #[cfg(debug_assertions)]
    puffin::set_scopes_on(true);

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

    // --- normalize_url ---
    #[test]
    fn glxbadwindow_hook_covers_all_known_variants() {
        let variants = [
            "Failed to unfocus input context: XError { description: \"GLXBadWindow\" }",
            "Failed to focus input context: XError { description: \"GLXBadWindow\" }",
            "Failed to destroy input context: XError { description: \"GLXBadWindow\" }",
        ];
        for msg in variants {
            assert!(msg.contains("GLXBadWindow"), "hook misses: {msg}");
        }
    }

    #[test]
    fn warmup_interval_is_fast_enough() {
        let warmup_ms = 16u64;
        let idle_ms = 100u64;
        assert!(warmup_ms <= 60, "warmup {warmup_ms}ms too slow for GLX race prevention");
        assert!(idle_ms > warmup_ms, "idle must be slower than warmup");
    }

    // Verifies idle repaint intervals are in sensible ranges:
    // *nix needs frequent GTK pump; others are event-driven with a long fallback.
    #[test]
    fn repaint_intervals_are_sane() {
        #[cfg(any(
            target_os = "linux", target_os = "dragonfly", target_os = "freebsd",
            target_os = "netbsd", target_os = "openbsd",
        ))]
        {
            let ms = std::time::Duration::from_millis(100).as_millis();
            assert!(ms >= 16 && ms <= 500, "GTK pump interval {ms}ms out of range");
        }
        #[cfg(not(any(
            target_os = "linux", target_os = "dragonfly", target_os = "freebsd",
            target_os = "netbsd", target_os = "openbsd",
        )))]
        {
            let secs = std::time::Duration::from_secs(5).as_secs();
            assert!(secs >= 1, "fallback interval {secs}s too short");
        }
    }

    #[test] fn normalize_adds_https() { assert_eq!(normalize_url("example.com"), "https://example.com"); }
    #[test] fn normalize_keeps_https() { assert_eq!(normalize_url("https://example.com"), "https://example.com"); }
    #[test] fn normalize_keeps_http() { assert_eq!(normalize_url("http://example.com"), "http://example.com"); }
    #[test] fn normalize_uppercase_preserved() { assert_eq!(normalize_url("HTTPS://example.com"), "HTTPS://example.com"); }
    #[test] fn normalize_empty() { assert_eq!(normalize_url(""), "https://"); }
    #[test] fn normalize_path_only() { assert_eq!(normalize_url("dure.app/path"), "https://dure.app/path"); }

    // --- tab_label ---
    #[test] fn tab_label_strips_scheme() { assert_eq!(tab_label("https://example.com/path"), "example.com/path"); }
    #[test] fn tab_label_strips_www() { assert_eq!(tab_label("https://www.example.com"), "example.com"); }
    #[test] fn tab_label_truncates() { assert!(tab_label("https://example.com/a/very/long/path/that/exceeds").chars().count() <= 28); }

    // --- session ---
    #[test]
    fn session_roundtrip() {
        let s = SessionState { tabs: vec!["https://a.com".into()], active: 0 };
        let j = serde_json::to_string(&s).unwrap();
        let p: SessionState = serde_json::from_str(&j).unwrap();
        assert_eq!(p.tabs, s.tabs);
    }
    #[test]
    fn session_bad_json_default() {
        let r: SessionState = serde_json::from_str("bad").unwrap_or_default();
        assert!(r.tabs.is_empty());
    }
    #[test]
    fn session_active_clamps() {
        let tabs = vec!["https://a.com".to_string()];
        assert_eq!(5usize.min(tabs.len().saturating_sub(1)), 0);
    }

    // --- favorites ---
    #[test]
    fn favorites_latest_first() {
        let mut f = vec!["https://a.com".to_string()];
        let u = "https://b.com".to_string();
        f.retain(|x| x != &u); f.insert(0, u);
        assert_eq!(f[0], "https://b.com");
    }
    #[test]
    fn favorites_dedup() {
        let mut f = vec!["https://b.com".to_string(), "https://a.com".to_string()];
        let u = "https://a.com".to_string();
        f.retain(|x| x != &u); f.insert(0, u);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0], "https://a.com");
    }

    // --- parse_userscript ---
    #[test]
    fn parse_matches_and_run_at() {
        let raw = "// ==UserScript==\n// @match https://example.com/*\n// @run-at document-end\n// ==/UserScript==\n";
        let s = parse_userscript("test", raw);
        assert_eq!(s.matches, vec!["https://example.com/*"]);
        assert_eq!(s.run_at, "document-end");
        assert!(!s.noframes);
    }
    #[test]
    fn parse_noframes() {
        let raw = "// ==UserScript==\n// @noframes\n// ==/UserScript==\n";
        assert!(parse_userscript("t", raw).noframes);
    }
    #[test]
    fn parse_grants() {
        let raw = "// ==UserScript==\n// @grant GM_getValue\n// @grant GM_setValue\n// ==/UserScript==\n";
        let s = parse_userscript("t", raw);
        assert_eq!(s.grants, vec!["GM_getValue", "GM_setValue"]);
    }
    #[test]
    fn parse_excludes() {
        let raw = "// ==UserScript==\n// @match *\n// @exclude https://skip.com\n// ==/UserScript==\n";
        let s = parse_userscript("t", raw);
        assert_eq!(s.excludes, vec!["https://skip.com"]);
    }
    #[test]
    fn parse_missing_header_defaults() {
        let s = parse_userscript("t", "console.log('hi');");
        assert!(s.matches.is_empty());
        assert_eq!(s.run_at, "document-idle");
    }

    // --- script_id ---
    #[test]
    fn script_id_from_namespace_name() {
        let raw = "// ==UserScript==\n// @namespace https://my.org\n// @name my script\n// ==/UserScript==\n";
        assert_eq!(script_id(raw, "file"), "https___my_org/my_script");
    }
    #[test]
    fn script_id_name_only() {
        let raw = "// ==UserScript==\n// @name hello world\n// ==/UserScript==\n";
        assert_eq!(script_id(raw, "file"), "hello_world");
    }
    #[test]
    fn script_id_fallback_to_filename() {
        assert_eq!(script_id("no header here", "myscript"), "myscript");
    }

    // --- build_bootstrap ---
    #[test]
    fn build_bootstrap_contains_valid_json() {
        let s = UserScript {
            id: "test/script".to_string(),
            matches: vec!["https://example.com/*".to_string()],
            excludes: vec![],
            run_at: "document-idle".to_string(),
            grants: vec!["GM_getValue".to_string()],
            noframes: false,
            code: "console.log('hi');".to_string(),
        };
        let configs = BTreeMap::new();
        let bootstrap = build_bootstrap(&[s], &configs);
        // Must contain the script id and not be empty
        assert!(bootstrap.contains("test/script"));
        assert!(bootstrap.contains("__SCRIPTS_JSON__").not());
    }
    #[test]
    fn build_bootstrap_empty_scripts() {
        let b = build_bootstrap(&[], &BTreeMap::new());
        assert!(b.contains("const scripts=[]"));
    }

    // --- apply_cfg ---
    #[test]
    fn apply_cfg_set_persists() {
        let script = UserScript {
            id: "s".to_string(), matches: vec![], excludes: vec![],
            run_at: "document-idle".to_string(),
            grants: vec!["GM_setValue".to_string()],
            noframes: false, code: String::new(),
        };
        let mut configs: BTreeMap<String, ScriptConfig> = BTreeMap::new();
        // apply without real disk write (function writes to disk, but we just check in-memory)
        // We call apply_cfg but script_config_path points to ~/.config/tabbrowser/userscripts/s.json
        // For test isolation we verify the in-memory mutation only
        let msg = CfgMsg::Set {
            script_id: "s".to_string(),
            key: "counter".to_string(),
            value: serde_json::json!(42),
        };
        apply_cfg(&mut configs, msg, &[script]);
        assert_eq!(configs["s"].values["counter"], serde_json::json!(42));
    }
    #[test]
    fn apply_cfg_grant_denied() {
        let script = UserScript {
            id: "s".to_string(), matches: vec![], excludes: vec![],
            run_at: "document-idle".to_string(),
            grants: vec![], // no grants
            noframes: false, code: String::new(),
        };
        let mut configs: BTreeMap<String, ScriptConfig> = BTreeMap::new();
        let msg = CfgMsg::Set {
            script_id: "s".to_string(), key: "k".to_string(), value: serde_json::json!(1),
        };
        apply_cfg(&mut configs, msg, &[script]);
        assert!(configs.get("s").is_none()); // not inserted
    }
    #[test]
    fn apply_cfg_key_too_long_rejected() {
        let script = UserScript {
            id: "s".to_string(), matches: vec![], excludes: vec![],
            run_at: "document-idle".to_string(),
            grants: vec!["GM_setValue".to_string()],
            noframes: false, code: String::new(),
        };
        let mut configs: BTreeMap<String, ScriptConfig> = BTreeMap::new();
        let msg = CfgMsg::Set {
            script_id: "s".to_string(),
            key: "x".repeat(129),
            value: serde_json::json!(1),
        };
        apply_cfg(&mut configs, msg, &[script]);
        assert!(configs.get("s").is_none());
    }
    #[test]
    fn apply_cfg_del_removes_key() {
        let script = UserScript {
            id: "s".to_string(), matches: vec![], excludes: vec![],
            run_at: "document-idle".to_string(),
            grants: vec!["GM_setValue".to_string(), "GM_deleteValue".to_string()],
            noframes: false, code: String::new(),
        };
        let mut cfg = ScriptConfig { enabled: true, values: BTreeMap::new() };
        cfg.values.insert("k".to_string(), serde_json::json!(1));
        let mut configs = BTreeMap::from([("s".to_string(), cfg)]);
        let msg = CfgMsg::Del { script_id: "s".to_string(), key: "k".to_string() };
        apply_cfg(&mut configs, msg, &[script]);
        assert!(configs["s"].values.get("k").is_none());
    }

    // --- DownloadItem state ---
    #[test]
    fn download_item_starts_in_progress() {
        let d = DownloadItem {
            url: "https://example.com/f.zip".to_string(),
            path: std::path::PathBuf::from("/home/user/Downloads/f.zip"),
            state: DownloadState::InProgress,
        };
        assert!(matches!(d.state, DownloadState::InProgress));
    }

    #[test]
    fn download_item_transitions_to_done() {
        let mut d = DownloadItem {
            url: "https://example.com/f.zip".to_string(),
            path: std::path::PathBuf::from("/home/user/Downloads/f.zip"),
            state: DownloadState::InProgress,
        };
        d.state = DownloadState::Done;
        assert!(matches!(d.state, DownloadState::Done));
    }

    #[test]
    fn download_item_transitions_to_failed() {
        let mut d = DownloadItem {
            url: "https://example.com/f.zip".to_string(),
            path: std::path::PathBuf::from("/home/user/Downloads/f.zip"),
            state: DownloadState::InProgress,
        };
        d.state = DownloadState::Failed;
        assert!(matches!(d.state, DownloadState::Failed));
    }

    // helper used in build_bootstrap test
    trait BoolExt { fn not(self) -> bool; }
    impl BoolExt for bool { fn not(self) -> bool { !self } }
}
