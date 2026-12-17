//! The prompt box: typing, completions, mentions, attachments, history and the mouse.

use super::*;

impl Gx {
    // ---------- input ----------

    pub(crate) fn touch_caret(&mut self) {
        self.bench.file.code.reveal = self.bench.editing_code;
        if self.palette.is_none() && !self.side_input() {
            self.editor.reveal = true;
        }
        self.caret_on = true;
        self.caret_since = Instant::now();
        self.flash = None;
        self.update_completion();
    }

    /// The text changed: stop browsing history.
    pub(crate) fn edited(&mut self) {
        if let Some(p) = self.palette.as_mut() {
            p.selected = 0;
            p.scroll.set_offset(gpui::point(px(0.), px(0.)));
            if matches!(p.mode, panels::PaletteMode::CodeSearch) {
                self.queue_code_search();
            } else if matches!(p.mode, panels::PaletteMode::FileName(_)) {
                self.bench.file_error = None;
            }
            self.caret_since = Instant::now();
            self.caret_on = true;
            return;
        }
        self.history_pos = None;
        self.touch_caret();
        if self.settings && self.picker.editing_hex {
            self.commit_typed_hex();
        }
        if self.bench.editing_code && self.bench.field_ref().is_none() {
            self.schedule_editor_save();
        }
        if self.bench.editing_find {
            self.find_incremental();
        }
    }

    /// The editor that typing goes to: the palette's field while it's open.
    pub(crate) fn ed(&mut self) -> &mut Editor {
        if self.palette.is_some() {
            &mut self.query
        } else if self.cookie_import_shown() {
            &mut self.cookie_import.filter
        } else if self.settings && self.picker.editing_hex {
            &mut self.picker.hex
        } else if self.browser.editing_address {
            &mut self.browser.address
        } else if self.bench.editing_message {
            &mut self.bench.message
        } else if self.bench.field_ref().is_some() {
            self.bench.field().unwrap()
        } else if self.bench.editing_code {
            &mut self.bench.file.code
        } else {
            &mut self.editor
        }
    }

    /// Whether typing goes to a one-line field in a side panel rather than the prompt.
    pub(crate) fn side_input(&self) -> bool {
        self.browser.editing_address || self.bench.editing_message || self.bench.editing_code || self.bench.field_ref().is_some() || (self.settings && self.picker.editing_hex) || self.cookie_import_shown()
    }

    /// Show `/command` or `@file` suggestions for the token under the cursor.
    pub(crate) fn update_completion(&mut self) {
        let cursor = self.editor.cursor();
        let Some((trigger, range)) = compose::token_at(&self.editor.text, cursor) else {
            self.completion = None;
            return;
        };
        let query = self.editor.text[range.start + 1..cursor].to_string();
        let query = query.as_str();
        let fresh = !self.completion.as_ref().is_some_and(|c| c.trigger == trigger && c.range.start == range.start);
        let choices = match trigger {
            Trigger::Slash => {
                if fresh && self.remote_host.is_none() {
                    self.skills = compose::list_skills(&self.workspace);
                }
                // The agent's own commands win over a skill of the same name.
                let mut all: Vec<compose::Command> = self.conv.commands.iter().map(|c| compose::Command { kind: Kind::Command, path: None, ..c.clone() }).collect();
                all.extend(self.skills.iter().filter(|s| !self.conv.commands.iter().any(|c| c.name == s.name)).cloned());
                all.extend(compose::app_actions());
                compose::slash_choices(&all, query)
            }
            Trigger::File if self.remote_host.is_some() => Vec::new(),
            Trigger::File => {
                if self.files.is_none() && matches!(self.conv.status, Status::Ready | Status::Starting) {
                    self.files = Some(compose::list_files(&self.workspace));
                }
                if fresh {
                    self.load_chat_refs();
                }
                let mut c = compose::file_choices(self.files.as_deref().unwrap_or_default(), query);
                c.extend(compose::chat_choices(&self.chats, query, &self.workspace, self.conv.session_id.as_deref()));
                c
            }
        };
        if choices.is_empty() {
            self.completion = None;
            return;
        }
        let selected = match &self.completion {
            Some(c) if !fresh => c.selected.min(choices.len() - 1),
            _ => 0,
        };
        self.completion = Some(Completion { trigger, range, choices, selected });
        self.reveal_completion();
    }

