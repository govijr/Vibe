//! Images, video and audio in a conversation.
//!
//! Agents show media in Markdown (`![](shot.png)`), by linking to a file,
//! or as content in messages and tool results. Files are read off the main
//! thread and scaled down. Video gets a poster frame; it and audio play in
//! the browser panel. Web images wait for a click: a reply can be steered
//! by what the agent read, and just fetching a URL can send data out.

use std::{
    cell::RefCell,
    collections::HashMap,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use gpui::{div, prelude::*, relative, AnyElement, Context, ElementId, ImageFormat, ImageSource, ObjectFit, RenderImage};
use image::{DynamicImage, ImageDecoder, ImageReader};
use serde_json::Value;

use crate::{
    platform,
    theme::{self, px, rgb, rgba},
    workbench::{media_kind_for, MediaKind},
    chat::Gx,
    ui::{BODY, FAINT, INK, MUTED},
};

/// Bigger images aren't shown; `MAX_SIDE` is how far others are scaled down.
const MAX_BYTES: u64 = 40_000_000;
const MAX_SIDE: u32 = 1600;
const MAX_HEIGHT: f32 = 480.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Image,
    Video,
    Audio,
}

/// What a path or URL's extension says it is.
pub fn kind(target: &str) -> Option<Kind> {
    if let Some(mime) = target.strip_prefix("data:") {
        return kind_of_mime(mime);
    }
    let path = if is_web(target) { target.split(['?', '#']).next()? } else { target };
    Some(match media_kind_for(path)? {
        MediaKind::Image(_) => Kind::Image,
        MediaKind::Video => Kind::Video,
        MediaKind::Audio => Kind::Audio,
    })
}

fn kind_of_mime(mime: &str) -> Option<Kind> {
    [("image/", Kind::Image), ("video/", Kind::Video), ("audio/", Kind::Audio)].iter().find(|(p, _)| mime.starts_with(p)).map(|(_, k)| *k)
}

fn is_web(target: &str) -> bool {
    target.starts_with("https://") || target.starts_with("http://")
}

#[derive(Clone)]
enum Source {
    /// A path, URL or `data:` URL, as the agent wrote it.
    Link(String),
    Bytes(Arc<Vec<u8>>),
}

enum State {
    /// Nothing has been asked of it yet.
    New,
    Loading,
    /// The picture and its size in pixels (an SVG has none).
    Shown(Drawn, Option<(u32, u32)>),
    Failed(String),
}

/// One piece of media. Clones share what's been loaded.
#[derive(Clone)]
pub struct Media {
    kind: Kind,
    alt: String,
    source: Source,
    state: Rc<RefCell<State>>,
}

/// Media found in text, kept between frames by the item it's in and its source.
pub type Cache = RefCell<HashMap<(usize, String), Media>>;

impl Media {
    fn new(kind: Kind, alt: &str, source: Source) -> Media {
        Media { kind, alt: alt.trim().to_string(), source, state: Rc::new(RefCell::new(State::New)) }
    }

    /// A Markdown image is an image unless its extension says otherwise.
    pub fn link(alt: &str, target: &str) -> Media {
        Media::new(kind(target).unwrap_or(Kind::Image), alt, Source::Link(target.to_string()))
    }

    pub fn cached(cache: &Cache, item: usize, alt: &str, target: &str) -> Media {
        cache.borrow_mut().entry((item, target.to_string())).or_insert_with(|| Media::link(alt, target)).clone()
    }

    /// From an ACP content block, when it holds media.
    pub fn from_content(content: &Value) -> Option<Media> {
        let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let mime = |v: &Value| kind_of_mime(v["mimeType"].as_str().unwrap_or_default());
        let name = content["title"].as_str().or(content["name"].as_str()).unwrap_or_default();
        match content["type"].as_str()? {
            "image" => {
                // A file it was saved to can be opened, and is replayed without its data.
                let file = text(&content["uri"]).filter(|u| !is_web(u));
                match (text(&content["data"]), file) {
                    (Some(data), None) => Some(Media::new(Kind::Image, name, Source::Bytes(Arc::new(STANDARD.decode(data).ok()?)))),
                    (_, Some(file)) => Some(Media::new(Kind::Image, name, Source::Link(file))),
                    (None, None) => Some(Media::new(Kind::Image, name, Source::Link(text(&content["uri"])?))),
                }
            }
            "resource_link" => {
                let uri = text(&content["uri"])?;
                let kind = mime(content).or_else(|| kind(&uri))?;
                let name = if name == uri { "" } else { name };
                Some(Media::new(kind, name, Source::Link(uri)))
            }
            "resource" => {
                let resource = &content["resource"];
                let uri = text(&resource["uri"]);
                let kind = mime(resource).or_else(|| kind(uri.as_deref()?))?;
                match text(&resource["blob"]) {
                    Some(blob) if kind == Kind::Image => Some(Media::new(kind, name, Source::Bytes(Arc::new(STANDARD.decode(blob).ok()?)))),
                    _ => Some(Media::new(kind, name, Source::Link(uri?))),
                }
            }
            _ => None,
        }
    }

