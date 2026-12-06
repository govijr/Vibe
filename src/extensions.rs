//! The Extensions panel: browse a catalog of extensions, install one with a
//! click, or make your own.
//!
//! There's no gx server behind it. The catalog is `index.json` in the public
//! github.com/govijr/gx-extensions repository, read from GitHub (people add
//! to it by pull request), with a copy (`catalog/index.json` here) built into
//! the app for when that can't be reached. Installing
//! writes an entry to `~/.gx/mcp.json`, the same file Settings → Tools uses,
//! and downloads any files the extension ships into `~/.gx/extensions/<id>`.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use gpui::{div, prelude::*, relative, AnyElement, Context, ElementId, FontWeight};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    mcp,
    theme::{px, rgb, rgba},
    chat::Gx,
    ui::{ACCENT, BODY, DANGER, FAINT, HOVER_BG, INK, MUTED, fade_in},
};

/// Where the catalog and the files it names live. `GX_CATALOG` overrides
/// it with another URL or a local `index.json`, for testing.
const REPO_RAW: &str = "https://raw.githubusercontent.com/govijr/gx-extensions/main/";
const CATALOG_PATH: &str = "index.json";
/// Where people send their own extensions.
pub const SHARE_URL: &str = "https://github.com/govijr/gx-extensions";

const BUNDLED: &str = include_str!("../catalog/index.json");
const SKILL: &str = include_str!("../skills/gx-extension/SKILL.md");
const TEMPLATE: &str = include_str!("../skills/gx-extension/templates/server.py");
/// Copies of catalog files that ship with gx, for when GitHub can't be reached.
const BUNDLED_FILES: &[(&str, &str)] = &[
    ("extensions/reels/server.py", include_str!("../examples/reels/server.py")),
    ("extensions/reels/icon.svg", include_str!("../examples/reels/icon.svg")),
    ("extensions/ios-simulator/server.py", include_str!("../examples/ios-simulator/server.py")),
    ("extensions/ios-simulator/icon.svg", include_str!("../examples/ios-simulator/icon.svg")),
];

#[derive(Clone, Debug, Deserialize)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub author: String,
    /// Checked by the gx maintainers before it was merged.
    #[serde(default)]
    pub reviewed: bool,
    /// Programs that must be on PATH, like `npx` or `uvx`.
    #[serde(default)]
    pub needs: Vec<String>,
    /// Files (paths in the repository) copied into the extension's folder.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    /// An `.svg` (drawn in the top bar's colour) or `.png` in the repository,
    /// copied in with the files; an extension needs one to be pinned to the
    /// top bar.
    #[serde(default)]
    pub icon: Option<String>,
    /// The `mcpServers` entry; `{dir}` stands for the extension's folder.
    pub server: Value,
    /// A page gx shows in a dock: `{command, args, env}`, run by gx with
    /// `{dir}` and `{port}` filled in. See `ext_panel`.
    #[serde(default)]
    pub panel: Option<Value>,
}

impl Entry {
    /// What will run, as a line to show before installing.
    pub fn command_line(&self) -> String {
        if let Some(url) = self.server["url"].as_str() {
            return url.to_string();
        }
        let args = self.server["args"].as_array().into_iter().flatten().filter_map(Value::as_str);
        std::iter::once(self.server["command"].as_str().unwrap_or_default())
            .chain(args)
            .map(|a| a.replace("{dir}", &format!("~/.gx/extensions/{}", self.id)))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The first program it needs that isn't installed.
    pub fn missing(&self) -> Option<&str> {
        self.needs.iter().find(|n| crate::platform::executable(n.as_str()).is_none()).map(String::as_str)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Browse,
    Installed,
    Create,
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub tab: Tab,
    pub catalog: Vec<Entry>,
    /// True once the online catalog arrived; false shows the built-in copy.
    pub online: bool,
    pub loading: bool,
    fetched: bool,
    /// The entry whose Install was clicked once and waits for a confirm.
    pub confirm: Option<String>,
    pub installing: Option<String>,
    /// The last result, and whether it was a failure.
    pub message: Option<(String, bool)>,
}

// ---------- catalog ----------

fn catalog_source() -> String {
    std::env::var("GX_CATALOG").unwrap_or_else(|_| format!("{REPO_RAW}{CATALOG_PATH}"))
}

/// The repository root files are read from, for a catalog location.
fn files_base(source: &str) -> String {
    source.strip_suffix(CATALOG_PATH).map(str::to_string).unwrap_or_else(|| {
        let cut = source.rfind('/').map_or(0, |i| i + 1);
        source[..cut].to_string()
    })
}

fn read(location: &str) -> Result<Vec<u8>, String> {
    if location.starts_with("http://") || location.starts_with("https://") {
        let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15))).build().into();
        let mut resp = agent.get(location).call().map_err(|e| e.to_string())?;
        resp.body_mut().with_config().limit(5 * 1024 * 1024).read_to_vec().map_err(|e| e.to_string())
    } else {
        std::fs::read(location).map_err(|e| format!("{location}: {e}"))
    }
}