    /// Put the chosen suggestion in place of the token. Returns false when
    /// there was nothing to accept.
    pub(crate) fn accept_completion(&mut self, ix: Option<usize>, cx: &mut Context<Self>) -> bool {
        let Some(c) = self.completion.take() else { return false };
        let Some(choice) = c.choices.get(ix.unwrap_or(c.selected)).cloned() else { return false };
        let range = c.range.start..c.range.end.min(self.editor.text.len());
        match choice.kind {
            Kind::Command if range.start == 0 => {
                self.editor.select_range(range);
                self.editor.insert(&choice.insert);
            }
            // Agents only read a command at the very start, so one picked
            // mid-sentence moves there and the caret stays at the end.
            Kind::Command => {
                self.remove_token(range);
                let rest = self.editor.text.trim().to_string();
                self.editor.set_text(&format!("{}{rest}", choice.insert));
                let end = self.editor.text.len();
                self.editor.move_to(end);
            }
            // A skill becomes a chip; its instructions go along when sent.
            Kind::Skill => {
                let name = choice.label.clone();
                match std::fs::read_to_string(&choice.insert) {
                    Ok(body) => {
                        let text = format!("Instructions from {} (files it mentions are relative to that folder):\n\n{body}", choice.insert);
                        self.insert_mention(range, &name, &name, Kind::Skill, name.trim_start_matches('/').to_string(), Some(text));
                    }
                    Err(e) => self.show_flash(format!("Couldn't read that skill: {e}")),
                }
            }
            // gx's own commands run now and leave the text as it was.
            Kind::Action => {
                self.remove_token(range);
                self.run_app_command(&choice.insert, cx);
            }
            // Files, folders and chats become chips in the text.
            Kind::File | Kind::Folder => {
                let path = self.workspace.join(&choice.insert);
                let name = format!("@{}{}", choice.label, if choice.kind == Kind::Folder { "/" } else { "" });
                let rel = format!("@{}{}", choice.insert, if choice.kind == Kind::Folder { "/" } else { "" });
                let target = path.to_string_lossy().into_owned();
                self.insert_mention(range, &name, &rel, choice.kind, target, None);
            }
            Kind::Chat => {
                let Some(chat) = self.chats.iter().find(|c| c.id == choice.insert).cloned() else { return false };
                let text = chat
                    .path
                    .as_ref()
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .or_else(|| compose::claude_transcript(&chat.id));
                if text.is_none() {
                    self.show_flash("Vibe hasn't seen this chat's messages yet. Open it from history once to make them available.");
                }
                let name = format!("@{}", chat.title.chars().take(40).collect::<String>().trim().replace(' ', "\u{a0}"));
                self.insert_mention(range, &name, &name, Kind::Chat, chat.title.clone(), text);
            }
        }
        self.history_pos = None;
        self.caret_since = Instant::now();
        self.caret_on = true;
        true
    }

    /// A `/` command gx handles itself.
    pub(crate) fn run_app_command(&mut self, name: &str, cx: &mut Context<Self>) {
        match name {
            "new" => {
                if self.busy() {
                    self.show_flash(self.wait_message());
                } else {
                    self.start_new_conversation();
                }
            }
            "history" => self.toggle_sidebar(),
            "changes" => cx.emit(shell::ShellEvent::OpenPane(PaneKind::Changes)),
            "files" => cx.emit(shell::ShellEvent::OpenPane(PaneKind::Files)),
            "terminal" => cx.emit(shell::ShellEvent::OpenPane(PaneKind::Terminal)),
            "browser" => cx.emit(shell::ShellEvent::OpenPane(PaneKind::Browser)),
            "export" => self.export(cx),
            "settings" => self.open_settings(),
            _ => {}
        }
    }