    /// Whether `text` already shows this file.
    pub fn shown_in(&self, text: &str) -> bool {
        matches!(&self.source, Source::Link(target) if text.contains(target.as_str()))
    }

    /// As a line of Markdown, for transcripts.
    pub fn to_markdown(&self) -> String {
        match &self.source {
            Source::Link(target) if !target.starts_with("data:") => format!("![{}](<{target}>)", self.alt),
            _ => "*[Image]*".to_string(),
        }
    }

    fn name(&self) -> String {
        let file = match &self.source {
            Source::Link(target) if !target.starts_with("data:") => {
                let path = if is_web(target) { target.split(['?', '#']).next().unwrap_or(target) } else { target };
                path.rsplit(['/', '\\']).next().unwrap_or_default()
            }
            _ => "",
        };
        let kind = match self.kind {
            Kind::Image => "Image",
            Kind::Video => "Video",
            Kind::Audio => "Audio",
        };
        [file, self.alt.as_str(), kind].into_iter().find(|s| !s.is_empty()).unwrap_or(kind).to_string()
    }
}

/// The file a target means: absolute, `~/…`, `file://…`, or relative to `base`.
fn local_path(target: &str, base: &Path) -> Option<PathBuf> {
    // ChatGPT-style links to files it made.
    let target = target.strip_prefix("sandbox:").unwrap_or(target);
    if target.starts_with("file:") {
        let path = url::Url::parse(target).ok()?.to_file_path().ok()?;
        return (!is_share(&path.to_string_lossy())).then_some(path);
    }
    // A Windows share: opening one can hand its server your login.
    if is_share(target) {
        return None;
    }
    let path = base.join(platform::expand_home(target));
    if !path.exists() && target.contains('%') {
        // Written as a URL, like `my%20shot.png`.
        let decoded = url::Url::from_directory_path(base).ok()?.join(target).ok()?.to_file_path().ok()?;
        if decoded.exists() && !is_share(&decoded.to_string_lossy()) {
            return Some(decoded);
        }
    }
    Some(path)
}

fn is_share(path: &str) -> bool {
    path.starts_with("//") || path.starts_with("\\\\")
}

// ---------- loading ----------

type Picture = (Drawn, Option<(u32, u32)>);

/// Something gpui can draw, made off the main thread.
#[derive(Clone)]
enum Drawn {
    /// Already decoded and scaled down.
    Still(Arc<RenderImage>),
    /// A GIF or SVG, for gpui to decode.
    Whole(Arc<gpui::Image>),
}

impl From<Drawn> for ImageSource {
    fn from(drawn: Drawn) -> Self {
        match drawn {
            Drawn::Still(image) => image.into(),
            Drawn::Whole(image) => image.into(),
        }
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let info = std::fs::metadata(path).map_err(|_| "File not found".to_string())?;
    // Never a pipe or a device, which might not end.
    if !info.is_file() {
        return Err("Not a file".into());
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    read_some(file)
}

fn read_some(from: impl Read) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    from.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Too large to show here".into());
    }
    Ok(bytes)
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(30))).build().into();
    let mut response = agent.get(url).call().map_err(|e| e.to_string())?;
    read_some(response.body_mut().as_reader())
}

