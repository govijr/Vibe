//! File tabs: opening, saving, switching and closing them.

use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NavigationTab {
    Agent,
    File(String),
    Tool(crate::docks::Tool),
}

impl Gx {
    pub(crate) fn editor_open_files(&self) -> Vec<String> {
        self.bench.files().filter_map(|file| file.path().map(str::to_string)).collect()
    }

    pub(crate) fn editor_current_diff(&self) -> Option<Change> {
        match &self.bench.doc { Some(Doc::Diff { change, .. }) => Some(change.clone()), _ => None }
    }

    pub(crate) fn navigation_tab(&self) -> Option<NavigationTab> {
        match &self.bench.doc {
            None => Some(NavigationTab::Agent),
            Some(Doc::File) => self.bench.file.path().map(|p| NavigationTab::File(p.to_string())),
            Some(Doc::Tool(t)) => Some(NavigationTab::Tool(*t)),
            _ => None,
        }
    }

    pub(crate) fn restore_navigation_tab(&mut self, tab: &NavigationTab, cx: &mut Context<Self>) -> bool {
        if self.bench.file_busy { return false; }
        match tab {
            NavigationTab::Agent => self.show_conversation_with_tabs(),
            NavigationTab::File(path) => {
                let Some(id) = self.bench.file_by_path(path) else { return false };
                self.activate_file_tab(id);
            },
            NavigationTab::Tool(t) => {
                if !self.tool_open(*t) || !self.docks.tabbed.contains(t) { return false; }
                self.activate_tool_tab(*t);
            }
        }
        cx.notify();
        true
    }

    pub(crate) fn activate_tool_tab(&mut self, t: crate::docks::Tool) {
        if !t.can_tab() || self.bench.file_busy { return; }
        self.save_on_tab_switch();
        self.bench.file_request += 1;
        self.bench.blur();
        self.bench.find_open = false;
        self.bench.replace_open = false;
        self.bench.doc = Some(Doc::Tool(t));
        self.term.focused = t == crate::docks::Tool::Terminal;
        let index = self.docks.tabbed.iter().copied().filter(|tool| *tool == t || self.tool_open(*tool))
            .position(|tool| tool == t).unwrap_or(0);
        self.bench.file_tab_scroll.scroll_to_item(self.bench.files().count() + index);
    }

    pub fn schedule_editor_save(&mut self) {
        self.bench.schedule_save(self.editor_settings.auto_save, Instant::now());
    }

    pub fn save_before_workspace_change(&mut self) -> bool {
        self.save_tabs_before_change(None)
    }

    pub fn has_unsettled_file_edits(&self) -> bool {
        self.bench.file_busy || self.bench.files().any(|file| file.dirty() || file.remote_save.is_some())
    }

    pub(super) fn save_tabs_before_change(&mut self, prefix: Option<&str>) -> bool {
        if self.bench.file_busy {
            return false;
        }
        let dir = Directory::from_view(self);
        let mut ready = true;
        let mut notice = None;
        for file in self.bench.files_mut().filter(|file| file.path()
            .is_some_and(|path| prefix.is_none_or(|prefix| path_within(path, prefix))))
        {
            if file.dirty() && let Some(message) = file.save(&dir, false) {
                notice = Some(message);
            }
            ready &= !file.dirty() && file.remote_save.is_none();
        }
        if let Some(notice) = notice {
            self.set_notice(notice);
        }
        ready
    }

    pub fn save_file(&mut self) {
        if matches!(self.bench.doc, Some(Doc::File)) && !self.bench.file_busy {
            self.try_save_current_file(false);
        }
    }

    pub(super) fn try_save_current_file(&mut self, quiet: bool) {
        let dir = Directory::from_view(self);
        let file = &mut self.bench.file;
        if file.dirty() {
            self.bench.last_poll = None;
        }
        if let Some(notice) = file.save(&dir, quiet) {
            self.set_notice(notice);
        }
    }

    pub(crate) fn save_on_tab_switch(&mut self) {
        self.browser.editing_address = false;
        self.browser.release_focus();
        self.ext_panels.release_focus();
        self.term.focused = false;
        self.bench.file.code.ime_unmark();
        if self.bench.file.remote_save.is_some() && self.bench.file.dirty() {
            self.bench.file.save_due = Some(Instant::now());
        } else {
            self.try_save_current_file(true);
        }
    }