pub fn parse_catalog(text: &str) -> Result<Vec<Entry>, String> {
    #[derive(Deserialize)]
    struct Catalog {
        extensions: Vec<Value>,
    }
    let catalog: Catalog = serde_json::from_str(text).map_err(|e| e.to_string())?;
    // One malformed entry doesn't hide the rest.
    Ok(catalog
        .extensions
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Entry>(v).ok())
        .filter(|e| valid_id(&e.id))
        .collect())
}

pub fn bundled() -> Vec<Entry> {
    parse_catalog(BUNDLED).unwrap_or_default()
}

fn fetch_catalog() -> Result<Vec<Entry>, String> {
    let bytes = read(&catalog_source())?;
    let mut list = parse_catalog(&String::from_utf8_lossy(&bytes))?;
    // Ship first-party Reels before the online catalog has been updated.
    if !list.iter().any(|e| e.id == "reels") {
        if let Some(reels) = bundled().into_iter().find(|e| e.id == "reels") { list.insert(0, reels); }
    }
    Ok(list)
}

/// Names that are safe as a folder and a config key.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn extensions_dir() -> Result<PathBuf, String> {
    crate::platform::gx_dir().map(|d| d.join("extensions")).ok_or_else(|| "No home folder".to_string())
}

// ---------- install ----------

/// `value` with `{dir}` filled in, escaped as it would be inside a JSON string.
fn with_dir(value: &Value, dir: &Path) -> Result<Value, String> {
    let dir_json = serde_json::to_string(&dir.to_string_lossy()).unwrap_or_default();
    let text = serde_json::to_string(value).map_err(|e| e.to_string())?;
    serde_json::from_str(&text.replace("{dir}", dir_json.trim_matches('"'))).map_err(|e| e.to_string())
}

/// Whether `~/.gx/mcp.json` already has a server called `name`.
fn has_server(name: &str) -> bool {
    let Some(text) = mcp::global_path().and_then(|p| std::fs::read_to_string(p).ok()) else { return false };
    serde_json::from_str::<Value>(&text).is_ok_and(|v| v["mcpServers"].get(name).is_some() || v["servers"].get(name).is_some())
}