fn decode(bytes: Vec<u8>) -> Result<Picture, String> {
    let oops = |e: image::ImageError| format!("Couldn't read this image: {e}");
    let Ok(format) = image::guess_format(&bytes) else {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]).to_lowercase();
        if head.contains("<svg") {
            return Ok((Drawn::Whole(Arc::new(gpui::Image::from_bytes(ImageFormat::Svg, bytes))), None));
        }
        return Err("This isn't an image gx can show".into());
    };
    let reader = ImageReader::with_format(Cursor::new(&bytes), format);
    if format == image::ImageFormat::Gif {
        // Kept whole, so it plays.
        let size = reader.into_dimensions().map_err(oops)?;
        return Ok((Drawn::Whole(Arc::new(gpui::Image::from_bytes(ImageFormat::Gif, bytes))), Some(size)));
    }
    let mut decoder = reader.into_decoder().map_err(oops)?;
    let turned = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).map_err(oops)?;
    picture.apply_orientation(turned);
    let size = (picture.width(), picture.height());
    if size.0.max(size.1) > MAX_SIDE {
        picture = picture.thumbnail(MAX_SIDE, MAX_SIDE);
    }
    let mut pixels = picture.into_rgba8();
    // gpui draws BGRA.
    for p in pixels.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Ok((Drawn::Still(Arc::new(RenderImage::new(vec![image::Frame::new(pixels)]))), Some(size)))
}

/// A frame of the video: from ffmpeg if it's installed, else Quick Look.
fn poster(path: &Path) -> Result<Picture, String> {
    if !path.is_file() {
        return Err("File not found".into());
    }
    let dir = std::env::temp_dir().join(format!("gx-poster-{}-{:x}", std::process::id(), rand::random::<u64>()));
    std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let out = dir.join("poster.png");
    let mut found = false;
    if let Some(ffmpeg) = platform::executable("ffmpeg") {
        let mut cmd = platform::background_command(ffmpeg);
        cmd.args(["-nostdin", "-v", "error", "-i"]).arg(path);
        // Skips a black opening frame when there's a better one nearby.
        cmd.args(["-vf", "thumbnail=50,scale=w='min(1200,iw)':h=-2", "-frames:v", "1"]).arg(&out);
        found = finishes(cmd) && out.is_file();
    }
    if !found && cfg!(target_os = "macos") {
        let mut cmd = platform::background_command("/usr/bin/qlmanage");
        cmd.args(["-t", "-s", "1200", "-o"]).arg(&dir).arg(path);
        let made = dir.join(format!("{}.png", path.file_name().unwrap_or_default().to_string_lossy()));
        found = finishes(cmd) && std::fs::rename(made, &out).is_ok();
    }
    let picture = if found { read_file(&out).and_then(decode) } else { Err(String::new()) };
    let _ = std::fs::remove_dir_all(&dir);
    picture
}

/// Run `cmd` for up to ten seconds; whether it succeeded.
fn finishes(mut cmd: Command) -> bool {
    let Ok(mut child) = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Ok(Some(status)) => return status.success(),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    false
}

// ---------- showing ----------

impl Gx {
    /// The file `media` is on this computer, with relative paths from `base`.
    fn media_file(&self, media: &Media, base: &Path) -> Option<PathBuf> {
        match &media.source {
            Source::Link(target) if self.remote_host.is_none() && !is_web(target) && !target.starts_with("data:") => local_path(target, base),
            _ => None,
        }
    }

