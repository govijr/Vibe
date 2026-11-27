//! VS Code-style editing commands for the file editor: comments, indenting,
//! moving and copying lines, and so on.
//!
//! Each takes the text and the selection and returns the new text and
//! selection, so they're easy to test and undo as one step.

use std::ops::Range;

pub type Edit = (String, Range<usize>);

/// How a language writes comments.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Comment {
    Line(&'static str),
    Block(&'static str, &'static str),
}

pub fn comment_style(path: &str) -> Comment {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_lowercase();
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match (name.as_str(), ext) {
        ("dockerfile" | "makefile" | "gemfile" | "rakefile" | ".gitignore" | ".env", _) => Comment::Line("#"),
        (_, "py" | "pyi" | "sh" | "bash" | "zsh" | "fish" | "rb" | "yml" | "yaml" | "toml" | "r" | "pl" | "ex" | "exs" | "nim"
        | "jl" | "conf" | "ini" | "env" | "gitignore" | "dockerignore" | "cmake" | "tf" | "graphql" | "gql" | "ps1" | "mk") => {
            Comment::Line("#")
        }
        (_, "sql" | "lua" | "hs" | "elm") => Comment::Line("--"),
        (_, "lisp" | "clj" | "cljs" | "el" | "scm") => Comment::Line(";"),
        (_, "vim") => Comment::Line("\""),
        (_, "bat" | "cmd") => Comment::Line("REM"),
        (_, "erl" | "tex") => Comment::Line("%"),
        (_, "css") => Comment::Block("/*", "*/"),
        (_, "html" | "htm" | "xml" | "svg" | "md" | "markdown" | "vue" | "svelte" | "plist") => Comment::Block("<!--", "-->"),
        (_, "ml" | "mli") => Comment::Block("(*", "*)"),
        _ => Comment::Line("//"),
    }
}

/// Byte offsets where each line starts.
fn line_starts(text: &str) -> Vec<usize> {
    std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect()
}

fn line_of(starts: &[usize], off: usize) -> usize {
    starts.partition_point(|&s| s <= off).saturating_sub(1)
}

/// The first and last line the selection touches. A selection that ends at
/// the very start of a line doesn't include that line, as in VS Code.
fn line_span(text: &str, sel: &Range<usize>) -> (usize, usize) {
    let starts = line_starts(text);
    let a = line_of(&starts, sel.start);
    let mut b = line_of(&starts, sel.end);
    if b > a && starts[b] == sel.end {
        b -= 1;
    }
    (a, b)
}