    pub(super) fn tick_file_tabs(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut notice = None;
        let mut changed = false;
        let mut close = Vec::new();
        let busy = self.bench.file_busy;
        let mut directory = None;
        let source = (&self.workspace, &self.remote_host);
        for file in self.bench.files_mut() {
            if file.poll_save(&mut notice) {
                changed = true;
                if std::mem::take(&mut file.close_when_saved) && !file.dirty() {
                    close.push(file.id);
                }
            }
            if !busy && file.auto_save_ready(now) {
                let dir = directory.get_or_insert_with(|| Directory { path: source.0.clone(), host: source.1.clone() });
                if let Some(message) = file.save(dir, true) {
                    notice = Some(message);
                }
                changed = true;
            }
        }
        for id in close {
            self.remove_file_tab(id);
        }
        if let Some(notice) = notice {
            self.set_notice(notice);
        }
        if changed {
            self.bench.last_poll = None;
            cx.notify();
        }
    }

    pub(super) fn focus_file_tab(&mut self, id: u64) {
        if !self.bench.select_file(id) {
            return;
        }
        self.bench.blur();
        self.bench.find_open = false;
        self.bench.replace_open = false;
        self.bench.doc = Some(Doc::File);
        self.bench.last_disk_check = None;
        self.browser.release_focus();
        self.term.focused = false;
        self.bench.editing_code = self.bench.file.viewing.as_ref().is_some_and(|file| file.note.is_none())
            && !self.bench.file.markdown_preview;
        self.touch_caret();
        // Switching tabs restores the viewport. Only explicit jumps reveal the caret.
        self.bench.file.code.reveal = false;
        if let Some(index) = self.bench.files().position(|file| file.id == id) {
            self.bench.file_tab_scroll.scroll_to_item(index);
        }
    }

    pub(super) fn activate_file_tab(&mut self, id: u64) {
        if self.bench.file_busy {
            return;
        }
        self.bench.file_request += 1;
        if self.bench.file.id == id && matches!(self.bench.doc, Some(Doc::File)) && self.bench.editing_code {
            return;
        }
        self.save_on_tab_switch();
        self.focus_file_tab(id);
    }

    pub(super) fn close_file_tab(&mut self, id: u64) {
        if self.bench.file_busy {
            return;
        }
        let dir = Directory::from_view(self);
        let Some(file) = self.bench.file_by_id_mut(id) else { return };
        file.code.ime_unmark();
        let notice = if file.dirty() { file.save(&dir, false) } else { None };
        let can_close = file.remote_save.is_none() && !file.dirty();
        file.close_when_saved = file.remote_save.is_some();
        if can_close {
            self.remove_file_tab(id);
        }
        if let Some(notice) = notice {
            self.set_notice(notice);
        }
    }

    pub fn show_conversation_with_tabs(&mut self) {
        if self.bench.doc.is_some() && !self.bench.file_busy {
            self.save_on_tab_switch();
            self.bench.file_request += 1;
            self.bench.doc = None;
            self.bench.blur();
            self.bench.find_open = false;
            self.bench.replace_open = false;
        }
        self.bench.agent_tab_closed = false;
    }

    pub(super) fn close_agent_tab(&mut self) {
        if self.bench.file_busy {
            return;
        }
        if self.bench.doc.is_none() {
            let id = if self.bench.file.viewing.is_some() {
                self.bench.file.id
            } else if let Some(file) = self.bench.files().next() {
                file.id
            } else if let Some(t) = self.docks.tabbed.iter().copied().find(|t| self.tool_open(*t)) {
                self.activate_tool_tab(t);
                self.bench.agent_tab_closed = true;
                return;
            } else {
                return;
            };
            self.activate_file_tab(id);
        }
        self.bench.agent_tab_closed = true;
    }