/// Install a catalog entry: fetch its files, then add it to `~/.gx/mcp.json`.
/// Installing one that's already there updates its files and panel and
/// leaves its `mcp.json` entry as you have it. Returns what to tell the user.
pub fn install(entry: &Entry) -> Result<String, String> {
    if !valid_id(&entry.id) {
        return Err(format!("\"{}\" isn't a valid extension id", entry.id));
    }
    if let Some(program) = entry.missing() {
        return Err(format!("{} needs {program}, which isn't installed", entry.name));
    }
    let dir = extensions_dir()?.join(&entry.id);
    let update = has_server(&entry.id);
    if !entry.files.is_empty() || entry.panel.is_some() {
        let base = files_base(&catalog_source());
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for file in entry.files.iter().chain(&entry.icon) {
            let name = Path::new(file).file_name().and_then(|n| n.to_str()).filter(|n| !n.starts_with('.'));
            let (Some(name), false) = (name, file.split('/').any(|p| p == "..")) else {
                return Err(format!("\"{file}\" isn't a valid file path"));
            };
            let bytes = read(&format!("{base}{file}"))
                .or_else(|e| BUNDLED_FILES.iter().find(|(p, _)| p == file).map(|(_, text)| text.as_bytes().to_vec()).ok_or(e))
                .map_err(|e| format!("Couldn't download {name}: {e}"))?;
            std::fs::write(dir.join(name), bytes).map_err(|e| e.to_string())?;
        }
    }
    let manifest = dir.join(crate::ext_panel::MANIFEST);
    match &entry.panel {
        Some(panel) => {
            let mut m = json!({ "name": entry.name, "panel": with_dir(panel, &dir)? });
            // Copied into the folder above, under its own name.
            if let Some(icon) = entry.icon.as_deref().and_then(|i| Path::new(i).file_name()) {
                m["icon"] = json!(icon.to_string_lossy());
            }
            std::fs::write(&manifest, serde_json::to_string_pretty(&m).unwrap_or_default() + "\n").map_err(|e| e.to_string())?;
        }
        None => {
            let _ = std::fs::remove_file(&manifest);
        }
    }
    if update {
        return Ok(format!("Updated {}.{}", entry.name, if entry.panel.is_some() { " Press Open to see its panel." } else { "" }));
    }
    let server = with_dir(&entry.server, &dir)?;
    add_server(&entry.id, &server)?;
    let keys: Vec<&str> = server["env"]
        .as_object()
        .into_iter()
        .flatten()
        .chain(server["headers"].as_object().into_iter().flatten())
        .filter(|(_, v)| v.as_str().is_some_and(str::is_empty))
        .map(|(k, _)| k.as_str())
        .collect();
    Ok(if keys.is_empty() && entry.panel.is_some() {
        format!("Installed {}. Press Open to see its panel; start a new conversation for the agent to use it.", entry.name)
    } else if keys.is_empty() {
        format!("Installed {}. Start a new conversation to use it.", entry.name)
    } else {
        format!("Installed {}. Add your {} in ~/.gx/mcp.json, then start a new conversation.", entry.name, keys.join(", "))
    })
}

/// Add a server to `~/.gx/mcp.json`, leaving the rest of the file as it is.
pub fn add_server(name: &str, server: &Value) -> Result<(), String> {
    let path = mcp::global_path().ok_or("No home folder")?;
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let updated = with_server(&text, name, server)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, updated).map_err(|e| e.to_string())
}

/// The config text with one more server in it. Inserts the entry as text
/// right after `"mcpServers": {` so the user's order and formatting stay,
/// and only rewrites the whole file when it's in some other shape.
pub fn with_server(text: &str, name: &str, server: &Value) -> Result<String, String> {
    if text.trim().is_empty() {
        let fresh = json!({ "mcpServers": { name: server } });
        return Ok(serde_json::to_string_pretty(&fresh).unwrap_or_default() + "\n");
    }
    let mut config: Value = serde_json::from_str(text).map_err(|e| format!("~/.gx/mcp.json isn't valid JSON: {e}"))?;
    let key = if config.get("mcpServers").is_some() || config.get("servers").is_none() { "mcpServers" } else { "servers" };
    if config.get(key).is_some_and(|m| m.get(name).is_some()) {
        return Err(format!("\"{name}\" is already in ~/.gx/mcp.json"));
    }
    if let Some(inserted) = insert_text(text, key, name, server).filter(|t| {
        serde_json::from_str::<Value>(t).ok().is_some_and(|v| v[key].get(name) == Some(server))
    }) {
        return Ok(inserted);
    }
    let map = config.as_object_mut().ok_or("~/.gx/mcp.json should hold an object")?;
    let servers = map.entry(key).or_insert_with(|| json!({}));
    servers.as_object_mut().ok_or(format!("\"{key}\" should be an object"))?.insert(name.to_string(), server.clone());
    Ok(serde_json::to_string_pretty(&config).unwrap_or_default() + "\n")
}