    /// Delete a typed `@…` or `/…` token, and one of the spaces around it.
    pub(crate) fn remove_token(&mut self, range: std::ops::Range<usize>) {
        let text = &self.editor.text;
        let mut r = range;
        if text[r.end..].starts_with(' ') && (r.start == 0 || text[..r.start].ends_with(' ')) {
            r.end += 1;
        }
        self.editor.select_range(r);
        self.editor.insert("");
    }

    /// Put a chip's token (`name`, like `@theme.rs`) where the typed `@…`
    /// was. A second mention with the same name uses `path` instead, so
    /// tokens stay distinct.
    pub(crate) fn insert_mention(&mut self, range: std::ops::Range<usize>, name: &str, path: &str, kind: Kind, target: String, text: Option<String>) {
        let existing = self.mentions.iter().find(|m| m.target == target).map(|m| m.token.clone());
        let token = existing.clone().unwrap_or_else(|| {
            let short = name.to_string();
            if self.mentions.iter().any(|m| m.token == short) {
                path.to_string()
            } else {
                short
            }
        });
        self.editor.select_range(range);
        self.editor.insert(&format!("{token} "));
        if existing.is_none() {
            self.mentions.push(Mention { token, kind, target, text });
        }
    }

    /// Where each chip's token sits in the prompt, and the command at its
    /// start, as spans for the editor to draw as pills.
    pub(crate) fn prompt_chips(&self) -> Vec<editor::Chip> {
        let text = &self.editor.text;
        let mut out: Vec<editor::Chip> = Vec::new();
        let bg: gpui::Hsla = rgba(0x4a6cf71c).into();
        let ink: gpui::Hsla = rgb(INK).into();
        for m in &self.mentions {
            for (start, _) in text.match_indices(m.token.as_str()) {
                let end = start + m.token.len();
                let before_ok = start == 0 || text[..start].ends_with([' ', '\n']);
                let after_ok = end == text.len() || text[end..].starts_with([' ', '\n']);
                if !before_ok || !after_ok || out.iter().any(|c| c.range.start < end && start < c.range.end) {
                    continue;
                }
                if m.kind == Kind::Skill {
                    out.push(editor::Chip { range: start..end, icon: None, bg, text: rgb(ACCENT).into() });
                    continue;
                }
                let name = m.token.trim_start_matches('@');
                let icon = match m.kind {
                    Kind::File => {
                        let (ch, color) = file_icons::glyph(name);
                        editor::ChipIcon::Glyph { ch, font: "seti".into(), color: color.into() }
                    }
                    Kind::Folder => editor::ChipIcon::Svg { path: "icons/files.svg".into(), color: rgb(ACCENT).into() },
                    _ => editor::ChipIcon::Svg { path: "icons/chat.svg".into(), color: rgb(ACCENT).into() },
                };
                out.push(editor::Chip { range: start..end, icon: Some(icon), bg, text: ink });
            }
        }
        // A known command at the very start reads as a chip too.
        if let Some(word) = text.strip_prefix('/').map(|t| t.split([' ', '\n']).next().unwrap_or_default()) {
            if !word.is_empty() && self.conv.commands.iter().any(|c| c.name == word) {
                out.push(editor::Chip { range: 0..word.len() + 1, icon: None, bg, text: rgb(ACCENT).into() });
            }
        }
        out
    }

    /// The chip whose token ends right at the caret, to delete as one piece.
    pub(crate) fn chip_before_caret(&self) -> Option<std::ops::Range<usize>> {
        if self.editor.selected_text().is_some() {
            return None;
        }
        let cursor = self.editor.cursor();
        self.prompt_chips().into_iter().map(|c| c.range).find(|r| r.end == cursor || (r.end + 1 == cursor && self.editor.text[r.end..].starts_with(' ')))
    }

