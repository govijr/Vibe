//! Opening and closing the panel, the file tree's edits, and polling git.

use super::*;

impl Gx {
    pub fn toggle_workbench(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.bench.open && self.bench.tab() == tab {
            self.close_workbench();
        } else {
            self.open_workbench(tab, cx);
        }
    }

    pub fn reset_code_horizontal_scroll(&mut self) {
        let offset = self.bench.file.code_scroll.offset();
        self.bench.file.code_scroll.set_offset(gpui::point(px(0.), offset.y));
        self.bench.file.code.reveal = self.bench.editing_code;
    }

    pub fn open_workbench(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.bench.file_menu = None;
        self.make_room(crate::docks::Tool::Workbench);
        self.bench.open = true;
        self.bench.tab = Some(tab);
        if tab == Tab::Files {
            if self.bench.tree.is_none() {
                self.load_tree(cx);
            } else if self.remote_host.is_none() {
                self.read_file_tree(self.bench.tree_dirs.clone(), cx);
            }
        }
        if tab != Tab::Files {
            self.bench.editing_code = false;
        }
        self.poll_git(cx);
    }

    pub fn close_workbench(&mut self) {
        self.bench.file_menu = None;
        self.save_file();
        self.bench.open = false;
        self.bench.editing_message = false;
        self.bench.editing_code = false;
        self.bench.confirm = None;
        self.bench.commit_menu = false;
    }

    /// Forget everything about the old folder when the workspace changes.
    pub fn reset_workbench(&mut self) {
        self.dismiss_palette_file_search();
        let open = self.bench.open;
        let tab = self.bench.tab;
        self.bench = Workbench {
            open,
            tab,
            file_epoch: self.bench.file_epoch + 1,
            tree_revision: self.bench.tree_revision + 1,
            ..Default::default()
        };
    }

    pub(super) fn load_tree(&mut self, cx: &mut Context<Self>) {
        self.read_file_tree(None, cx);
    }

