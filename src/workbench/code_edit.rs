//! Editing commands for the code editor: newlines, indents, pairs and the mouse.

use super::*;

impl Gx {
    /// Enter in the code editor: a new line keeping the current indent.
    pub fn code_newline(&mut self) {
        let e = &mut self.bench.file.code;
        let at = e.cursor();
        let start = e.text[..at].rfind('\n').map_or(0, |i| i + 1);
        let indent: String = e.text[start..at].chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        e.insert(&format!("\n{indent}"));
    }

    /// The file's own indent unit: a tab, or four spaces (two if it uses two).
    pub(super) fn indent_unit(&self) -> &'static str {
        match self.editor_settings.indentation {
            Indentation::TwoSpaces => return "  ",
            Indentation::FourSpaces => return "    ",
            Indentation::Tabs => return "\t",
            Indentation::Detect => {}
        }
        let text = &self.bench.file.code.text;
        let tabs = text.lines().take(400).filter(|l| l.starts_with('\t')).count();
        let spaces: Vec<usize> = text
            .lines()
            .take(400)
            .map(|l| l.len() - l.trim_start_matches(' ').len())
            .filter(|n| *n > 0)
            .collect();
        if tabs > spaces.len() {
            "\t"
        } else if spaces.iter().min() == Some(&2) {
            "  "
        } else {
            "    "
        }
    }

    /// Tab: indent the lines when the selection spans several, else insert an indent.
    pub fn code_indent(&mut self) {
        let unit = self.indent_unit();
        let (a, b) = self.bench.file.code.selection_range();
        if self.bench.file.code.text[a..b].contains('\n') {
            self.code_cmd(CodeCmd::Indent);
        } else {
            self.bench.file.code.insert(unit);
        }
    }

    /// Run one of the editor's VS Code-style commands on the open file.
    pub fn code_cmd(&mut self, cmd: CodeCmd) {
        use crate::code_keys as k;
        let path = self.bench.file.viewing.as_ref().map(|v| v.path.clone()).unwrap_or_default();
        let unit = self.indent_unit();
        let e = &mut self.bench.file.code;
        let text = e.text.clone();
        let (a, b) = e.selection_range();
        let sel = a..b;
        let edit = match cmd {
            CodeCmd::Comment | CodeCmd::BlockComment => {
                Some(k::comment_file(&text, sel, &path, matches!(cmd, CodeCmd::BlockComment)))
            }
            CodeCmd::Indent => Some(k::indent(&text, sel, unit)),
            CodeCmd::Outdent => Some(k::outdent(&text, sel, unit)),
            CodeCmd::MoveUp => k::move_lines(&text, sel, true),
            CodeCmd::MoveDown => k::move_lines(&text, sel, false),
            CodeCmd::CopyUp => Some(k::copy_lines(&text, sel, true)),
            CodeCmd::CopyDown => Some(k::copy_lines(&text, sel, false)),
            CodeCmd::DeleteLines => Some(k::delete_lines(&text, sel)),
            CodeCmd::LineBelow => Some(k::insert_line(&text, sel, true)),
            CodeCmd::LineAbove => Some(k::insert_line(&text, sel, false)),
            CodeCmd::SelectLine => {
                e.select_range(k::select_line(&text, sel));
                None
            }
            CodeCmd::NextOccurrence => {
                if sel.is_empty() {
                    e.select_word_at(a);
                } else if let Some(r) = k::next_occurrence(&text, sel) {
                    e.select_range(r);
                }
                None
            }
        };
        if let Some((t, s)) = edit {
            if t != text || s != (a..b) {
                e.apply(t, s);
            }
        }
        e.reveal = true;
        self.touch_caret();
    }

    /// Typing one character in the code editor: close brackets and quotes,
    /// wrap a selection in them, or step over a closer that's already there.
    /// Returns false to let the character be typed normally.
    pub fn code_type(&mut self, c: char) -> bool {
        let e = &mut self.bench.file.code;
        if !self.editor_settings.auto_pairs || e.ime_marked().is_some() {
            return false;
        }
        let (a, b) = e.selection_range();
        let next = e.text[b..].chars().next();
        let prev = e.text[..a].chars().next_back();
        let is_closer = matches!(c, ')' | ']' | '}' | '"' | '\'' | '`');
        if a == b && is_closer && next == Some(c) {
            e.move_to(b + c.len_utf8());
            return true;
        }
        let Some(close) = crate::code_keys::closer(c) else { return false };
        let quote = close == c;
        if a != b {
            let inner = e.text[a..b].to_string();
            let mut t = e.text.clone();
            t.replace_range(a..b, &format!("{c}{inner}{close}"));
            let s = a + c.len_utf8()..a + c.len_utf8() + inner.len();
            e.apply(t, s);
            return true;
        }
        let free_after = next.is_none_or(|n| n.is_whitespace() || matches!(n, ')' | ']' | '}' | ',' | ';' | ':'));
        let word_before = prev.is_some_and(|p| p.is_alphanumeric() || p == '_' || (quote && p == c));
        if !free_after || (quote && word_before) {
            return false;
        }
        e.insert(&format!("{c}{close}"));
        e.move_to(a + c.len_utf8());
        true
    }

    /// Backspace between a just-typed pair like () removes both.
    pub fn code_backspace_pair(&mut self) -> bool {
        if !self.editor_settings.auto_pairs {
            return false;
        }
        let e = &mut self.bench.file.code;
        let (a, b) = e.selection_range();
        if a != b || a == 0 {
            return false;
        }
        let prev = e.text[..a].chars().next_back();
        let next = e.text[a..].chars().next();
        match (prev.and_then(crate::code_keys::closer), next) {
            (Some(close), Some(n)) if close == n => {
                let p = prev.unwrap().len_utf8();
                e.select_range(a - p..a + n.len_utf8());
                e.insert("");
                true
            }
            _ => false,
        }
    }

    /// ⌘C / ⌘X with nothing selected take the whole line, as in VS Code.
    pub fn code_line_clip(&mut self, cut: bool) -> Option<String> {
        let e = &mut self.bench.file.code;
        let (a, b) = e.selection_range();
        if a != b {
            return None;
        }
        let (line, range) = crate::code_keys::line_text(&e.text, a..b);
        if cut {
            let (t, s) = crate::code_keys::delete_lines(&e.text, range.start..range.start);
            e.apply(t, s);
        }
        Some(line)
    }

    pub(super) fn on_code_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if self.bench.file_busy {
            return;
        }
        window.focus(&self.focus);
        self.browser.editing_address = false;
        self.bench.blur();
        self.bench.editing_code = true;
        let e = &mut self.bench.file.code;
        let ix = e.index_for_mouse(ev.position);
        match ev.click_count {
            2 => e.select_word_at(ix),
            n if n >= 3 => {
                let start = e.text[..ix].rfind('\n').map_or(0, |i| i + 1);
                let end = e.text[ix..].find('\n').map_or(e.text.len(), |i| ix + i + 1);
                e.select_range(start..end);
            }
            _ => e.move_to_point(ev.position, ev.modifiers.shift),
        }
        e.selecting = true;
        self.caret_on = true;
        self.caret_since = Instant::now();
        cx.stop_propagation();
        cx.notify();
    }
}