    /// The prompt as the agent should read it: chip tokens become paths or
    /// chat titles, and the chips' files and chats become attachments.
    pub(crate) fn expand_mentions(&mut self, text: &str) -> (String, Vec<Attachment>) {
        let mut out = text.to_string();
        let mut extra = Vec::new();
        for m in std::mem::take(&mut self.mentions) {
            if !out.contains(m.token.as_str()) {
                continue;
            }
            match m.kind {
                Kind::Skill => {
                    out = out.replace(m.token.as_str(), &format!("(use the \"{}\" skill)", m.target));
                    if let Some(t) = m.text {
                        extra.push(Attachment::Text { name: format!("Skill \"{}\"", m.target), text: t });
                    }
                }
                Kind::Chat => {
                    out = out.replace(m.token.as_str(), &format!("the earlier chat \"{}\"", m.target));
                    if let Some(t) = m.text {
                        let t = if t.len() > 60_000 {
                            let mut cut = t.len() - 60_000;
                            while !t.is_char_boundary(cut) {
                                cut += 1;
                            }
                            format!("(earlier part left out)\n\n{}", &t[cut..])
                        } else {
                            t
                        };
                        extra.push(Attachment::Chat { title: m.target.clone(), text: t });
                    }
                }
                _ => {
                    let path = PathBuf::from(&m.target);
                    let rel = compose::relative(&self.workspace, &path);
                    let rel = if m.kind == Kind::Folder { format!("{rel}/") } else { rel };
                    out = out.replace(m.token.as_str(), &format!("@{rel}"));
                    // Files are picked up from the @path; folders and images are attached here.
                    if m.kind == Kind::Folder {
                        extra.push(Attachment::File { path });
                    } else if let Some(a @ Attachment::Image { .. }) = Attachment::from_path(&path) {
                        extra.push(a);
                    }
                }
            }
        }
        (out, extra)
    }

    /// Chats for the `@` menu: gx's saved ones, then the agent's history.
    pub(crate) fn load_chat_refs(&mut self) {
        let mut chats = compose::list_chats();
        for s in &self.sessions {
            let file_id = compose::chat_file_name(&s.id).trim_end_matches(".md").to_string();
            if let Some(c) = chats.iter_mut().find(|c| c.id == file_id) {
                c.id = s.id.clone();
                continue;
            }
            let when = s.updated.as_deref().and_then(|u| u.get(..10)).unwrap_or_default().to_string();
            chats.push(compose::ChatRef { id: s.id.clone(), title: s.title.clone(), path: None, cwd: s.cwd.clone(), when });
        }
        self.chats = chats;
        if self.sessions.is_empty() && matches!(self.conv.status, Status::Ready) && !self.busy() {
            self.refresh_sessions();
        }
    }

    pub(crate) fn move_completion(&mut self, down: bool) -> bool {
        let Some(c) = self.completion.as_mut() else { return false };
        let n = c.choices.len();
        c.selected = if down { (c.selected + 1) % n } else { (c.selected + n - 1) % n };
        self.reveal_completion();
        true
    }

    /// Keep the highlighted suggestion in view; section headings are
    /// children of the list too, so they count.
    pub(crate) fn reveal_completion(&self) {
        let Some(c) = &self.completion else { return };
        let mut child = 0;
        let mut last = None;
        for (i, ch) in c.choices.iter().enumerate() {
            if last != Some(ch.kind) {
                child += 1;
                last = Some(ch.kind);
            }
            if i == c.selected {
                break;
            }
            child += 1;
        }
        self.completion_scroll.scroll_to_item(child);
    }

    /// Where this conversation's transcript is saved, for `@` mentions in later chats.
    pub(crate) fn transcript_path(&self) -> Option<PathBuf> {
        let id = self.conv.session_id.as_ref()?;
        Some(compose::chats_dir()?.join(compose::chat_file_name(id)))
    }

