//! Keyboard actions wired onto the prompt box.

use super::*;

impl Gx {
    /// Wire the prompt box's keyboard actions onto the root element.
    pub(crate) fn with_actions(&self, root: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        macro_rules! edit {
            ($root:expr, $action:ty, |$this:ident| $body:expr) => {
                $root.on_action(cx.listener(|$this, _: &$action, _, cx| {
                    $body;
                    $this.edited();
                    cx.notify();
                }))
            };
        }
        macro_rules! nav {
            ($root:expr, $action:ty, |$this:ident| $body:expr) => {
                $root.on_action(cx.listener(|$this, _: &$action, _, cx| {
                    $body;
                    $this.touch_caret();
                    cx.notify();
                }))
            };
        }
        let root = edit!(root, Newline, |this| {
            if this.bench.editing_find {
                this.find_step(false)
            } else if this.bench.editing_repo {
            } else {
                this.ed().insert("\n")
            }
        });
        let root = edit!(root, Backspace, |this| {
            let chip = if this.palette.is_none() && !this.side_input() { this.chip_before_caret() } else { None };
            if let Some(r) = chip {
                this.editor.select_range(r);
                this.editor.insert("");
            } else if this.bench.editing_code && this.bench.field_ref().is_none() && this.palette.is_none() && this.code_backspace_pair() {
            } else if this.palette.is_none() && !this.side_input() && this.editor.cursor() == 0 && this.editor.selected_text().is_none() && !this.attachments.is_empty() {
                this.attachments.pop();
            } else {
                this.ed().backspace(Unit::Char)
            }
        });
        let root = edit!(root, BackspaceWord, |this| this.ed().backspace(Unit::Word));
        let root = edit!(root, BackspaceLine, |this| this.ed().backspace(Unit::Line));
        let root = edit!(root, Delete, |this| this.ed().delete(Unit::Char));
        let root = edit!(root, DeleteWord, |this| this.ed().delete(Unit::Word));
        let root = edit!(root, DeleteLine, |this| this.ed().delete(Unit::Line));
        let root = edit!(root, Undo, |this| this.ed().undo());
        let root = edit!(root, Space, |this| this.ed().insert(" "));
        let root = edit!(root, Redo, |this| this.ed().redo());
        let root = nav!(root, Left, |this| this.ed().left(false));
        let root = nav!(root, Right, |this| this.ed().right(false));
        let root = nav!(root, SelectLeft, |this| this.ed().left(true));
        let root = nav!(root, SelectRight, |this| this.ed().right(true));
        let root = nav!(root, WordLeft, |this| this.ed().word_left(false));
        let root = nav!(root, WordRight, |this| this.ed().word_right(false));
        let root = nav!(root, SelectWordLeft, |this| this.ed().word_left(true));
        let root = nav!(root, SelectWordRight, |this| this.ed().word_right(true));
        let root = nav!(root, LineStart, |this| this.ed().line_start(false));
        let root = nav!(root, LineEnd, |this| this.ed().line_end(false));
        let root = nav!(root, SelectLineStart, |this| this.ed().line_start(true));
        let root = nav!(root, SelectLineEnd, |this| this.ed().line_end(true));
        let root = nav!(root, DocStart, |this| this.ed().doc_start(false));
        let root = nav!(root, DocEnd, |this| this.ed().doc_end(false));
        let root = nav!(root, SelectDocStart, |this| this.ed().doc_start(true));
        let root = nav!(root, SelectDocEnd, |this| this.ed().doc_end(true));
        let root = nav!(root, SelectUp, |this| this.ed().vertical(false, true));
        let root = nav!(root, SelectDown, |this| this.ed().vertical(true, true));
        let root = nav!(root, SelectAll, |this| this.ed().select_all());
        let root = root.on_action(cx.listener(|this, _: &Up, _, cx| {
            if this.palette.is_some() {
                this.move_palette(false);
            } else if this.bench.editing_code {
                this.bench.file.code.vertical(false, false);
                this.touch_caret();
            } else if this.side_input() {
                this.ed().doc_start(false);
            } else if !this.move_completion(false) {
                if this.history_pos.is_some() || !this.editor.vertical(false, false) {
                    this.history_up();
                }
                this.touch_caret();
            }
            cx.notify();
        }));
        let root = root.on_action(cx.listener(|this, _: &Down, _, cx| {
            if this.palette.is_some() {
                this.move_palette(true);
            } else if this.bench.editing_code {
                this.bench.file.code.vertical(true, false);
                this.touch_caret();
            } else if this.side_input() {
                this.ed().doc_end(false);
            } else if !this.move_completion(true) {
                if this.history_pos.is_some() && this.editor.on_last_line() {
                    this.history_down();
                } else {
                    this.editor.vertical(true, false);
                }
                this.touch_caret();
            }
            cx.notify();
        }));
        root.on_action(cx.listener(|this, _: &Submit, window, cx| {
            if this.palette.is_some() {
                this.run_palette(None, window, cx);
                cx.notify();
                return;
            }
            // Its filter has nothing to submit, and the prompt behind it mustn't be sent.
            if this.cookie_import_shown() || this.pair_phone_shown() {
                return;
            }
            if this.settings && this.picker.editing_hex {
                this.apply_hex();
                cx.notify();
                return;
            }
            if this.bench.editing_message {
                this.commit_changes(false, cx);
                cx.notify();
                return;
            }
            if this.bench.editing_find {
                this.find_step(true);
                cx.notify();
                return;
            }
            if this.bench.editing_replace {
                this.replace_one();
                cx.notify();
                return;
            }
            if this.bench.editing_repo {
                this.publish_repo(cx);
                cx.notify();
                return;
            }
            if this.bench.editing_code {
                this.code_newline();
                this.edited();
                cx.notify();
                return;
            }
            if this.browser.editing_address {
                let text = this.browser.address.text.clone();
                this.browser.go(&text);
                cx.notify();
                return;
            }
            // Enter picks the highlighted suggestion, unless it's already typed out.
            let typed_out = this.completion.as_ref().is_some_and(|c| {
                c.choices.get(c.selected).is_some_and(|ch| this.editor.text.get(c.range.clone()) == Some(ch.insert.trim()))
            });
            if typed_out {
                this.completion = None;
            }
            if !this.accept_completion(None, cx) {
                this.submit(cx);
                this.touch_caret();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &Complete, _, cx| {
            if this.bench.editing_code && this.palette.is_none() {
                this.code_indent();
                this.edited();
            } else {
                this.accept_completion(None, cx);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleComment, _, cx| this.run_code(workbench::CodeCmd::Comment, cx)))
        .on_action(cx.listener(|this, _: &ToggleBlockComment, _, cx| this.run_code(workbench::CodeCmd::BlockComment, cx)))
        .on_action(cx.listener(|this, _: &IndentLines, _, cx| {
            if this.bench.editing_code {
                this.code_indent();
                this.edited();
                cx.notify();
            }
        }))
        .on_action(cx.listener(|this, _: &OutdentLines, _, cx| this.run_code(workbench::CodeCmd::Outdent, cx)))
        .on_action(cx.listener(|this, _: &MoveLineUp, _, cx| this.run_code(workbench::CodeCmd::MoveUp, cx)))
        .on_action(cx.listener(|this, _: &MoveLineDown, _, cx| this.run_code(workbench::CodeCmd::MoveDown, cx)))
        .on_action(cx.listener(|this, _: &CopyLineUp, _, cx| this.run_code(workbench::CodeCmd::CopyUp, cx)))
        .on_action(cx.listener(|this, _: &CopyLineDown, _, cx| this.run_code(workbench::CodeCmd::CopyDown, cx)))
        .on_action(cx.listener(|this, _: &DeleteLines, _, cx| this.run_code(workbench::CodeCmd::DeleteLines, cx)))
        .on_action(cx.listener(|this, _: &InsertLineBelow, _, cx| this.run_code(workbench::CodeCmd::LineBelow, cx)))
        .on_action(cx.listener(|this, _: &InsertLineAbove, _, cx| this.run_code(workbench::CodeCmd::LineAbove, cx)))
        .on_action(cx.listener(|this, _: &SelectLine, _, cx| this.run_code(workbench::CodeCmd::SelectLine, cx)))
        .on_action(cx.listener(|this, _: &SelectNextOccurrence, _, cx| this.run_code(workbench::CodeCmd::NextOccurrence, cx)))
        .on_action(cx.listener(|this, _: &FindNext, _, cx| {
            if !this.bench.find_open {
                this.open_find(false);
                this.bench.blur();
                this.bench.editing_code = true;
            }
            this.find_step(true);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &FindPrevious, _, cx| {
            if !this.bench.find_open {
                this.open_find(false);
                this.bench.blur();
                this.bench.editing_code = true;
            }
            this.find_step(false);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &NewWindow, _, cx| {
            let ws = if this.remote_host.is_some() {
                load_state("workspace").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
            } else {
                this.workspace.clone()
            };
            cx.defer(move |cx| { open_main_window(ws, false, cx); });
        }))
        .on_action(cx.listener(|this, _: &OpenShortcuts, _, cx| {
            this.open_shortcuts();
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &ToggleSwitcher, _, cx| cx.emit(shell::ShellEvent::ToggleSwitcher)))
        .on_action(cx.listener(|_, _: &ToggleInbox, _, cx| cx.emit(shell::ShellEvent::ToggleInbox)))
        .on_action(cx.listener(|_, _: &NextWorkspace, _, cx| cx.emit(shell::ShellEvent::CycleWorkspace { back: false })))
        .on_action(cx.listener(|_, _: &PreviousWorkspace, _, cx| cx.emit(shell::ShellEvent::CycleWorkspace { back: true })))
        .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
            if this.chat_only { cx.emit(shell::ShellEvent::Split(shell::Axis::Row)); }
            else { this.split_workspace_pane(this.chat_focus, shell::Axis::Row, window, cx); }
        }))
        .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
            if this.chat_only { cx.emit(shell::ShellEvent::Split(shell::Axis::Column)); }
            else { this.split_workspace_pane(this.chat_focus, shell::Axis::Column, window, cx); }
        }))
        .on_action(cx.listener(|this, _: &TogglePaneZoom, _, cx| {
            if this.chat_only {
                cx.emit(shell::ShellEvent::ToggleZoom)
            } else if this.chat_tree.contains(this.chat_focus) {
                this.expanded_chat = if this.expanded_chat == Some(this.chat_focus) { None } else { Some(this.chat_focus) };
                cx.notify();
            }
        }))
        .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
            if this.chat_only {
                cx.emit(shell::ShellEvent::ClosePane)
            } else {
                this.close_chat(this.chat_focus, window, cx);
            }
        }))
        .on_action(cx.listener(|this, _: &RunApp, _, cx| {
            this.run_shortcut(cx);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &Find, _, cx| {
            this.open_find(false);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &FindReplace, _, cx| {
            this.open_find(true);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &SearchWorkspace, window, cx| {
            this.open_code_search(window, cx);
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &SaveFile, _, cx| {
            this.save_file();
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &CycleMode, _, cx| {
            this.cycle_mode();
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &Escape, _, cx| {
            if this.settings && this.picker.editing_hex && !this.cookie_import_shown() {
                this.picker.editing_hex = false;
            } else if std::mem::take(&mut this.shortcuts) {
                this.recording = None;
            } else if this.palette.take().is_some() || std::mem::take(&mut this.settings) || this.dismiss_file_menu() {
            } else if this.bench.editing_message {
                this.bench.editing_message = false;
            } else if this.bench.editing_find || this.bench.editing_replace {
                this.close_find();
            } else if this.bench.editing_repo {
                this.cancel_publish();
            } else if this.bench.editing_code {
                if this.bench.file.code.selected_text().is_some() {
                    let c = this.bench.file.code.cursor();
                    this.bench.file.code.move_to(c);
                } else {
                    this.bench.editing_code = false;
                }
            } else if this.browser.editing_address {
                this.browser.editing_address = false;
                let url = this.browser.tab.url.clone();
                this.browser.address.set_text(&url);
            } else if this.completion.take().is_none() {
                this.escape();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &NewConversation, _, cx| {
            if this.busy() {
                this.show_flash(this.wait_message());
            } else {
                this.start_new_conversation();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &OpenFolder, _, cx| {
            this.choose_folder(cx);
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &NewBlankWorkspace, _, cx| {
            cx.emit(shell::ShellEvent::NewBlankWorkspace);
        }))
        .on_action(cx.listener(|this, _: &Copy, _, cx| {
            if this.bench.editing_code && this.bench.field_ref().is_none() && this.palette.is_none() {
                if let Some(line) = this.code_line_clip(false) {
                    cx.write_to_clipboard(ClipboardItem::new_string(line));
                    return;
                }
            }
            if let Some(text) = this.ed().selected_text() {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
            } else if this.palette.is_none() && !this.side_input() {
                this.copy_selection(cx);
            }
        }))
        .on_action(cx.listener(|this, _: &Cut, _, cx| {
            if this.bench.editing_code && this.bench.field_ref().is_none() && this.palette.is_none() {
                if let Some(line) = this.code_line_clip(true) {
                    cx.write_to_clipboard(ClipboardItem::new_string(line));
                    this.edited();
                    cx.notify();
                    return;
                }
            }
            if let Some(text) = this.ed().cut() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                this.edited();
                cx.notify();
            }
        }))
        .on_action(cx.listener(|this, _: &Paste, _, cx| {
            if this.bench.editing_code && this.palette.is_none() {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    this.bench.file.code.insert(&t);
                }
            } else if this.palette.is_some() || this.side_input() {
                if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    this.ed().insert(&t.replace('\n', " "));
                }
            } else {
                this.paste(cx);
            }
            this.edited();
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &CharacterPalette, window, _| window.show_character_palette()))
        .on_action(cx.listener(|this, _: &CloseWindow, window, cx| {
            if this.palette.take().is_none() && !std::mem::take(&mut this.settings) {
                window.remove_window();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &Minimize, window, _| window.minimize_window()))
        .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.set_zoom(theme::step_zoom(this.zoom, true), cx)))
        .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.set_zoom(theme::step_zoom(this.zoom, false), cx)))
        .on_action(cx.listener(|this, _: &ZoomReset, _, cx| this.set_zoom(1.0, cx)))
        .on_action(cx.listener(|this, _: &TogglePalette, window, cx| {
            if this.palette.is_some() {
                this.palette = None;
            } else {
                window.focus(&this.focus);
                this.open_search_palette(cx);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &OpenExtensions, _, cx| {
            if this.extensions_shown() {
                this.settings = false;
            } else {
                this.open_extensions(cx);
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
            if this.settings && !this.exts.open {
                this.settings = false;
            } else {
                this.open_settings();
            }
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ExportConversation, _, cx| this.export(cx)))
        .on_action(cx.listener(|this, _: &CycleAppearance, _, cx| this.set_appearance(this.appearance.next(), cx)))
        .on_action(cx.listener(|this, _: &ToggleTopbarIcons, _, cx| {
            this.set_topbar_icons_auto_hide(!crate::app_state::topbar_icons_auto_hide(), cx)
        }))
        .on_action(cx.listener(|_, _: &ToggleBrowser, _, cx| {
            cx.emit(shell::ShellEvent::TogglePane(PaneKind::Browser));
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &ToggleChanges, _, cx| {
            cx.emit(shell::ShellEvent::TogglePane(PaneKind::Changes));
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &ToggleTerminal, _, cx| {
            cx.emit(shell::ShellEvent::TogglePane(PaneKind::Terminal));
            cx.notify();
        }))
        .on_action(cx.listener(|_, _: &ToggleFiles, _, cx| {
            cx.emit(shell::ShellEvent::TogglePane(PaneKind::Files));
            cx.notify();
        }))
        .on_action(cx.listener(|this, _: &ToggleHistory, _, cx| {
            cx.emit(shell::ShellEvent::CloseInbox);
            this.toggle_sidebar();
            cx.notify();
        }))
    }
}