    pub(super) fn read_file_tree(&mut self, previous: Option<Arc<TreeDirectories>>, cx: &mut Context<Self>) {
        if self.bench.loading_tree {
            return;
        }
        self.bench.tree_requested = true;
        self.bench.loading_tree = true;
        let dir = Directory::from_view(self);
        let revision = self.bench.tree_revision;
        let open = self.bench.dirs_open.clone();
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let result = cx.background_executor().spawn(async move {
                let (listing, dirs) = if dir.host.is_some() {
                    (dir.remote_listing("", compose::LIST_LIMIT)?, None)
                } else if let Some((paths, dirs)) = scan_local_tree(&dir.path, previous.as_deref()) {
                    (Listing { paths, partial: HashSet::new() }, Some(Arc::new(dirs)))
                } else {
                    return Ok(None);
                };
                let refs: Vec<&str> = listing.paths.iter().map(String::as_str).collect();
                let tree = build_tree(&refs);
                let rows = visible_file_rows(&tree, &open);
                Ok::<_, String>(Some((tree, listing, dirs, rows, open)))
            }).await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.tree_revision != revision || Directory::from_view(this) != source {
                    return;
                }
                this.bench.loading_tree = false;
                this.bench.last_tree_check = Some(Instant::now());
                if source.host.is_none() {
                    crate::wake::poke();
                }
                match result {
                    Ok(Some((tree, listing, dirs, rows, open))) => {
                        this.bench.file_rows = Arc::new(if this.bench.dirs_open == open { rows } else { visible_file_rows(&tree, &this.bench.dirs_open) });
                        this.bench.tree = Some(tree);
                        this.bench.tree_partial = listing.partial;
                        this.bench.tree_paths = if source.host.is_some() { listing.paths } else { Vec::new() };
                        this.bench.tree_dirs = dirs;
                        this.load_open_partial_dirs(cx);
                    }
                    Ok(None) => return,
                    Err(error) => this.set_notice(error),
                }
                cx.notify();
            });
        }).detach();
    }

    /// Lists open folders the remote tree has only in part, each on its own.
    pub(super) fn load_open_partial_dirs(&mut self, cx: &mut Context<Self>) {
        let b = &self.bench;
        let mut open: Vec<String> = b.tree_partial.iter()
            .filter(|dir| !dir.is_empty() && b.dirs_open.contains(*dir) && !b.tree_loading_dirs.contains(*dir))
            .cloned().collect();
        // A folder's own listing covers its subfolders; they get theirs after.
        open.sort();
        open.dedup_by(|later, earlier| later.starts_with(&format!("{earlier}/")));
        for dir in open {
            self.load_tree_dir(dir, cx);
        }
    }

    /// Lists one folder of the remote tree on its own, filling in what the
    /// workspace listing left out.
    pub(super) fn load_tree_dir(&mut self, path: String, cx: &mut Context<Self>) {
        if self.remote_host.is_none() || !self.bench.tree_loading_dirs.insert(path.clone()) {
            return;
        }
        let dir = Directory::from_view(self);
        let revision = self.bench.tree_revision;
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let sub = path.clone();
            let result = cx.background_executor().spawn(async move { dir.remote_listing(&sub, compose::LIST_LIMIT) }).await;
            let _ = this.update(cx, |this, cx| {
                if this.bench.tree_revision != revision || Directory::from_view(this) != source {
                    return;
                }
                this.bench.tree_loading_dirs.remove(&path);
                match result {
                    Ok(listing) => {
                        merge_listing(&mut this.bench.tree_paths, &mut this.bench.tree_partial, &path, listing);
                        let refs: Vec<&str> = this.bench.tree_paths.iter().map(String::as_str).collect();
                        let tree = build_tree(&refs);
                        this.bench.file_rows = Arc::new(visible_file_rows(&tree, &this.bench.dirs_open));
                        this.bench.tree = Some(tree);
                        this.load_open_partial_dirs(cx);
                    }
                    Err(error) => {
                        // Don't try again on every open; Refresh lists everything anew.
                        this.bench.tree_partial.remove(&path);
                        this.set_notice(error);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn refresh_file_tree(&mut self, cx: &mut Context<Self>) {
        self.invalidate_file_tree();
        self.bench.last_poll = None;
        self.load_tree(cx);
    }

    pub(super) fn invalidate_file_tree(&mut self) {
        self.bench.tree_revision += 1;
        self.bench.loading_tree = false;
        self.bench.tree_requested = false;
        self.bench.tree_dirs = None;
        self.bench.last_tree_check = None;
        self.bench.tree_loading_dirs.clear();
    }

    pub(super) fn next_file_tree_check(&self) -> Option<Instant> {
        (self.remote_host.is_none() && self.shown && self.bench.open
            && self.bench.tab() == Tab::Files && self.bench.tree.is_some() && !self.bench.loading_tree)
            .then(|| self.bench.last_tree_check.map_or_else(Instant::now, |t| t + FILE_TREE_CHECK_INTERVAL))
    }

    pub fn dismiss_file_menu(&mut self) -> bool {
        self.bench.file_menu.take().is_some()
    }

    pub(super) fn begin_file_name(&mut self, edit: FileNameEdit) {
        if self.bench.file_busy {
            return;
        }
        let name = match &edit {
            FileNameEdit::Rename(path) => file_name(path).to_string(),
            _ => String::new(),
        };
        self.bench.file_error = None;
        self.open_palette(crate::panels::PaletteMode::FileName(edit), &name);
    }

    pub fn submit_file_name(&mut self, edit: FileNameEdit, cx: &mut Context<Self>) {
        if self.bench.file_busy {
            return;
        }
        if edit == FileNameEdit::NewBranch {
            self.create_branch(self.query.text.trim().to_string(), cx);
            return;
        }
        let name = &self.query.text;
        let change = match &edit {
            FileNameEdit::NewBranch => return,
            FileNameEdit::NewFile(parent) => named_child(parent, name).map(|path| FileChange::Create { path, directory: false }),
            FileNameEdit::NewFolder(parent) => named_child(parent, name).map(|path| FileChange::Create { path, directory: true }),
            FileNameEdit::Rename(path) if file_name(path) == name => {
                self.palette = None;
                return;
            }
            FileNameEdit::Rename(path) => named_child(parent_path(path), name).map(|to| FileChange::Rename { from: path.clone(), to }),
        };
        match change {
            Ok(change) => self.apply_file_change(change, Some(edit), cx),
            Err(error) => self.bench.file_error = Some(error),
        }
    }

    pub(super) fn delete_tree_item(&mut self, path: String, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.bench.file_busy {
            return;
        }
        let dir = Directory::from_view(self);
        let remote = dir.host.is_some();
        let title = if remote { "Permanently delete" } else { "Move to Trash" };
        let action = if remote { "Delete" } else { "Move to Trash" };
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("{title} “{}”?", file_name(&path)),
            Some(&path), &["Cancel", action], cx);
        cx.spawn(async move |this, cx| {
            if answer.await.ok() == Some(1) {
                let _ = this.update(cx, |this, cx| {
                    if Directory::from_view(this) == dir {
                        this.apply_file_change(FileChange::Delete(path), None, cx);
                    }
                });
            }
        }).detach();
    }

    pub(super) fn apply_file_change(&mut self, change: FileChange, edit: Option<FileNameEdit>, cx: &mut Context<Self>) {
        if self.bench.file_busy {
            return;
        }
        let old_path = match &change {
            FileChange::Rename { from, .. } | FileChange::Delete(from) => Some(from.as_str()),
            _ => None,
        };
        let affects_editor = matches!(self.bench.doc, Some(Doc::File))
            && old_path.is_some_and(|from| self.bench.file.viewing.as_ref().is_some_and(|v| path_within(&v.path, from)));
        if old_path.is_some_and(|path| !self.save_tabs_before_change(Some(path))) {
            if edit.is_some() {
                self.bench.file_error = Some("Save the open file before renaming it.".into());
            } else {
                self.set_notice("Save the open file before moving it.");
            }
            cx.notify();
            return;
        }
        let was_editing = self.bench.editing_code && affects_editor;
        if affects_editor {
            self.bench.blur();
        }
        self.bench.file_busy = true;
        if old_path.is_some() {
            self.bench.file_epoch += 1;
        }
        self.bench.file_error = None;
        self.bench.file_request += 1;
        let dir = Directory::from_view(self);
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let (change, result) = cx.background_executor().spawn(async move {
                let result = dir.change_file(&change);
                (change, result)
            }).await;
            let _ = this.update(cx, |this, cx| {
                if Directory::from_view(this) != source {
                    return;
                }
                this.bench.file_busy = false;
                if was_editing && matches!(this.bench.doc, Some(Doc::File)) {
                    this.bench.editing_code = true;
                }
                let prompt_open = matches!(this.palette.as_ref().map(|p| &p.mode),
                    Some(crate::panels::PaletteMode::FileName(current)) if Some(current) == edit.as_ref());
                match result {
                    Ok(()) => {
                        if prompt_open {
                            this.palette = None;
                        }
                        this.finish_file_change(change, cx);
                    }
                    Err(error) if prompt_open => this.bench.file_error = Some(error),
                    Err(error) => this.set_notice(error),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn finish_file_change(&mut self, change: FileChange, cx: &mut Context<Self>) {
        match change {
            FileChange::Create { path, directory } => {
                let mut parent = if directory { &path[..] } else { parent_path(&path) };
                while !parent.is_empty() {
                    self.bench.dirs_open.insert(parent.to_string());
                    parent = parent_path(parent);
                }
                if !directory {
                    self.view_file(&path, cx);
                }
            }
            FileChange::Rename { from, to } => {
                let remap = |path: &str| format!("{to}{}", &path[from.len()..]);
                self.bench.dirs_open = self.bench.dirs_open.drain().map(|path| {
                    if path_within(&path, &from) { remap(&path) } else { path }
                }).collect();
                let mut parent = parent_path(&to);
                while !parent.is_empty() {
                    self.bench.dirs_open.insert(parent.to_string());
                    parent = parent_path(parent);
                }
                for file in self.bench.files_mut() {
                    if let Some(v) = file.viewing.as_mut().filter(|v| path_within(&v.path, &from)) {
                        v.path = remap(&v.path);
                        v.lang = lang_for(&v.path);
                    }
                }
                if matches!(&self.bench.doc, Some(Doc::Diff { change, .. }) if path_within(&change.path, &from)) {
                    self.close_doc();
                }
            }
            FileChange::Delete(path) => {
                self.bench.dirs_open.retain(|open| !path_within(open, &path));
                self.bench.file_tabs.retain(|_, file| !file.path().is_some_and(|file| path_within(file, &path)));
                if self.bench.file.path().is_some_and(|file| path_within(file, &path)) {
                    self.remove_file_tab(self.bench.file.id);
                }
                if matches!(&self.bench.doc, Some(Doc::Diff { change, .. }) if path_within(&change.path, &path)) {
                    self.close_doc();
                }
            }
        }
        self.refresh_file_tree(cx);
    }

    pub(super) fn move_tree_item(&mut self, from: &str, folder: &str, cx: &mut Context<Self>) {
        if path_within(folder, from) { self.set_notice("Cannot move a folder into itself."); cx.notify(); return; }
        match named_child(folder, file_name(from)) {
            Ok(to) if to == from => {},
            Ok(to) => self.apply_file_change(FileChange::Rename { from: from.into(), to }, None, cx),
            Err(error) => { self.set_notice(error); cx.notify(); }
        }
    }

    pub(super) fn import_dropped_paths(&mut self, paths: &[PathBuf], folder: String, cx: &mut Context<Self>) {
        if self.bench.file_busy { self.set_notice("Please wait for the current file operation."); cx.notify(); return; }
        self.bench.file_busy = true;
        let dir = Directory::from_view(self);
        let paths = paths.to_vec();
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let (count, errors) = cx.background_executor().spawn(async move {
                let mut count = 0;
                let mut errors = Vec::new();
                for path in paths {
                    match import_local(&dir, &path, &folder) {
                        Ok(()) => count += 1,
                        Err(error) => errors.push(format!("{}: {error}", path.display())),
                    }
                }
                (count, errors)
            }).await;
            let _ = this.update(cx, |this, cx| {
                if Directory::from_view(this) != source { return; }
                this.bench.file_busy = false;
                if errors.is_empty() { this.set_notice(format!("Imported {count} item(s).")); }
                else { this.set_notice(errors.join("; ")); }
                this.refresh_file_tree(cx);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn set_notice(&mut self, text: impl Into<String>) {
        self.bench.notice = Some((text.into(), Instant::now()));
    }

    /// Called every frame: polls git, follows the open file on disk, and
    /// clears old notices.
    pub fn tick_workbench(&mut self, cx: &mut Context<Self>) {
        let remote = self.remote_host.is_some();
        self.tick_file_tabs(cx);
        let every = self.git_poll_every();
        // Nobody sees git status in a background window; activating it pokes the tick.
        if self.window_active && (!remote || (self.shown && self.bench.open)) && self.bench.last_poll.is_none_or(|t| t.elapsed() >= every) {
            self.poll_git(cx);
        }
        if self.bench.notice.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_secs(5)) {
            self.bench.notice = None;
            cx.notify();
        }
        // Files showing with no list (the folder changed under it, or a
        // conversation reopened at launch): read it.
        if self.bench.open && self.bench.tab == Some(Tab::Files) && self.bench.tree.is_none() && !self.bench.tree_requested {
            self.load_tree(cx);
            cx.notify();
        }
        if self.next_file_tree_check().is_some_and(|due| due <= Instant::now()) {
            self.read_file_tree(self.bench.tree_dirs.clone(), cx);
        }
        if remote {
            self.follow_remote_file(cx);
            return;
        }
        // Pick up edits made on disk (by the agent, say) while there are none here.
        let due = self.bench.last_disk_check.is_none_or(|t| t.elapsed() > Duration::from_millis(1500));
        if let (true, true, Some(v)) = (due, self.window_active, &self.bench.file.viewing) {
            self.bench.last_disk_check = Some(Instant::now());
            let path = self.workspace.join(&v.path);
            let now = mtime(&path);
            if now != self.bench.file.mtime && v.note.is_none() && !self.bench.file.dirty() {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    let mut at = self.bench.file.code.cursor().min(text.len());
                    while !text.is_char_boundary(at) {
                        at -= 1;
                    }
                    self.bench.file.code.set_text(&text);
                    self.bench.file.code.move_to(at);
                    self.bench.file.saved = text;
                    self.bench.file.save_conflict = false;
                    self.bench.file.mtime = now;
                    cx.notify();
                }
            }
        }
    }

    /// How soon `tick_workbench` has something to do (a git poll, an
    /// auto-save, a notice to clear), so the tick can sleep until then.
    pub fn workbench_next_poll(&self) -> Duration {
        let mut next = Duration::MAX;
        let mut at = |due: Option<Instant>| {
            if let Some(due) = due {
                next = next.min(due.saturating_duration_since(Instant::now()));
            }
        };
        for file in self.bench.files() {
            if file.remote_save.is_some() {
                at(Some(Instant::now() + Duration::from_millis(100)));
            }
            at(file.save_due);
        }
        at(self.bench.notice.as_ref().map(|(_, t)| *t + Duration::from_secs(5)));
        let remote = self.remote_host.is_some();
        if self.window_active && (!remote || (self.shown && self.bench.open)) && !self.bench.polling {
            at(Some(self.bench.last_poll.map_or_else(Instant::now, |t| t + self.git_poll_every())));
        }
        if self.window_active && self.bench.file.viewing.is_some() && (!remote || self.shown) {
            let every = if remote { REMOTE_FOLLOW_EVERY } else { Duration::from_millis(1500) };
            at(Some(self.bench.last_disk_check.map_or_else(Instant::now, |t| t + every)));
        }
        at(self.next_file_tree_check());
        next
    }

    /// How often git status is read: quickly for an open local panel,
    /// less often over SSH, and rarely while the host isn't answering.
    fn git_poll_every(&self) -> Duration {
        let remote = self.remote_host.is_some();
        if remote && self.bench.offline.is_some() {
            Duration::from_secs(20)
        } else if self.bench.open && !remote {
            Duration::from_millis(2000)
        } else {
            Duration::from_millis(8000)
        }
    }

    /// Reloads the open remote file when it changed on the host (the agent
    /// edited it, say) and there are no edits here, as local files do.
    /// Compares checksums so an unchanged file isn't downloaded again.
    fn follow_remote_file(&mut self, cx: &mut Context<Self>) {
        let b = &self.bench;
        let Some(v) = &b.file.viewing else { return };
        let due = b.last_disk_check.is_none_or(|t| t.elapsed() >= REMOTE_FOLLOW_EVERY);
        if !due || !self.window_active || !self.shown || b.following || b.offline.is_some()
            || v.note.is_some() || b.file.dirty() || b.file.remote_save.is_some() || b.file.save_conflict
        {
            return;
        }
        let (path, id) = (v.path.clone(), b.file.id);
        let have = posix_cksum(b.file.saved.as_bytes());
        self.bench.last_disk_check = Some(Instant::now());
        self.bench.following = true;
        let dir = Directory::from_view(self);
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let rel = path.clone();
            let fresh = cx.background_executor().spawn(async move {
                if dir.remote_checksum(&rel)? == have {
                    return Ok(None);
                }
                dir.read_file(&rel).map(Some)
            }).await;
            let _ = this.update(cx, |this, cx| {
                this.bench.following = false;
                this.bench.last_disk_check = Some(Instant::now());
                let Ok(Some(bytes)) = fresh else { return };
                if Directory::from_view(this) != source || bytes.len() > EDIT_MAX_BYTES || bytes.iter().take(8000).any(|&x| x == 0) {
                    return;
                }
                let Ok(text) = String::from_utf8(bytes) else { return };
                let file = &mut this.bench.file;
                if file.id != id || file.path() != Some(path.as_str()) || file.dirty() || file.remote_save.is_some() || text == file.saved {
                    return;
                }
                let mut at = file.code.cursor().min(text.len());
                while !text.is_char_boundary(at) {
                    at -= 1;
                }
                file.code.set_text(&text);
                file.code.move_to(at);
                file.saved = text;
                file.save_conflict = false;
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn poll_git(&mut self, cx: &mut Context<Self>) {
        if self.bench.polling {
            return;
        }
        self.bench.polling = true;
        self.bench.last_poll = Some(Instant::now());
        let dir = Directory::from_view(self);
        let look_worktree = self.bench.linked_worktree.is_none() && self.remote_host.is_none();
        // Outside git, a remote Files tree has nothing else to say it changed.
        let fingerprint = self.remote_host.is_some() && self.bench.open && self.bench.tab() == Tab::Files;
        let collapsed = self.bench.collapsed.clone();
        let mut expanded: HashSet<String> = self.bench.expanded.clone();
        if let Some(Doc::Diff { change, .. }) = &self.bench.doc {
            expanded.insert(change.key());
        }
        cx.spawn(async move |this, cx| {
            let source = dir.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let status = read_status(&dir)?;
                    let all_rows = change_rows(&status, &HashSet::new());
                    let rows = visible_change_rows(&all_rows, &collapsed);
                    let count = status.changes.iter().map(|c| c.path.as_str()).collect::<HashSet<_>>().len();
                    let fingerprint = (fingerprint && !status.repo).then(|| dir.remote_tree_fingerprint().ok()).flatten();
                    let diffs: HashMap<String, Vec<DiffLine>> = status
                        .changes
                        .iter()
                        .filter(|c| expanded.contains(&c.key()))
                        .map(|c| (c.key(), read_diff(&dir, c)))
                        .collect();
                    let linked = look_worktree.then(|| {
                        let here = dir.path.canonicalize().unwrap_or_else(|_| dir.path.clone());
                        crate::shell::project_of(&here) != here
                    });
                    Ok::<_, String>((status, diffs, linked, fingerprint, rows, all_rows, count, collapsed))
                })
                .await;
            this.update(cx, |this, cx| {
                if Directory::from_view(this) != source { return; }
                let b = &mut this.bench;
                b.polling = false;
                b.last_poll = Some(Instant::now());
                let (status, diffs, linked, fingerprint, rows, all_rows, count, collapsed) = match result {
                    Ok(data) => data,
                    Err(error) => {
                        let lost = crate::remote::unreachable(&error) || crate::remote::needs_login(&error);
                        // Say it once; the next poll that gets through says it's back.
                        if !lost || b.offline.is_none() {
                            this.set_notice(error.clone());
                        }
                        if lost {
                            this.bench.offline = Some(error);
                        }
                        cx.notify();
                        return;
                    }
                };
                if b.offline.take().is_some() {
                    this.set_notice("Connected to the remote host again");
                }
                let b = &mut this.bench;
                let mut tree_changed = this.remote_host.is_some() && b.status.changes.iter().map(|c| &c.path)
                    .ne(status.changes.iter().map(|c| &c.path));
                if let Some(fingerprint) = fingerprint {
                    tree_changed |= b.tree_fingerprint.as_ref().is_some_and(|old| *old != fingerprint);
                    b.tree_fingerprint = Some(fingerprint);
                }
                b.repo = Some(status.repo);
                b.change_rows = Arc::new(if b.collapsed == collapsed { rows } else { visible_change_rows(&all_rows, &b.collapsed) });
                b.all_change_rows = all_rows;
                b.change_count = count;
                b.status = status;
                if linked.is_some() {
                    b.linked_worktree = linked;
                }
                if !b.expanded.is_empty() || !b.diffs.is_empty() {
                    let live: HashSet<String> = b.status.changes.iter().map(Change::key).collect();
                    b.expanded.retain(|k| live.contains(k));
                    // Keep diffs opened while this poll ran; refresh the rest.
                    b.diffs.retain(|k, _| live.contains(k));
                }
                if let Some(Doc::Diff { change, lines }) = &mut b.doc {
                    if let Some(fresh) = diffs.get(&change.key()) {
                        *lines = fresh.clone();
                    }
                    if let Some(c) = b.status.changes.iter().find(|c| c.key() == change.key()) {
                        *change = c.clone();
                    }
                }
                b.diffs.extend(diffs);
                if tree_changed {
                    if b.open && b.tab() == Tab::Files {
                        this.load_tree(cx);
                    } else {
                        b.tree = None;
                        this.invalidate_file_tree();
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Run a git action off the main thread, then refresh.
    pub(super) fn git_action(&mut self, cx: &mut Context<Self>, work: impl FnOnce(&Directory) -> Result<String, String> + Send + 'static) {
        self.git_action_with_reply(cx, work, None);
    }

    pub(super) fn git_action_with_reply(
        &mut self, cx: &mut Context<Self>,
        work: impl FnOnce(&Directory) -> Result<String, String> + Send + 'static,
        reply: Option<mpsc::Sender<Result<serde_json::Value, String>>>,
    ) {
        if self.bench.busy {
            if let Some(reply) = reply {
                let _ = reply.send(Err("A Git operation is already in progress.".into()));
            }
            return;
        }
        self.bench.busy = true;
        self.bench.confirm = None;
        self.bench.commit_menu = false;
        let dir = Directory::from_view(self);
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work(&dir) }).await;
            let response = reply.map(|reply| {
                let value = result.clone().map(|text| serde_json::json!({"text": text}));
                (reply, value)
            });
            this.update(cx, |this, cx| {
                this.bench.busy = false;
                match result {
                    Ok(msg) if !msg.is_empty() => this.set_notice(msg),
                    Ok(_) => {}
                    Err(e) => {
                        let last = e.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or(&e).to_string();
                        this.set_notice(last)
                    }
                }
                this.bench.last_poll = None;
                this.bench.tree = None;
                this.invalidate_file_tree();
                if this.bench.tab() == Tab::Files {
                    this.load_tree(cx);
                }
                cx.notify();
            })
            .ok();
            if let Some((reply, value)) = response {
                let _ = reply.send(value);
            }
        })
        .detach();
    }

    /// Commit what's staged, or everything when nothing is; optionally push.
    /// With nothing to commit, the button pushes instead.
    pub fn commit_changes(&mut self, and_push: bool, cx: &mut Context<Self>) {
        let s = &self.bench.status;
        if s.changes.is_empty() && !s.has_remote && s.has_commits {
            self.open_publish();
            return;
        }
        if s.changes.is_empty() {
            if and_push || s.ahead > 0 || (!s.upstream && s.has_remote && s.has_commits) {
                self.git_action(cx, push);
            }
            return;
        }
        let staged: Vec<&Change> = s.changes.iter().filter(|c| c.staged).collect();
        let all = staged.is_empty();
        let included: Vec<&Change> = if all { s.changes.iter().collect() } else { staged };
        let typed = self.bench.message.text.trim().to_string();
        let message = if typed.is_empty() { auto_message(&included) } else { typed };
        self.bench.message.set_text("");
        self.bench.editing_message = false;
        self.git_action(cx, move |dir| {
            let sha = commit(dir, &message, all)?;
            if and_push {
                push(dir).map(|p| format!("Committed {sha} · {p}"))
            } else {
                Ok(format!("Committed {sha}"))
            }
        });
    }

    /// Show a change's diff in the main pane.
    pub(crate) fn open_diff(&mut self, c: &Change, cx: &mut Context<Self>) {
        if !self.pane_kind.is_editor() {
            cx.emit(crate::shell::ShellEvent::OpenPane(crate::chat::PaneKind::Diff(c.clone())));
            return;
        }
        if self.bench.file_busy {
            return;
        }
        self.save_on_tab_switch();
        self.bench.file_request += 1;
        let lines = if self.remote_host.is_some() {
            self.bench.diffs.get(&c.key()).cloned().unwrap_or_default()
        } else {
            read_diff(&Directory::from_view(self), c)
        };
        self.bench.blur();
        self.bench.find_open = false;
        self.bench.diff_scroll = Default::default();
        self.bench.doc = Some(Doc::Diff { change: c.clone(), lines });
        self.load_diff_images(c, cx);
        if self.remote_host.is_some() {
            self.bench.last_poll = None;
            self.poll_git(cx);
        }
    }

    /// For an image, read both sides so the diff can show them.
    fn load_diff_images(&mut self, c: &Change, cx: &mut Context<Self>) {
        self.bench.diff_images = None;
        let Some(MediaKind::Image(format)) = media_kind_for(&c.path) else { return };
        let dir = Directory::from_view(self);
        let (change, key) = (c.clone(), c.key());
        cx.spawn(async move |this, cx| {
            let (old, new) = cx.background_executor().spawn(async move { read_diff_images(&dir, &change) }).await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(&this.bench.doc, Some(Doc::Diff { change, .. }) if change.key() == key) {
                    return;
                }
                let side = |bytes: Option<Vec<u8>>| {
                    bytes.filter(|b| !b.is_empty() && b.len() <= MEDIA_PREVIEW_MAX_BYTES).map(|b| {
                        let size = image::ImageReader::new(std::io::Cursor::new(&b))
                            .with_guessed_format()
                            .ok()
                            .and_then(|r| r.into_dimensions().ok())
                            .map(|(w, h)| (w as f32, h as f32));
                        DiffImage { bytes: b.len(), size, image: Arc::new(gpui::Image::from_bytes(format, b)) }
                    })
                };
                this.bench.diff_images = Some(DiffImages { key, old: side(old), new: side(new) });
                cx.notify();
            });
        }).detach();
    }

    /// Close the diff or active file.
    pub fn close_doc(&mut self) {
        if let Some(t) = self.active_tool_tab() {
            self.close_tool(t);
            return;
        }
        if self.bench.file_busy {
            return;
        }
        if matches!(self.bench.doc, Some(Doc::File)) {
            self.close_file_tab(self.bench.file.id);
            return;
        }
        self.bench.file_request += 1;
        self.bench.doc = None;
        self.bench.blur();
        self.bench.find_open = false;
        let id = self.bench.files().next().map(|file| file.id);
        if self.bench.file.viewing.is_some() {
            self.focus_file_tab(self.bench.file.id);
        } else if let Some(id) = id {
            self.focus_file_tab(id);
        }
    }
}