/// Apply edits (position, bytes removed, inserted text), mapping the selection through them.
fn apply(text: &str, sel: &Range<usize>, mut edits: Vec<(usize, usize, String)>) -> Edit {
    edits.sort_by_key(|e| e.0);
    let map = |off: usize| -> usize {
        let mut delta: isize = 0;
        for (pos, del, ins) in &edits {
            if *del == 0 {
                if off >= *pos {
                    delta += ins.len() as isize;
                }
            } else if off >= pos + del {
                delta += ins.len() as isize - *del as isize;
            } else if off > *pos {
                // Inside a removed run: land where it was.
                return (*pos as isize + delta + ins.len() as isize) as usize;
            }
        }
        (off as isize + delta).max(0) as usize
    };
    let (s, e) = (map(sel.start), map(sel.end));
    let mut out = text.to_string();
    for (pos, del, ins) in edits.iter().rev() {
        out.replace_range(*pos..*pos + *del, ins);
    }
    let n = out.len();
    (out, s.min(n)..e.min(n).max(s.min(n)))
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// ⌘/ : comment or uncomment the selected lines.
pub fn toggle_comment(text: &str, sel: Range<usize>, style: Comment) -> Edit {
    let (a, b) = line_span(text, &sel);
    let lines: Vec<&str> = text.split('\n').collect();
    let starts = line_starts(text);
    match style {
        Comment::Line(tok) => {
            let filled: Vec<usize> = (a..=b).filter(|&i| !lines[i].trim().is_empty()).collect();
            if filled.is_empty() {
                return (text.to_string(), sel);
            }
            let all_commented = filled.iter().all(|&i| lines[i].trim_start().starts_with(tok));
            let mut edits = Vec::new();
            if all_commented {
                for &i in &filled {
                    let ind = indent_of(lines[i]).len();
                    let rest = &lines[i][ind + tok.len()..];
                    let del = tok.len() + usize::from(rest.starts_with(' '));
                    edits.push((starts[i] + ind, del, String::new()));
                }
            } else {
                let col = filled.iter().map(|&i| indent_of(lines[i]).len()).min().unwrap_or(0);
                for &i in &filled {
                    edits.push((starts[i] + col, 0, format!("{tok} ")));
                }
            }
            apply(text, &sel, edits)
        }
        Comment::Block(open, close) => {
            let first = starts[a] + indent_of(lines[a]).len();
            let last = starts[b] + lines[b].trim_end().len();
            if last <= first {
                return (text.to_string(), sel);
            }
            let body = &text[first..last];
            if body.starts_with(open) && body.ends_with(close) && body.len() >= open.len() + close.len() {
                let o = open.len() + usize::from(body[open.len()..].starts_with(' '));
                let c = close.len() + usize::from(body[..body.len() - close.len()].ends_with(' '));
                apply(text, &sel, vec![(first, o, String::new()), (last - c, c, String::new())])
            } else {
                apply(text, &sel, vec![(first, 0, format!("{open} ")), (last, 0, format!(" {close}"))])
            }
        }
    }
}

/// ⌘] / Tab over several lines: indent each non-empty line.
pub fn indent(text: &str, sel: Range<usize>, unit: &str) -> Edit {
    let (a, b) = line_span(text, &sel);
    let lines: Vec<&str> = text.split('\n').collect();
    let starts = line_starts(text);
    let edits = (a..=b).filter(|&i| !lines[i].is_empty()).map(|i| (starts[i], 0, unit.to_string())).collect();
    apply(text, &sel, edits)
}

/// ⌘[ / ⇧Tab: take one level of indent off each line.
pub fn outdent(text: &str, sel: Range<usize>, unit: &str) -> Edit {
    let (a, b) = line_span(text, &sel);
    let lines: Vec<&str> = text.split('\n').collect();
    let starts = line_starts(text);
    let width = unit.len().max(1);
    let mut edits = Vec::new();
    for i in a..=b {
        let line = lines[i];
        let del = if line.starts_with('\t') { 1 } else { line.bytes().take(width).take_while(|&c| c == b' ').count() };
        if del > 0 {
            edits.push((starts[i], del, String::new()));
        }
    }
    apply(text, &sel, edits)
}

/// ⌥↑ / ⌥↓: move the selected lines past the line above or below.
pub fn move_lines(text: &str, sel: Range<usize>, up: bool) -> Option<Edit> {
    let (a, b) = line_span(text, &sel);
    let mut lines: Vec<&str> = text.split('\n').collect();
    if (up && a == 0) || (!up && b + 1 >= lines.len()) {
        return None;
    }
    let shift = if up {
        let moved = lines.remove(a - 1);
        lines.insert(b, moved);
        -((moved.len() + 1) as isize)
    } else {
        let moved = lines.remove(b + 1);
        lines.insert(a, moved);
        (moved.len() + 1) as isize
    };
    let at = |o: usize| (o as isize + shift) as usize;
    Some((lines.join("\n"), at(sel.start)..at(sel.end)))
}

/// ⇧⌥↑ / ⇧⌥↓: duplicate the selected lines, keeping the selection on the
/// upper copy or moving it to the lower one.
pub fn copy_lines(text: &str, sel: Range<usize>, up: bool) -> Edit {
    let (a, b) = line_span(text, &sel);
    let lines: Vec<&str> = text.split('\n').collect();
    let block = lines[a..=b].join("\n");
    let mut out: Vec<&str> = lines[..=b].to_vec();
    out.push(&block);
    out.extend_from_slice(&lines[b + 1..]);
    let shift = if up { 0 } else { block.len() + 1 };
    (out.join("\n"), sel.start + shift..sel.end + shift)
}

/// ⇧⌘K: delete the selected lines.
pub fn delete_lines(text: &str, sel: Range<usize>) -> Edit {
    let (a, b) = line_span(text, &sel);
    let mut lines: Vec<&str> = text.split('\n').collect();
    let col = sel.start - line_starts(text)[a];
    if lines.len() == 1 {
        return (String::new(), 0..0);
    }
    lines.drain(a..=b);
    let out = lines.join("\n");
    let row = a.min(lines.len() - 1);
    let start = line_starts(&out)[row];
    let at = start + col.min(lines[row].len());
    let mut at = at.min(out.len());
    while !out.is_char_boundary(at) {
        at -= 1;
    }
    (out, at..at)
}

/// The whole lines the selection touches, with their line break, as text
/// for ⌘C / ⌘X with nothing selected.
pub fn line_text(text: &str, sel: Range<usize>) -> (String, Range<usize>) {
    let (a, b) = line_span(text, &sel);
    let starts = line_starts(text);
    let end = starts.get(b + 1).copied().unwrap_or(text.len());
    let mut s = text[starts[a]..end].to_string();
    if !s.ends_with('\n') {
        s.push('\n');
    }
    (s, starts[a]..end)
}

/// ⌘↩ / ⇧⌘↩: start a new line below or above, with the same indent.
pub fn insert_line(text: &str, sel: Range<usize>, below: bool) -> Edit {
    let (a, b) = line_span(text, &sel);
    let lines: Vec<&str> = text.split('\n').collect();
    let starts = line_starts(text);
    let mut out = text.to_string();
    if below {
        let ind = indent_of(lines[b]).to_string();
        let at = starts[b] + lines[b].len();
        out.insert_str(at, &format!("\n{ind}"));
        let c = at + 1 + ind.len();
        (out, c..c)
    } else {
        let ind = indent_of(lines[a]).to_string();
        let at = starts[a];
        out.insert_str(at, &format!("{ind}\n"));
        let c = at + ind.len();
        (out, c..c)
    }
}

/// ⌘L: select the current line; again, the next one too.
pub fn select_line(text: &str, sel: Range<usize>) -> Range<usize> {
    let starts = line_starts(text);
    let a = line_of(&starts, sel.start);
    let b = line_of(&starts, sel.end);
    // A selection already ending at a line start takes in that line too.
    let end = starts.get(b + 1).copied().unwrap_or(text.len());
    starts[a]..end
}

/// ⌘D: select the word under the caret, or the next place the selection occurs.
pub fn next_occurrence(text: &str, sel: Range<usize>) -> Option<Range<usize>> {
    if sel.is_empty() {
        return None;
    }
    let needle = &text[sel.clone()];
    text[sel.end..]
        .find(needle)
        .map(|i| sel.end + i)
        .or_else(|| text[..sel.start].find(needle))
        .map(|i| i..i + needle.len())
}

pub fn closer(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' | '\'' | '`' => Some(c),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_lines_and_back() {
        let t = "fn a() {\n    let x = 1;\n    let y = 2;\n}";
        let sel = 13..30;
        let (c, s) = toggle_comment(t, sel, Comment::Line("//"));
        assert_eq!(c, "fn a() {\n    // let x = 1;\n    // let y = 2;\n}");
        let (u, _) = toggle_comment(&c, s, Comment::Line("//"));
        assert_eq!(u, t);
    }

    #[test]
    fn comment_keeps_caret_on_text() {
        let t = "x = 1";
        let (c, s) = toggle_comment(t, 2..2, Comment::Line("#"));
        assert_eq!(c, "# x = 1");
        assert_eq!(s, 4..4);
    }

    #[test]
    fn block_comments() {
        let t = "  a { color: red; }";
        let (c, _) = toggle_comment(t, 3..3, Comment::Block("/*", "*/"));
        assert_eq!(c, "  /* a { color: red; } */");
        let (u, _) = toggle_comment(&c, 3..3, Comment::Block("/*", "*/"));
        assert_eq!(u, t);
    }

    #[test]
    fn moves_and_copies_lines() {
        let t = "a\nb\nc";
        let (m, s) = move_lines(t, 2..2, true).unwrap();
        assert_eq!((m.as_str(), s), ("b\na\nc", 0..0));
        let (m, s) = move_lines(t, 2..2, false).unwrap();
        assert_eq!((m.as_str(), s), ("a\nc\nb", 4..4));
        assert!(move_lines(t, 0..0, true).is_none());
        let (d, s) = copy_lines(t, 2..2, false);
        assert_eq!((d.as_str(), s), ("a\nb\nb\nc", 4..4));
    }

    #[test]
    fn indents_and_deletes() {
        let t = "a\n\n  b";
        let (i, _) = indent(t, 0..t.len(), "  ");
        assert_eq!(i, "  a\n\n    b");
        let (o, _) = outdent(&i, 0..i.len(), "  ");
        assert_eq!(o, t);
        let (d, s) = delete_lines("a\nbc\nd", 3..3);
        assert_eq!((d.as_str(), s), ("a\nd", 3..3));
    }

    #[test]
    fn new_lines_keep_indent() {
        let (t, s) = insert_line("    x\ny", 2..2, true);
        assert_eq!((t.as_str(), s), ("    x\n    \ny", 10..10));
        let (t, s) = insert_line("    x", 5..5, false);
        assert_eq!((t.as_str(), s), ("    \n    x", 4..4));
    }

    #[test]
    fn picks_comment_style() {
        assert_eq!(comment_style("src/App.tsx"), Comment::Line("//"));
        assert_eq!(comment_style("a/b.py"), Comment::Line("#"));
        assert_eq!(comment_style("x.css"), Comment::Block("/*", "*/"));
        assert_eq!(comment_style("Dockerfile"), Comment::Line("#"));
    }
}

#[cfg(test)]
mod routing {
    #[test]
    fn code_context_has_both_names() {
        let k = gpui::KeyContext::parse("Gx Code").unwrap();
        assert!(k.contains("Gx") && k.contains("Code"));
        let p = gpui::KeyBindingContextPredicate::parse("Code").unwrap();
        assert_eq!(p.depth_of(&[k]), Some(1));
    }
}