    pub(super) fn remove_file_tab(&mut self, id: u64) {
        if self.bench.file.id != id {
            self.bench.file_tabs.remove(&id);
            if self.bench.file_tabs.is_empty() && self.bench.file.viewing.is_none() {
                self.bench.agent_tab_closed = false;
            }
            return;
        }
        self.bench.file = FileBuffer::default();
        let neighbor = self.bench.file_tabs.range(id..).next().or_else(|| self.bench.file_tabs.last_key_value())
            .map(|(&id, _)| id);
        if neighbor.is_none() {
            self.bench.agent_tab_closed = false;
        }
        if matches!(self.bench.doc, Some(Doc::File)) {
            self.bench.file_request += 1;
            if let Some(neighbor) = neighbor {
                self.focus_file_tab(neighbor);
            } else {
                self.bench.file_epoch += 1;
                self.bench.doc = None;
                self.bench.blur();
                self.bench.find_open = false;
            }
        } else if let Some(neighbor) = neighbor {
            self.bench.select_file(neighbor);
        }
    }

    pub(crate) fn workspace_entries_reader(&self) -> impl FnOnce() -> Result<Vec<String>, String> + Send + 'static {
        let dir = Directory::from_view(self);
        move || dir.files()
    }

    pub(crate) fn has_text_file_open(&self) -> bool {
        matches!(self.bench.doc, Some(Doc::File)) && !self.bench.file_busy
            && self.bench.file.viewing.as_ref().is_some_and(|file| file.note.is_none())
    }

    pub fn view_file(&mut self, rel: &str, cx: &mut Context<Self>) -> bool {
        if !self.pane_kind.is_editor() {
            cx.emit(crate::shell::ShellEvent::OpenPane(crate::chat::PaneKind::File(rel.to_string())));
            return true;
        }
        self.view_file_at(rel, None, cx)
    }

    pub fn view_search_hit(&mut self, hit: crate::code_search::Hit, cx: &mut Context<Self>) -> bool {
        if !self.pane_kind.is_editor() {
            cx.emit(crate::shell::ShellEvent::OpenSearchHit(hit));
            return true;
        }
        let path = hit.path.clone();
        self.view_file_at(&path, Some(hit), cx)
    }

    pub(super) fn reveal_search_hit(&mut self, hit: &crate::code_search::Hit) {
        if self.bench.file.viewing.as_ref().is_some_and(|file| file.note.is_none()) {
            self.bench.blur();
            self.bench.find_open = false;
            self.bench.file.markdown_preview = false;
            self.bench.editing_code = true;
            let code = &mut self.bench.file.code;
            code.select_range(hit.selection(&code.text));
            self.touch_caret();
        }
    }

    pub(super) fn view_file_at(&mut self, path: &str, hit: Option<crate::code_search::Hit>, cx: &mut Context<Self>) -> bool {
        if self.bench.file_busy {
            return false;
        }
        if let Some(id) = self.bench.file_by_path(path) {
            self.activate_file_tab(id);
            if let Some(hit) = &hit {
                self.reveal_search_hit(hit);
            }
        } else {
            self.bench.next_file_id += 1;
            self.load_file_tab(path.to_string(), self.bench.next_file_id, false, hit, cx);
        }
        true
    }

    pub(super) fn load_file_tab(&mut self, path: String, id: u64, reload: bool, hit: Option<crate::code_search::Hit>, cx: &mut Context<Self>) {
        let dir = Directory::from_view(self);
        self.bench.file_request += 1;
        let request = self.bench.file_request;
        if matches!(media_kind_for(&path), Some(MediaKind::Audio | MediaKind::Video)) {
            self.finish_file_tab(path, id, Ok(Vec::new()), reload, true, hit.as_ref(), cx);
            return;
        }
        if dir.host.is_none() {
            let result = dir.read_file_preview(&path);
            self.finish_file_tab(path, id, result, reload, true, hit.as_ref(), cx);
            return;
        }

        let epoch = self.bench.file_epoch;
        self.set_notice("Opening remote file…");
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let target = path.clone();
            let result = cx.background_executor().spawn(async move { dir.read_file_preview(&target) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.file_epoch != epoch || Directory::from_view(this) != source {
                    return;
                }
                let activate = this.bench.file_request == request;
                if activate {
                    this.bench.notice = None;
                }
                this.finish_file_tab(path, id, result, reload, activate, hit.as_ref(), cx);
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn finish_file_tab(&mut self, path: String, id: u64, result: Result<Vec<u8>, String>, reload: bool,
        activate: bool, hit: Option<&crate::code_search::Hit>, cx: &mut Context<Self>) {
        let existing = self.bench.file_by_path(&path);
        let id = if reload {
            if existing != Some(id) || self.bench.file_by_id_mut(id).is_none_or(|file| file.dirty()) {
                return;
            }
            let file = self.new_file_buffer(path, id, result, cx);
            if let Some(current) = self.bench.file_by_id_mut(id) {
                *current = file;
            }
            id
        } else if let Some(id) = existing {
            id
        } else {
            let file = self.new_file_buffer(path.clone(), id, result, cx);
            self.bench.file_tabs.insert(id, file);
            let mut folder = parent_path(&path);
            while !folder.is_empty() {
                self.bench.dirs_open.insert(folder.to_string());
                folder = parent_path(folder);
            }
            if let Some(tree) = &self.bench.tree {
                self.bench.file_rows = Arc::new(visible_file_rows(tree, &self.bench.dirs_open));
            }
            id
        };
        if activate {
            if reload && self.bench.file.id == id {
                self.focus_file_tab(id);
            } else {
                self.activate_file_tab(id);
            }
            if let Some(hit) = hit {
                self.reveal_search_hit(hit);
            }
        }
    }

    pub(super) fn new_file_buffer(&self, path: String, id: u64, result: Result<Vec<u8>, String>, cx: &mut Context<Self>) -> FileBuffer {
        let mut file = FileBuffer { id, ..Default::default() };
        let note = match result {
            Err(e) => Some(format!("Couldn't open: {e}")),
            Ok(b) => match media_kind_for(&path) {
                Some(kind @ MediaKind::Image(_)) if b.len() > MEDIA_PREVIEW_MAX_BYTES => {
                    file.media_preview = Some(MediaPreview::External { kind });
                    Some("This image is too large to preview here.".into())
                }
                Some(MediaKind::Image(format)) => {
                    let bytes = b.len();
                    file.media_preview = Some(MediaPreview::Image {
                        image: std::sync::Arc::new(gpui::Image::from_bytes(format, b)),
                        bytes,
                    });
                    Some("Image preview".into())
                }
                Some(kind @ (MediaKind::Audio | MediaKind::Video)) => {
                    file.media_preview = Some(MediaPreview::External { kind });
                    Some(match kind {
                        MediaKind::Audio => "Audio preview".into(),
                        MediaKind::Video => "Video preview".into(),
                        MediaKind::Image(_) => unreachable!(),
                    })
                }
                None if b.len() > EDIT_MAX_BYTES => Some("This file is too large to preview here.".into()),
                None if path.to_ascii_lowercase().ends_with(".ttf") || path.to_ascii_lowercase().ends_with(".otf") => {
                    let family = ttf_parser::Face::parse(&b, 0).ok().and_then(|face| face.names().into_iter()
                        .find(|name| name.name_id == ttf_parser::name_id::FAMILY && name.is_unicode())
                        .and_then(|name| name.to_string()));
                    match family {
                        Some(family) if cx.text_system().add_fonts(vec![std::borrow::Cow::Owned(b)]).is_ok() => {
                            file.media_preview = Some(MediaPreview::Font { family });
                            Some("Font preview".into())
                        }
                        _ => Some("Couldn't preview this font.".into()),
                    }
                }
                None if b.iter().take(8000).any(|&x| x == 0) => Some("Binary file".into()),
                None => match String::from_utf8(b) {
                    Ok(text) => {
                        file.code.set_text(&text);
                        file.code.move_to(0);
                        file.saved = text;
                        None
                    }
                    Err(_) => Some("This file isn't UTF-8 text.".into()),
                },
            },
        };
        file.markdown_preview = note.is_none() && is_markdown_file(&path);
        file.mtime = self.remote_host.is_none().then(|| mtime(&self.workspace.join(&path))).flatten();
        file.viewing = Some(Viewed { lang: lang_for(&path), path, note });
        file
    }
}