    /// Start loading `media` in the background. Web images only load when
    /// `asked`; video and audio elsewhere have nothing to load.
    fn load_media(&self, media: &Media, base: &Path, asked: bool, cx: &mut Context<Self>) {
        type Work = Box<dyn FnOnce() -> Result<Picture, String> + Send>;
        let work: Work = match (&media.source, media.kind) {
            (Source::Bytes(bytes), Kind::Image) => {
                let bytes = bytes.clone();
                Box::new(move || decode(bytes.to_vec()))
            }
            (Source::Link(target), Kind::Image) if is_web(target) => {
                if !asked {
                    return;
                }
                let url = target.clone();
                Box::new(move || decode(fetch(&url)?))
            }
            (Source::Link(target), Kind::Image) if target.starts_with("data:") => {
                let target = target.clone();
                Box::new(move || {
                    let data = target.split_once(";base64,").ok_or("This isn't an image gx can show")?.1;
                    decode(STANDARD.decode(data).map_err(|e| e.to_string())?)
                })
            }
            (Source::Link(target), Kind::Image) if self.remote_host.is_some() => {
                // Over SSH, gx reads files inside the workspace.
                let path = target.strip_prefix("file://").unwrap_or(target);
                let rel = Path::new(path).strip_prefix(&self.workspace).map(|p| p.to_string_lossy().into_owned());
                let rel = rel.unwrap_or_else(|_| path.trim_start_matches("./").to_string());
                let read = self.file_reader(rel);
                Box::new(move || decode(read()?))
            }
            (_, kind) => match (self.media_file(media, base), kind) {
                (Some(path), Kind::Image) => Box::new(move || decode(read_file(&path)?)),
                (Some(path), Kind::Video) => Box::new(move || poster(&path)),
                _ => return,
            },
        };
        *media.state.borrow_mut() = State::Loading;
        let state = media.state.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work() }).await;
            *state.borrow_mut() = match result {
                Ok((picture, size)) => State::Shown(picture, size),
                Err(why) => State::Failed(why),
            };
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Open local media in the workspace viewer and web media in the browser.
    fn open_media(&mut self, media: &Media, base: &Path, cx: &mut Context<Self>) {
        if let Source::Link(target) = &media.source {
            if !is_web(target) && !target.starts_with("data:") {
                if let Some(path) = crate::chat::transcript::file_link_path(target, base) {
                    self.open_link_file(&path, cx);
                }
                return;
            }
        }
        let web = matches!(&media.source, Source::Link(target) if is_web(target));
        let url = match &media.source {
            Source::Link(target) if web => Some(target.clone()),
            _ => self
                .media_file(media, base)
                // Only media: opening some other kind of file could run it.
                .filter(|path| path.is_file() && kind(&path.to_string_lossy()).is_some())
                .and_then(|path| url::Url::from_file_path(path).ok())
                .map(String::from),
        };
        match url {
            Some(url) => self.show_in_browser(&url, cx),
            None => {}
        }
        cx.notify();
    }

    /// `media` at up to `width` points wide, with relative paths from `base`.
    pub(crate) fn render_media(&self, id: String, media: &Media, base: &Path, width: f32, cx: &mut Context<Self>) -> AnyElement {
        if matches!(*media.state.borrow(), State::New) {
            self.load_media(media, base, false, cx);
        }
        let state = media.state.borrow();
        let (clicked, from) = (media.clone(), base.to_path_buf());
        let card = div().id(ElementId::Name(id.into())).cursor_pointer().on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let open = cx.listener(move |this, _, _, cx| this.open_media(&clicked, &from, cx));

        if let State::Shown(picture, size) = &*state {
            let image = gpui::img(picture.clone()).rounded(px(8.)).object_fit(ObjectFit::Contain);
            let image = match size {
                Some((w, h)) => {
                    let (w, h) = (*w as f32, *h as f32);
                    let scale = (width / w).min(MAX_HEIGHT / h).min(1.);
                    image.w(px((w * scale).max(1.))).h(px((h * scale).max(1.)))
                }
                None => image.max_w(px(width)).max_h(px(MAX_HEIGHT)),
            };
            // gpui plays a GIF that has an id, redrawing as it goes: only do
            // that in the window in front.
            let image = match picture {
                Drawn::Whole(_) if self.window_active => image.id("playing").into_any_element(),
                _ => image.into_any_element(),
            };
            let play = div().absolute().inset_0().flex().items_center().justify_center().child(
                div()
                    .size(px(48.))
                    .rounded_full()
                    // Dark on any poster, in every theme.
                    .bg(gpui::rgba(0x000000a6))
                    .text_color(gpui::rgb(0xffffff))
                    .text_size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("▶"),
            );
            return card
                .flex()
                .flex_col()
                .items_start()
                .gap_1p5()
                .child(div().relative().child(image).when(media.kind == Kind::Video, |d| d.child(play)))
                .when(media.kind == Kind::Video, |d| d.child(div().text_size(px(11.5)).text_color(rgb(MUTED)).child(media.name())))
                .on_click(open)
                .into_any_element();
        }

        let web = match &media.source {
            Source::Link(target) if is_web(target) => url::Url::parse(target).ok().and_then(|u| u.host_str().map(str::to_string)),
            _ => None,
        };
        let playable = self.media_file(media, base).is_some_and(|p| p.is_file()) || web.is_some();
        let waiting = web.is_some() && media.kind == Kind::Image && !matches!(*state, State::Loading);
        let note = match (&*state, &web) {
            (State::Loading, _) => "Loading…".to_string(),
            (State::Failed(why), _) if !why.is_empty() && !playable => why.clone(),
            (State::Failed(why), _) if !why.is_empty() && media.kind == Kind::Image => why.clone(),
            (_, Some(host)) if waiting => format!("Click to load from {host}"),
            _ if playable => "Click to play".to_string(),
            _ if self.remote_host.is_some() => "On the remote host".to_string(),
            _ => "Can't be shown here".to_string(),
        };
        let glyph = match media.kind {
            Kind::Image => "▧",
            Kind::Video => "▶",
            Kind::Audio => "♫",
        };
        let (clicked, from) = (media.clone(), base.to_path_buf());
        card.flex()
            .items_center()
            .gap_3()
            .max_w(px(width.min(theme::content_w())))
            .px_3()
            .py_2()
            .rounded_lg()
            .border_1()
            .border_color(rgba(0x0000000f))
            .bg(rgb(0xf6f6f7))
            .hover(|s| s.border_color(rgba(0x00000024)))
            .line_height(relative(1.4))
            .child(div().flex_none().text_size(px(16.)).text_color(rgb(FAINT)).child(glyph))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.)).text_color(rgb(INK)).child(media.name()))
                    .child(div().text_size(px(11.5)).text_color(rgb(BODY)).child(note)),
            )
            .map(|card| {
                if waiting {
                    card.on_click(cx.listener(move |this, _, _, cx| {
                        this.load_media(&clicked, &from, true, cx);
                        cx.notify();
                    }))
                } else {
                    card.on_click(open)
                }
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(w, h).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn kinds_come_from_the_extension() {
        assert_eq!(kind("/tmp/My Shot.PNG"), Some(Kind::Image));
        assert_eq!(kind("https://a.dev/demo.mp4?x=1.png#t"), Some(Kind::Video));
        assert_eq!(kind("data:image/png;base64,AAAA"), Some(Kind::Image));
        assert_eq!(kind("src/main.rs"), None);
        assert_eq!(kind("https://a.dev/"), None);
    }

    #[test]
    fn finds_local_files() {
        let dir = std::env::temp_dir().join(format!("gx-media-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("my shot.png");
        std::fs::write(&file, png(1, 1)).unwrap();
        assert_eq!(local_path("my shot.png", &dir), Some(file.clone()));
        assert_eq!(local_path("my%20shot.png", &dir), Some(file.clone()));
        assert_eq!(local_path(url::Url::from_file_path(&file).unwrap().as_str(), Path::new("/")), Some(file.clone()));
        assert_eq!(local_path(&format!("sandbox:{}", file.display()), Path::new("/")), Some(file));
        assert_eq!(local_path("//server/share/x.png", &dir), None);
        assert_eq!(local_path("\\\\server\\share\\x.png", &dir), None);
        assert!(read_file(&dir).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn decodes_by_content_and_reports_the_real_size() {
        assert_eq!(decode(png(2000, 1000)).ok().unwrap().1, Some((2000, 1000)));
        assert!(decode(b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec()).is_ok());
        assert!(decode(b"not an image".to_vec()).is_err());
    }

    #[test]
    fn reads_acp_content() {
        let data = STANDARD.encode(png(1, 1));
        let m = Media::from_content(&json!({"type": "image", "mimeType": "image/png", "data": data})).unwrap();
        assert!(m.kind == Kind::Image && matches!(m.source, Source::Bytes(_)));
        // Codex: a generated image, with where it was saved.
        let m = Media::from_content(&json!({"type": "image", "mimeType": "image/png", "data": data, "uri": "/tmp/a.png"})).unwrap();
        assert!(m.shown_in("![](/tmp/a.png)") && !m.shown_in("done"));
        let m = Media::from_content(&json!({"type": "resource_link", "name": "demo", "uri": "file:///tmp/a.mov"})).unwrap();
        assert!(m.kind == Kind::Video && m.name() == "a.mov");
        assert!(Media::from_content(&json!({"type": "resource_link", "name": "x", "uri": "file:///tmp/a.rs"})).is_none());
        assert!(Media::from_content(&json!({"type": "text", "text": "hi"})).is_none());
    }
}