    /// Save the conversation so later chats can `@` mention it.
    pub(crate) fn save_transcript(&self) {
        if self.conv.turns.iter().all(|t| t.prompt.is_empty() && t.attachments.is_empty() && t.items.is_empty()) {
            return;
        }
        let Some(path) = self.transcript_path() else { return };
        let title = self.conv.title.clone().unwrap_or_else(|| clip(self.conv.turns.first().map(|t| t.prompt.as_str()).unwrap_or("Conversation"), 60));
        let body = self.to_markdown(&title);
        // Line two records the folder, so this folder's chats list first.
        let body = match body.split_once('\n') {
            Some((head, rest)) => format!("{head}\n<!-- cwd: {} -->{rest}", self.workspace.to_string_lossy()),
            None => body,
        };
        #[cfg(unix)]
        if let Some(id) = &self.conv.session_id {
            let _ = path;
            if let Err(error) = crate::host::ipc::save_transcript(id.clone(), body) {
                eprintln!("vibe: could not export desktop transcript: {error}");
            }
        }
        #[cfg(not(unix))]
        {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, body);
        }
    }

    pub(crate) fn add_attachments(&mut self, paths: &[PathBuf]) {
        for p in paths {
            match Attachment::from_path(p) {
                // Dropped or pasted files join the text as chips; images stay as thumbnails.
                Some(Attachment::File { .. }) if self.remote_host.is_some() => {
                    self.show_flash("Use a path on the remote host in your prompt.");
                }
                Some(Attachment::File { path }) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    let rel = compose::relative(&self.workspace, &path);
                    let at = self.editor.cursor();
                    let needs_space = at > 0 && !self.editor.text[..at].ends_with([' ', '\n']);
                    if needs_space {
                        self.editor.insert(" ");
                    }
                    let at = self.editor.cursor();
                    self.insert_mention(at..at, &format!("@{name}"), &format!("@{rel}"), Kind::File, path.to_string_lossy().into_owned(), None);
                }
                Some(a) => self.attachments.push(a),
                None => {}
            }
        }
        self.focus_last_turn();
    }

    /// Attachments only show in the box under the latest turn.
    pub(crate) fn focus_last_turn(&mut self) {
        let last = self.conv.turns.len().saturating_sub(1);
        if self.active != last {
            self.selection.clear();
        }
        self.active = last;
        self.follow = true;
    }

    pub(crate) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selection.text() {
            self.copy_text("selection".into(), text, cx);
        }
    }

    /// Quote the selected text in the next message.
    pub(crate) fn quote_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(span), Some(text)) = (self.selection.span(), self.selection.text()) else { return };
        self.quote = Some(Quote { turn: self.active, span, text: text.trim().to_string() });
        self.selection.clear();
        window.focus(&self.focus);
        // The box is under the latest turn; there, stay where you were reading.
        if self.active + 1 != self.conv.turns.len() {
            self.focus_last_turn();
            self.scroll.scroll_to_bottom();
        }
        self.touch_caret();
        cx.notify();
    }

    pub(crate) fn paste(&mut self, cx: &mut Context<Self>) {
        let item = cx.read_from_clipboard();
        let images: Vec<_> = item.iter().flat_map(|item| item.entries()).filter_map(|entry| {
            match entry {
                gpui::ClipboardEntry::Image(image) => Some(image.clone()),
                _ => None,
            }
        }).collect();
        #[cfg(target_os = "macos")]
        let images = if images.is_empty() { compose::mac_pasteboard::images() } else { images };
        if !images.is_empty() {
            for image in images {
                let n = self.attachments.len() + 1;
                let ext = image.format.mime_type().rsplit(['/', '\\']).next().unwrap_or("png").replace("svg+xml", "svg");
                self.attachments.push(Attachment::Image {
                    name: format!("Pasted image {n}.{ext}"),
                    image: std::sync::Arc::new(image),
                });
            }
            self.focus_last_turn();
            return;
        }
        let Some(text) = item.and_then(|item| item.text()) else { return };
        match compose::paths_in_text(&text) {
            Some(paths) => self.add_attachments(&paths),
            None => self.editor.insert(&text.replace("\r\n", "\n")),
        }
    }

    pub(crate) fn escape(&mut self) {
        if self.link_menu.take().is_some() {
            return;
        }
        if self.model_menu || (self.sidebar && !self.history_docked()) || self.mode_menu || self.access_menu || self.run.menu {
            self.run.menu = false;
            self.access_menu = false;
            self.model_menu = false;
            self.mode_menu = false;
            self.dismiss_sidebar();
        } else if self.selection.span().is_some() {
            self.selection.clear();
        } else if self.quote.is_some() {
            self.quote = None;
        } else if self.conv.running() {
            self.cancel();
        } else if self.editor.selected_text().is_some() {
            let c = self.editor.cursor();
            self.editor.move_to(c);
        }
    }

    pub(crate) fn history_up(&mut self) {
        let next = self.history_pos.map_or(0, |p| p + 1);
        let Some(entry) = self.history.iter().rev().nth(next).cloned() else { return };
        if self.history_pos.is_none() {
            self.history_stash = self.editor.text.clone();
        }
        self.history_pos = Some(next);
        self.editor.set_text(&entry);
    }

    pub(crate) fn history_down(&mut self) {
        match self.history_pos {
            Some(0) => {
                self.history_pos = None;
                let stash = std::mem::take(&mut self.history_stash);
                self.editor.set_text(&stash);
            }
            Some(p) => {
                if let Some(entry) = self.history.iter().rev().nth(p - 1).cloned() {
                    self.history_pos = Some(p - 1);
                    self.editor.set_text(&entry);
                }
            }
            None => {}
        }
    }

    pub(crate) fn copy_text(&mut self, key: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some((key, Instant::now()));
        cx.notify();
    }

    pub(crate) fn was_copied(&self, key: &str) -> bool {
        self.copied.as_ref().is_some_and(|(k, _)| k == key)
    }

    pub(crate) fn on_mouse_down_input(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        self.browser.editing_address = false;
        self.bench.blur();
        self.selection.clear();
        let ix = self.editor.index_for_mouse(ev.position);
        match ev.click_count {
            2 => self.editor.select_word_at(ix),
            n if n >= 3 => self.editor.select_all(),
            _ if ev.modifiers.shift => self.editor.select_to(ix),
            _ => self.editor.move_to(ix),
        }
        self.editor.selecting = true;
        self.touch_caret();
        cx.stop_propagation();
        cx.notify();
    }

    pub(crate) fn on_mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.move_floating_resize(ev, window) {
            cx.notify();
            return;
        }
        if self.move_floating_terminal(ev, window) {
            cx.notify();
            return;
        }
        if let Some((id, start, rect)) = self.floating_drag {
            if ev.dragging() {
                let (_, _, w, h) = self.pane_rect(window);
                if let Some(f) = self.floating_chats.iter_mut().find(|f| f.id == id) {
                    f.rect.x = (rect.x + f32::from(ev.position.x - start.x)).clamp(0., (w - 80.).max(0.));
                    f.rect.y = (rect.y + f32::from(ev.position.y - start.y)).clamp(35., (h - 40.).max(35.));
                }
                cx.notify();
                return;
            }
            self.floating_drag = None;
        }
        if let Some(side) = self.docks.resizing {
            let (x, y, pane_w, pane_h) = self.pane_rect(window);
            let (mx, my, z) = (f32::from(ev.position.x), f32::from(ev.position.y), self.zoom);
            let side_min = if self.pane_kind == PaneKind::Editor { (pane_w / z * 0.45).min(200.) } else { 240. };
            let side_max = if self.pane_kind == PaneKind::Editor { (pane_w / z * 0.45).max(side_min) }
                else { (pane_w / z - 380.).max(side_min) };
            match side {
                docks::Side::Left => self.docks.left_w = Some(((mx - x) / z).clamp(side_min, side_max)),
                docks::Side::Right => self.docks.right_w = Some(((x + pane_w - mx) / z).clamp(240., side_max)),
                docks::Side::Bottom => self.docks.bottom_h = Some(((y + pane_h - my) / z).clamp(120., (pane_h / z - 160.).max(120.))),
            }
            cx.notify();
            return;
        }
        if let Some(drag) = self.chat_pane_drag.clone() {
            if ev.dragging() {
                let dx = f32::from(ev.position.x) - f32::from(drag.start.x);
                let dy = f32::from(ev.position.y) - f32::from(drag.start.y);
                let active = drag.active || dx * dx + dy * dy >= 16.;
                let target = if active { self.chat_pane_at(ev.position, drag.id) } else { None };
                if let Some(drag) = self.chat_pane_drag.as_mut() {
                    drag.active = active;
                    drag.target = target;
                    drag.position = ev.position;
                }
                cx.notify();
                return;
            }
            self.chat_pane_drag = None;
        }
        if let Some((path, axis, area)) = self.chat_drag.clone() {
            if ev.dragging() {
                let r = match axis {
                    shell::Axis::Row => (f32::from(ev.position.x) - area.x) / area.w.max(1.),
                    shell::Axis::Column => (f32::from(ev.position.y) - area.y) / area.h.max(1.),
                };
                self.chat_tree.set_ratio(&path, r);
                cx.notify();
                return;
            }
            self.chat_drag = None;
        }
        if self.picker.drag.is_some() && ev.dragging() {
            self.picker_drag_to(ev.position, cx);
            cx.notify();
            return;
        }
        if self.bench.file.code.selecting && ev.dragging() {
            self.bench.file.code.move_to_point(ev.position, true);
            self.bench.file.code.reveal = true;
            cx.notify();
            return;
        }
        if self.editor.selecting && ev.dragging() {
            let ix = self.editor.index_for_mouse(ev.position);
            self.editor.select_to(ix);
            cx.notify();
            return;
        }
        if self.selection.dragging && ev.dragging() {
            self.drag_selection(ev.position);
            cx.notify();
        }
    }

    pub(crate) fn on_mouse_up(&mut self, ev: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.floating_resize = None;
        self.stop_floating_terminal_drag();
        self.floating_drag = None;
        if let Some(drag) = self.chat_pane_drag.take() {
            if drag.active {
                if let Some((target, placement)) = self.chat_pane_at(ev.position, drag.id) {
                    self.chat_tree = super::panes::pane_drop_tree(&self.chat_tree, drag.id, target, placement);
                    self.chat_layout_motion.animate_rearrangement();
                    cx.notify();
                }
            }
            cx.notify();
        }
        self.editor.selecting = false;
        if std::mem::take(&mut self.selection.dragging) {
            // The selection's buttons appear once the drag ends.
            cx.notify();
        }
        self.bench.file.code.selecting = false;
        if self.picker.drag.take().is_some() {
            self.save_custom_theme();
            self.picker.saved_at = None;
            cx.notify();
        }
        if self.docks.resizing.take().is_some() {
            self.docks.save_sizes();
        }
        self.chat_drag = None;
    }
}