fn insert_text(text: &str, key: &str, name: &str, server: &Value) -> Option<String> {
    let at = text.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = &text[at..];
    let colon = rest.find(':')?;
    if !rest[..colon].trim().is_empty() {
        return None;
    }
    let brace = colon + 1 + rest[colon + 1..].find('{')?;
    if !rest[colon + 1..brace].trim().is_empty() {
        return None;
    }
    let open = at + brace + 1;
    let empty = text[open..].trim_start().starts_with('}');
    let body = serde_json::to_string_pretty(server).ok()?.replace('\n', "\n    ");
    let name = serde_json::to_string(name).ok()?;
    let entry = format!("\n    {name}: {body}{}", if empty { "\n  " } else { "," });
    Some(format!("{}{entry}{}", &text[..open], if empty { text[open..].trim_start() } else { &text[open..] }))
}

// ---------- create ----------

/// Write the extension-building skill where the agent can read it.
pub fn write_skill() -> Result<PathBuf, String> {
    let dir = crate::platform::gx_dir().ok_or("No home folder")?.join("skill").join("gx-extension");
    std::fs::create_dir_all(dir.join("templates")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("SKILL.md"), SKILL).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("templates").join("server.py"), TEMPLATE).map_err(|e| e.to_string())?;
    Ok(dir.join("SKILL.md"))
}

/// What goes in the message box to have the agent build an extension.
pub fn agent_prompt(skill: &Path) -> String {
    let skill = crate::platform::home_dir()
        .and_then(|h| skill.strip_prefix(h).ok().map(|p| format!("~/{}", p.display())))
        .unwrap_or_else(|| skill.display().to_string());
    format!("Following {skill}, put it in ~/.gx/extensions/<name>/ and make a gx extension that ")
}

/// Copy the template into a new folder and register it. Returns the server file.
pub fn create_from_template(taken: &[String]) -> Result<PathBuf, String> {
    if crate::platform::executable("python3").is_none() {
        return Err("The template needs python3, which isn't installed".into());
    }
    let root = extensions_dir()?;
    let name = (1..100)
        .map(|n| if n == 1 { "my-extension".to_string() } else { format!("my-extension-{n}") })
        .find(|n| !root.join(n).exists() && !taken.contains(n))
        .ok_or("Too many my-extension folders")?;
    let dir = root.join(&name);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("server.py");
    std::fs::write(&file, TEMPLATE.replacen("NAME = \"my-extension\"", &format!("NAME = \"{name}\""), 1)).map_err(|e| e.to_string())?;
    add_server(&name, &json!({ "command": "python3", "args": [file.to_string_lossy()] }))?;
    Ok(file)
}

// ---------- panel ----------

impl Gx {
    pub fn open_extensions(&mut self, cx: &mut Context<Self>) {
        self.open_settings();
        self.exts.open = true;
        self.exts.confirm = None;
        self.exts.message = None;
        self.ext_panels.refresh_installed();
        if self.exts.catalog.is_empty() {
            self.exts.catalog = bundled();
        }
        if !self.exts.fetched {
            self.refresh_catalog(cx);
        }
    }

    pub fn extensions_shown(&self) -> bool {
        self.settings && self.exts.open
    }

    fn refresh_catalog(&mut self, cx: &mut Context<Self>) {
        if self.exts.loading {
            return;
        }
        self.exts.loading = true;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async { fetch_catalog() }).await;
            let _ = this.update(cx, |this, cx| {
                this.exts.loading = false;
                this.exts.fetched = true;
                if let Some(list) = result.ok().filter(|l| !l.is_empty()) {
                    this.exts.catalog = list;
                    this.exts.online = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_extension(&mut self, entry: Entry, cx: &mut Context<Self>) {
        self.exts.confirm = None;
        self.exts.installing = Some(entry.id.clone());
        self.exts.message = None;
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { install(&entry) }).await;
            let _ = this.update(cx, |this, cx| {
                this.exts.installing = None;
                this.exts.message = Some(match result {
                    Ok(m) => (m, false),
                    Err(e) => (e, true),
                });
                this.reload_mcp();
                this.ext_panels.refresh_installed();
                cx.notify();
            });
        })
        .detach();
    }