impl EditorHost for Gx {
    fn input_focus(&self) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for Gx {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        self.ed().ime_text_for_range(r, actual)
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.ed().ime_selection())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        if self.terminal_has_focus() || self.browser_has_focus() || self.ext_has_focus() {
            return None;
        }
        if self.palette.is_some() {
            self.query.ime_marked()
        } else if self.cookie_import_shown() {
            self.cookie_import.filter.ime_marked()
        } else if self.browser.editing_address {
            self.browser.address.ime_marked()
        } else if self.bench.editing_message {
            self.bench.message.ime_marked()
        } else if let Some(f) = self.bench.field_ref() {
            f.ime_marked()
        } else if self.bench.editing_code {
            self.bench.file.code.ime_marked()
        } else {
            self.editor.ime_marked()
        }
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.ed().ime_unmark();
    }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if self.terminal_insert_text(text) || self.browser_insert_text(text) || self.ext_insert_text(text) {
            cx.notify();
            return;
        }
        let mut chars = text.chars();
        if let (None, Some(c), None) = (&r, chars.next(), chars.next()) {
            if self.bench.editing_code && self.bench.field_ref().is_none() && self.palette.is_none() && self.code_type(c) {
                self.edited();
                cx.notify();
                return;
            }
        }
        self.ed().ime_replace(r, text);
        self.edited();
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        sel: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_has_focus() || self.browser_has_focus() || self.ext_has_focus() {
            return;
        }
        self.ed().ime_replace_and_mark(r, text, sel);
        self.edited();
        cx.notify();
    }
    fn bounds_for_range(&mut self, r: Range<usize>, _: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        self.ed().ime_bounds(r)
    }
    fn character_index_for_point(&mut self, p: gpui::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        self.ed().ime_index_for_point(p)
    }
}