    /// Open an extension's panel from the Extensions card.
    pub fn open_ext_from_card(&mut self, id: &str) {
        match self.open_ext_panel(id) {
            Ok(()) => {
                self.settings = false;
                self.exts.open = false;
            }
            Err(e) => self.exts.message = Some((e, true)),
        }
    }

    fn build_with_agent(&mut self) {
        match write_skill() {
            Ok(skill) => {
                self.settings = false;
                self.exts.open = false;
                self.editor.set_text(&agent_prompt(&skill));
                self.show_flash("Finish the sentence with what your extension should do, then send it");
            }
            Err(e) => self.exts.message = Some((e, true)),
        }
    }

    fn start_from_template(&mut self, cx: &mut Context<Self>) {
        let taken: Vec<String> = self.mcp_servers.iter().map(|s| s.name.clone()).collect();
        match create_from_template(&taken) {
            Ok(file) => {
                self.reload_mcp();
                cx.open_with_system(&file);
                let folder = file.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.exts.message = Some((
                    format!("Created ~/.gx/extensions/{folder}/server.py and added it to your tools. Edit it, then start a new conversation."),
                    false,
                ));
            }
            Err(e) => self.exts.message = Some((e, true)),
        }
    }

    pub fn render_extensions(&self, cx: &mut Context<Self>) -> AnyElement {
        let width = 620_f32.min((self.window_size.0 / self.zoom - 40.).max(0.));
        let padding = if width < 420. { 16. } else { 24. };

        let mut tabs = div().flex().gap_1();
        for (tab, label) in [(Tab::Browse, "Browse"), (Tab::Installed, "Installed"), (Tab::Create, "Create")] {
            tabs = tabs.child(pill(ElementId::Name(format!("ext-tab-{label}").into()), label, self.exts.tab == tab).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.exts.tab = tab;
                    this.exts.confirm = None;
                    this.exts.message = None;
                    if tab == Tab::Installed {
                        this.reload_mcp();
                    }
                    cx.notify();
                }),
            ));
        }
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_3()
            .px(px(padding))
            .h(px(46.))
            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(rgb(INK)).child("Extensions"))
            .child(div().flex().items_center().gap_2().child(tabs).child(
                self.topbar_icon("extensions-close", "icons/close.svg", false, false).on_click(cx.listener(|this, _, _, cx| {
                    this.settings = false;
                    this.exts.open = false;
                    cx.notify();
                })),
            ));

        let message = self.exts.message.clone().map(|(text, bad)| {
            div()
                .mb_3()
                .px_3()
                .py_2()
                .rounded_md()
                .bg(rgb(HOVER_BG))
                .text_size(px(11.5))
                .line_height(relative(1.45))
                .text_color(rgb(if bad { DANGER } else { BODY }))
                .child(text)
        });
        let content = match self.exts.tab {
            Tab::Browse => self.render_catalog(cx),
            Tab::Installed => self.render_mcp_settings(cx),
            Tab::Create => self.render_create(cx),
        };
        let body = div()
            .id("extensions-body")
            .min_h_0()
            .overflow_y_scroll()
            .px(px(padding))
            .pt(px(4.))
            .pb(px(20.))
            .children(message)
            .child(content);

        let card = div()
            .id("extensions")
            .w(px(width))
            .max_h(gpui::px((self.window_size.1 - 48.).max(0.)))
            .overflow_hidden()
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgba(0x00000013))
            .shadow_lg()
            .occlude()
            .text_size(px(11.5))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.settings = false;
                this.exts.open = false;
                cx.notify();
            }))
            .child(header)
            .child(body);
        self.overlay(fade_in(card, "extensions-in".into()).into_any_element(), None)
    }

    fn render_catalog(&self, cx: &mut Context<Self>) -> AnyElement {
        let note = if self.exts.loading {
            "Checking the Vibe catalog…".to_string()
        } else if self.exts.online {
            "From the Vibe catalog. Extensions run on your Mac with your permissions, so install ones you trust.".to_string()
        } else {
            "Showing the list built into Vibe; the online catalog couldn't be reached.".to_string()
        };
        let mut col = div().flex().flex_col().child(
            div().pb_2().text_size(px(11.)).line_height(relative(1.45)).text_color(rgb(FAINT)).child(note),
        );
        for (i, e) in self.exts.catalog.iter().enumerate() {
            let installed = self.mcp_servers.iter().any(|s| s.name == e.id);
            let missing = e.missing();
            let confirming = self.exts.confirm.as_deref() == Some(e.id.as_str());
            let busy = self.exts.installing.as_deref() == Some(e.id.as_str());

            let mut title = div().flex().items_center().gap_1p5().child(div().text_color(rgb(INK)).font_weight(FontWeight::MEDIUM).child(e.name.clone()));
            title = title.child(badge(if e.reviewed { "reviewed" } else { "community" }));
            if e.panel.is_some() {
                title = title.child(badge("panel"));
            }
            if !e.author.is_empty() {
                title = title.child(div().text_size(px(10.5)).text_color(rgb(FAINT)).child(format!("by {}", e.author)));
            }
            if let Some(url) = e.homepage.clone() {
                title = title.child(
                    div()
                        .id(ElementId::NamedInteger("ext-home".into(), i as u64))
                        .text_size(px(10.5))
                        .text_color(rgb(FAINT))
                        .hover(|s| s.text_color(rgb(ACCENT)))
                        .cursor_pointer()
                        .child("source ↗")
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                );
            }
            let detail = match missing {
                Some(p) => div().text_color(rgb(DANGER)).child(format!("Needs {p}, which isn't installed")),
                None => div()
                    .font_family(crate::platform::MONO_FONT)
                    .text_size(px(10.5))
                    .text_color(rgb(if confirming { BODY } else { FAINT }))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(if confirming { format!("Will run: {}", e.command_line()) } else { e.command_line() }),
            };
            let has_panel = self.ext_panels.installed.contains_key(&e.id);
            let control = if busy {
                div().px(px(8.)).text_color(rgb(MUTED)).child(if installed { "Updating…" } else { "Installing…" }).into_any_element()
            } else if installed && has_panel {
                let id = e.id.clone();
                pill(ElementId::NamedInteger("ext-open".into(), i as u64), "Open", false)
                    .text_color(rgb(ACCENT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_ext_from_card(&id);
                        cx.notify();
                    }))
                    .into_any_element()
            } else if installed && (e.panel.is_none() || missing.is_some()) {
                div().px(px(8.)).text_color(rgb(MUTED)).child("Installed").into_any_element()
            } else if missing.is_some() {
                div().into_any_element()
            } else {
                let entry = e.clone();
                let label = match (confirming, installed) {
                    (true, _) => "Confirm",
                    (false, true) => "Update",
                    (false, false) => "Install",
                };
                pill(ElementId::NamedInteger("ext-install".into(), i as u64), label, confirming)
                    .text_color(rgb(ACCENT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.exts.confirm.as_deref() == Some(entry.id.as_str()) {
                            this.install_extension(entry.clone(), cx);
                        } else {
                            this.exts.confirm = Some(entry.id.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            };
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .py_2()
                    .border_t_1()
                    .border_color(rgba(0x0000000d))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(title)
                            .child(div().text_color(rgb(BODY)).line_height(relative(1.4)).child(e.description.clone()))
                            .child(detail),
                    )
                    .child(control),
            );
        }
        col = col.child(
            div()
                .id("ext-share")
                .pt_3()
                .text_size(px(11.))
                .text_color(rgb(ACCENT))
                .hover(|s| s.text_color(rgb(INK)))
                .cursor_pointer()
                .child("Made one? Add it to the catalog →")
                .on_click(cx.listener(|_, _, _, cx| cx.open_url(SHARE_URL))),
        );
        col.into_any_element()
    }

    fn render_create(&self, cx: &mut Context<Self>) -> AnyElement {
        let option = |title: &'static str, text: &'static str, button: gpui::Stateful<gpui::Div>| {
            div()
                .flex()
                .items_center()
                .gap_3()
                .p_3()
                .mb_2()
                .rounded_lg()
                .border_1()
                .border_color(rgba(0x00000013))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_color(rgb(INK)).font_weight(FontWeight::MEDIUM).child(title))
                        .child(div().text_color(rgb(BODY)).line_height(relative(1.45)).child(text)),
                )
                .child(button)
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .pb_3()
                    .text_size(px(11.))
                    .line_height(relative(1.45))
                    .text_color(rgb(FAINT))
                    .child("An extension is a small program (an MCP server) that gives every agent in Vibe new tools."),
            )
            .child(option(
                "Build it with the agent",
                "Describe what it should do. The agent writes the tools, tests them and adds the extension for you.",
                pill("ext-agent".into(), "Describe it…", false).text_color(rgb(ACCENT)).on_click(cx.listener(|this, _, _, cx| {
                    this.build_with_agent();
                    cx.notify();
                })),
            ))
            .child(option(
                "Start from the template",
                "A ready-to-run Python server with one example tool, added to your tools and opened in your editor.",
                pill("ext-template".into(), "Create", false).text_color(rgb(ACCENT)).on_click(cx.listener(|this, _, _, cx| {
                    this.start_from_template(cx);
                    cx.notify();
                })),
            ))
            .child(option(
                "Share it",
                "Add an entry to index.json in the gx-extensions repository with a pull request, and it shows up under Browse.",
                pill("ext-share-create".into(), "Open", false)
                    .text_color(rgb(ACCENT))
                    .on_click(cx.listener(|_, _, _, cx| cx.open_url(SHARE_URL))),
            ))
            .into_any_element()
    }
}

pub(crate) fn pill(id: ElementId, label: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(8.))
        .py(px(3.))
        .rounded_md()
        .text_color(rgb(if active { INK } else { MUTED }))
        .when(active, |d| d.bg(rgb(HOVER_BG)))
        .hover(|s| s.text_color(rgb(INK)).bg(rgb(HOVER_BG)))
        .cursor_pointer()
        .child(label.to_string())
}

pub(crate) fn badge(label: &'static str) -> gpui::Div {
    div().px_1().rounded_sm().bg(rgb(HOVER_BG)).text_size(px(10.)).text_color(rgb(MUTED)).child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_catalog_is_valid() {
        let list = bundled();
        assert!(list.len() >= 3);
        for e in &list {
            assert!(valid_id(&e.id), "{}", e.id);
            // Every entry must turn into a server gx can load.
            let cfg = json!({ "mcpServers": { e.id.clone(): e.server.clone() } }).to_string();
            let (servers, problems) = mcp::parse(&cfg, mcp::Source::Global).unwrap();
            assert_eq!(servers.len(), 1, "{}", e.id);
            assert!(problems.is_empty());
            // Files must be built in too, so installing works offline.
            for f in &e.files {
                assert!(BUNDLED_FILES.iter().any(|(p, _)| p == f), "{f} isn't in BUNDLED_FILES");
            }
        }
    }

    #[test]
    fn bad_catalog_entries_are_dropped() {
        let list = parse_catalog(r#"{"extensions": [{"id": "../x", "name": "n", "description": "d", "server": {}}, {"name": "no id"},
            {"id": "ok", "name": "n", "description": "d", "server": {"command": "x"}}]}"#).unwrap();
        assert_eq!(list.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["ok"]);
    }

    #[test]
    fn adds_to_empty_and_missing_configs() {
        let s = json!({"command": "npx", "args": ["-y", "pkg"]});
        for text in ["", "{\n  \"mcpServers\": {}\n}\n", "{}"] {
            let out = with_server(text, "new", &s).unwrap();
            let v: Value = serde_json::from_str(&out).unwrap();
            assert_eq!(v["mcpServers"]["new"], s, "from {text:?}");
        }
    }

    #[test]
    fn keeps_existing_servers_and_their_order() {
        let text = "{\n  \"mcpServers\": {\n    \"zeta\": { \"command\": \"z\" },\n    \"alpha\": { \"command\": \"a\" }\n  }\n}\n";
        let s = json!({"command": "python3", "args": ["/a b/\"q\".py"]});
        let out = with_server(text, "mid", &s).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["mcpServers"]["mid"], s);
        assert_eq!(v["mcpServers"]["zeta"]["command"], "z");
        // The user's entries stay as written, in their order.
        assert!(out.contains("\"zeta\": { \"command\": \"z\" },\n    \"alpha\""));
        assert!(with_server(&out, "zeta", &s).is_err());
        assert!(with_server("not json", "x", &s).is_err());
    }

    #[test]
    fn vs_code_format_is_kept() {
        let out = with_server(r#"{"servers": {"a": {"command": "a"}}}"#, "b", &json!({"command": "b"})).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["servers"]["b"]["command"], "b");
        assert!(v.get("mcpServers").is_none());
    }

    #[test]
    fn command_line_shows_folder() {
        let e = bundled().into_iter().find(|e| e.id == "ios-simulator").unwrap();
        assert_eq!(e.command_line(), "python3 ~/.gx/extensions/ios-simulator/server.py");
    }

    /// Installs for real into $HOME/.gx; run with a throwaway HOME:
    /// `HOME=$(mktemp -d) CARGO_HOME=~/.cargo RUSTUP_HOME=~/.rustup cargo test install_end_to_end -- --ignored`
    #[test]
    #[ignore]
    fn install_end_to_end() {
        let home = crate::platform::home_dir().unwrap();
        assert!(!home.join(".gx/mcp.json").exists(), "use an empty HOME");
        let ios = bundled().into_iter().find(|e| e.id == "ios-simulator").unwrap();
        install(&ios).unwrap();
        assert!(home.join(".gx/extensions/ios-simulator/server.py").exists());
        let panels = crate::ext_panel::installed();
        let spec = panels["ios-simulator"].panel.clone().unwrap();
        assert_eq!(spec.args[0], home.join(".gx/extensions/ios-simulator/server.py").to_string_lossy());
        assert_eq!(spec.args[1..], ["--panel", "{port}"]);
        assert_eq!(panels["ios-simulator"].icon, Some(home.join(".gx/extensions/ios-simulator/icon.svg")), "its icon came with it");
        let before = std::fs::read_to_string(home.join(".gx/mcp.json")).unwrap();
        assert!(install(&ios).unwrap().starts_with("Updated"), "a second install updates the files");
        assert_eq!(std::fs::read_to_string(home.join(".gx/mcp.json")).unwrap(), before, "and leaves mcp.json alone");
        let file = create_from_template(&[]).unwrap();
        assert!(file.ends_with("my-extension/server.py"));
        assert!(create_from_template(&[]).unwrap().ends_with("my-extension-2/server.py"));
        let skill = write_skill().unwrap();
        assert!(skill.parent().unwrap().join("templates/server.py").exists());
        let (servers, errors) = mcp::load(Path::new("/nonexistent"));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(servers.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["ios-simulator", "my-extension", "my-extension-2"]);
    }

    /// Needs the network: `cargo test online_catalog_matches -- --ignored`
    #[test]
    #[ignore]
    fn online_catalog_matches() {
        let online = fetch_catalog().unwrap();
        let ids = |l: &[Entry]| l.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&online), ids(&bundled()), "catalog/index.json is behind the gx-extensions repository");
    }

    #[test]
    fn files_come_from_the_repo_root() {
        assert_eq!(files_base("https://raw.githubusercontent.com/o/r/main/index.json"), "https://raw.githubusercontent.com/o/r/main/");
        assert_eq!(files_base("/tmp/x/list.json"), "/tmp/x/");
    }
}
