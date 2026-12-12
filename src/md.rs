//! A tiny Markdown reader: just enough for agent replies to read like prose.

use std::{cell::RefCell, collections::HashMap, rc::Rc};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Span {
    Bold,
    Italic,
    Strike,
    Code,
    Link,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ParaKind {
    Body,
    Heading,
    Quote,
}

pub type Spans = Vec<(Range<usize>, Span)>;
/// Where each link sits in the plain text, and where it points.
pub type Links = Vec<(Range<usize>, String)>;

#[derive(Clone)]
pub enum MdBlock {
    Para { text: String, spans: Spans, kind: ParaKind, links: Links },
    Code { text: String, lang: String },
    /// Rows of cells; the first row is the header when `header` is set.
    Table { rows: Vec<Vec<(String, Spans)>>, header: bool },
    /// `![alt](src)`, or an `<img>` or `<video>` tag.
    Media { alt: String, src: String },
    Rule,
}

/// How much Markdown source `parse_cached` keeps before starting over.
const CACHE_BYTES: usize = 4 << 20;

/// `parse`, remembered: a conversation on screen is drawn again on every
/// frame of a scroll anywhere in the window.
pub fn parse_cached(src: &str) -> Rc<Vec<MdBlock>> {
    type Cache = (HashMap<String, Rc<Vec<MdBlock>>>, usize);
    thread_local!(static CACHE: RefCell<Cache> = Default::default());
    CACHE.with(|cache| {
        let (parsed, bytes) = &mut *cache.borrow_mut();
        if let Some(blocks) = parsed.get(src) {
            return blocks.clone();
        }
        if *bytes + src.len() > CACHE_BYTES {
            parsed.clear();
            *bytes = 0;
        }
        let blocks = Rc::new(parse(src));
        *bytes += src.len();
        parsed.insert(src.to_string(), blocks.clone());
        blocks
    })
}

pub fn parse(src: &str) -> Vec<MdBlock> {
    let mut out = Vec::new();
    let mut para: Vec<String> = Vec::new();
    let mut quote: Vec<String> = Vec::new();
    let mut table: Vec<&str> = Vec::new();
    let mut code: Option<(String, Vec<&str>)> = None;

    fn flush_para(lines: &mut Vec<String>, kind: ParaKind, out: &mut Vec<MdBlock>) {
        if !lines.is_empty() {
            push_prose(&lines.join("\n"), kind, out);
            lines.clear();
        }
    }
    fn flush_table(lines: &mut Vec<&str>, out: &mut Vec<MdBlock>) {
        if lines.is_empty() {
            return;
        }
        let is_sep = |l: &str| l.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) && l.contains('-');
        let header = lines.get(1).is_some_and(|l| is_sep(l));
        let rows = lines
            .iter()
            .enumerate()
            .filter(|(i, _)| !(header && *i == 1))
            .map(|(_, l)| {
                let l = l.trim();
                let l = l.strip_prefix('|').unwrap_or(l);
                let l = if l.ends_with("\\|") { l } else { l.strip_suffix('|').unwrap_or(l) };
                split_cells(l).iter().map(|c| inline(c.trim())).collect()
            })
            .collect();
        out.push(MdBlock::Table { rows, header });
        lines.clear();
    }

    for line in src.lines() {
        let trimmed = line.trim_start();
        if let Some(fence) = trimmed.strip_prefix("```") {
            if let Some((lang, lines)) = code.take() {
                out.push(MdBlock::Code { text: lines.join("\n"), lang });
            } else {
                flush_para(&mut para, ParaKind::Body, &mut out);
                flush_para(&mut quote, ParaKind::Quote, &mut out);
                flush_table(&mut table, &mut out);
                code = Some((fence.trim().to_lowercase(), Vec::new()));
            }
            continue;
        }
        if let Some((_, lines)) = code.as_mut() {
            lines.push(line);
            continue;
        }
        if trimmed.starts_with('|') {
            flush_para(&mut para, ParaKind::Body, &mut out);
            flush_para(&mut quote, ParaKind::Quote, &mut out);
            table.push(trimmed);
            continue;
        }
        flush_table(&mut table, &mut out);
        if let Some(rest) = trimmed.strip_prefix('>') {
            flush_para(&mut para, ParaKind::Body, &mut out);
            quote.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            continue;
        }
        flush_para(&mut quote, ParaKind::Quote, &mut out);
        let rule = trimmed.len() >= 3
            && ["-", "*", "_"].iter().any(|m| trimmed.chars().all(|c| c.to_string() == *m || c == ' '));
        if trimmed.is_empty() {
            flush_para(&mut para, ParaKind::Body, &mut out);
        } else if rule {
            flush_para(&mut para, ParaKind::Body, &mut out);
            out.push(MdBlock::Rule);
        } else if trimmed.starts_with("# ") || trimmed.starts_with("##") {
            flush_para(&mut para, ParaKind::Body, &mut out);
            push_prose(trimmed.trim_start_matches('#').trim(), ParaKind::Heading, &mut out);
        } else if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            let depth = (line.len() - trimmed.len()) / 2;
            let indent = "    ".repeat(depth.min(4));
            let rest = rest
                .strip_prefix("[ ] ")
                .map(|r| format!("☐  {r}"))
                .or_else(|| rest.strip_prefix("[x] ").or(rest.strip_prefix("[X] ")).map(|r| format!("☑  {r}")));
            match rest {
                Some(task) => para.push(format!("{indent}{task}")),
                None => {
                    let item = trimmed[2..].to_string();
                    para.push(format!("{indent}•  {item}"));
                }
            }
        } else {
            let depth = (line.len() - trimmed.len()) / 2;
            let numbered = trimmed.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
            let indent = if numbered { "    ".repeat(depth.min(4)) } else { String::new() };
            para.push(format!("{indent}{trimmed}"));
        }
    }
    // An unclosed fence while streaming still shows as code.
    if let Some((lang, lines)) = code.take() {
        out.push(MdBlock::Code { text: lines.join("\n"), lang });
    }
    flush_table(&mut table, &mut out);
    flush_para(&mut quote, ParaKind::Quote, &mut out);
    flush_para(&mut para, ParaKind::Body, &mut out);
    out
}

/// A table row's cells. A `|` is a cell break unless it is written `\|` or sits in a code span.
fn split_cells(row: &str) -> Vec<String> {
    let (mut cells, mut cell, mut rest) = (Vec::new(), String::new(), row);
    while let Some(c) = rest.chars().next() {
        let len = match c {
            '|' => {
                cells.push(std::mem::take(&mut cell));
                rest = &rest[1..];
                continue;
            }
            '\\' if rest[1..].starts_with(['|', '`']) => 2,
            // A code span runs to a closing run of as many backticks; with none they are text.
            '`' => {
                let ticks = rest.len() - rest.trim_start_matches('`').len();
                rest[ticks..].find(&rest[..ticks]).map_or(ticks, |n| n + 2 * ticks)
            }
            _ => c.len_utf8(),
        };
        cell.push_str(&rest[..len].replace("\\|", "|"));
        rest = &rest[len..];
    }
    cells.push(cell);
    cells
}

/// A paragraph, split wherever there's media so that sits on its own.
fn push_prose(src: &str, kind: ParaKind, out: &mut Vec<MdBlock>) {
    fn push_text(src: &str, kind: ParaKind, out: &mut Vec<MdBlock>) {
        let src = src.trim_matches('\n').trim_end();
        // Not the bullet left by a list item that was only an image.
        if !src.trim().trim_matches('•').is_empty() {
            let (text, spans, links) = inline_links(src);
            out.push(MdBlock::Para { text, spans, kind, links });
        }
    }
    let (mut start, mut i) = (0, 0);
    while i < src.len() {
        let rest = &src[i..];
        if rest.starts_with('`') {
            // Code is left alone, up to a closing run of as many backticks.
            let ticks = rest.len() - rest.trim_start_matches('`').len();
            i += rest[ticks..].find(&rest[..ticks]).map_or(ticks, |n| n + 2 * ticks);
        } else if let Some((alt, target, len)) = media_at(rest) {
            push_text(&src[start..i], kind, out);
            out.push(MdBlock::Media { alt, src: target });
            i += len;
            start = i;
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    push_text(&src[start..], kind, out);
}

/// Media at the start of `src`: its alt text, its target, and its length.
fn media_at(src: &str) -> Option<(String, String, usize)> {
    // An image that's also a link, like a badge: `[![alt](src)](url)`.
    if src.starts_with("[![") {
        let (alt, target, len) = media_at(&src[1..])?;
        let after = src[1 + len..].strip_prefix("](")?;
        let (_, link) = link_target(after)?;
        return Some((alt, target, 1 + len + 2 + link));
    }
    if let Some(rest) = src.strip_prefix("![") {
        let close = rest.find("](")?;
        let alt = &rest[..close];
        if alt.contains('\n') {
            return None;
        }
        let (target, len) = link_target(&rest[close + 2..])?;
        return (!target.is_empty()).then(|| (alt.to_string(), target, 2 + close + 2 + len));
    }
    let tag = ["<img", "<video"].into_iter().find(|t| src.strip_prefix(*t).is_some_and(|r| r.starts_with([' ', '\n', '>'])))?;
    let mut end = src.find('>')? + 1;
    if tag == "<video" {
        end = src.find("</video>").map_or(end, |n| n + "</video>".len());
    }
    let target = attribute(&src[..end], "src")?;
    let alt = attribute(&src[..end], "alt").unwrap_or_default();
    Some((alt, target, end))
}

/// The target of a link whose `(` was just before `src`, and the length
/// through its `)`. Takes `<a b.png>`, spaces, paired brackets and a title.
fn link_target(src: &str) -> Option<(String, usize)> {
    let line = &src[..src.find('\n').unwrap_or(src.len())];
    if let Some(rest) = line.trim_start().strip_prefix('<') {
        let close = rest.find('>')?;
        let from = line.len() - rest.len() + close + 1;
        let end = from + line[from..].find(')')? + 1;
        return Some((rest[..close].to_string(), end));
    }
    let mut depth = 0;
    let close = line.char_indices().find_map(|(i, c)| {
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => return Some(i),
            ')' => depth -= 1,
            _ => {}
        }
        None
    })?;
    let mut target = line[..close].trim();
    for quote in [" \"", " '"] {
        if target.ends_with(&quote[1..]) {
            target = target.split_once(quote).map_or(target, |(t, _)| t.trim_end());
        }
    }
    Some((target.to_string(), close + 1))
}

/// An HTML attribute's quoted value.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    loop {
        let at = rest.find(name)?;
        let own_word = rest[..at].ends_with([' ', '\n', '"', '\'']);
        rest = &rest[at + name.len()..];
        let Some(value) = rest.strip_prefix('=').filter(|_| own_word) else { continue };
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let value = &value[1..];
        return Some(value[..value.find(quote)?].to_string()).filter(|v| !v.is_empty());
    }
}

/// Strip inline markers and return the plain text plus styled ranges.
pub fn inline(src: &str) -> (String, Spans) {
    let (text, spans, _) = inline_links(src);
    (text, spans)
}

/// Like `inline`, also returning each link's target. Bare http(s) URLs
/// count as links too.
pub fn inline_links(src: &str) -> (String, Spans, Links) {
    let mut out = String::with_capacity(src.len());
    let mut spans = Vec::new();
    let mut links: Links = Vec::new();
    let mut bold: Option<usize> = None;
    let mut strike: Option<usize> = None;
    let mut italic: Option<(usize, char)> = None;
    let mut code: Option<usize> = None;
    let mut rest = src;

    while !rest.is_empty() {
        let next = rest.chars().nth(1);
        let prev = out.chars().next_back();
        if code.is_none() {
            if rest.starts_with("**") || rest.starts_with("__") && (bold.is_some() || !prev.is_some_and(char::is_alphanumeric)) {
                match bold.take() {
                    Some(start) => spans.push((start..out.len(), Span::Bold)),
                    None => bold = Some(out.len()),
                }
                rest = &rest[2..];
                continue;
            }
            if rest.starts_with("~~") {
                match strike.take() {
                    Some(start) => spans.push((start..out.len(), Span::Strike)),
                    None => strike = Some(out.len()),
                }
                rest = &rest[2..];
                continue;
            }
            let ch = rest.chars().next().unwrap();
            if ch == '*' || ch == '_' {
                match italic {
                    Some((start, m)) if m == ch && !prev.is_some_and(char::is_whitespace) => {
                        let closes = ch == '*' || !next.is_some_and(char::is_alphanumeric);
                        if closes {
                            spans.push((start..out.len(), Span::Italic));
                            italic = None;
                            rest = &rest[1..];
                            continue;
                        }
                    }
                    None => {
                        let opens = next.is_some_and(|c| !c.is_whitespace())
                            && rest[ch.len_utf8()..].contains(ch)
                            && (ch == '*' || !prev.is_some_and(char::is_alphanumeric));
                        if opens {
                            italic = Some((out.len(), ch));
                            rest = &rest[1..];
                            continue;
                        }
                    }
                    _ => {}
                }
            }
        }
        if rest.starts_with('`') {
            match code.take() {
                Some(start) => spans.push((start..out.len(), Span::Code)),
                None => code = Some(out.len()),
            }
            rest = &rest[1..];
            continue;
        }
        if code.is_none() && rest.starts_with('[') {
            if let Some(close) = rest.find("](") {
                if let Some((target, len)) = link_target(&rest[close + 2..]) {
                    let label = &rest[1..close];
                    if !label.contains('\n') {
                        let start = out.len();
                        out.push_str(label);
                        spans.push((start..out.len(), Span::Link));
                        links.push((start..out.len(), target));
                        rest = &rest[close + 2 + len..];
                        continue;
                    }
                }
            }
        }
        if code.is_none() && (rest.starts_with("https://") || rest.starts_with("http://")) {
            let len = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`')).unwrap_or(rest.len());
            // Sentence punctuation and a closing bracket from prose aren't part of the URL.
            let url = rest[..len].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'', '*']);
            if url.len() > 8 {
                let start = out.len();
                out.push_str(url);
                spans.push((start..out.len(), Span::Link));
                links.push((start..out.len(), url.to_string()));
                rest = &rest[url.len()..];
                continue;
            }
        }
        let ch = rest.chars().next().unwrap();
        out.push(ch);
        rest = &rest[ch.len_utf8()..];
    }
    let len = out.len();
    for (start, span) in [(code, Span::Code), (bold, Span::Bold), (strike, Span::Strike), (italic.map(|i| i.0), Span::Italic)] {
        if let Some(start) = start {
            spans.push((start..len, span));
        }
    }
    (out, spans, links)
}

// ---------- code colours ----------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tok {
    Keyword,
    Str,
    Comment,
    Number,
    Type,
}

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "crate", "def", "default",
    "defer", "del", "do", "elif", "else", "enum", "except", "export", "extends", "false", "fi", "finally", "fn",
    "for", "from", "func", "function", "go", "if", "impl", "import", "in", "interface", "is", "let", "loop",
    "match", "mod", "module", "mut", "new", "nil", "None", "not", "null", "or", "and", "package", "pass", "pub",
    "raise", "return", "self", "Self", "static", "struct", "super", "switch", "then", "this", "throw", "trait",
    "true", "True", "False", "try", "type", "typeof", "undefined", "unsafe", "use", "var", "void", "where",
    "while", "with", "yield", "done", "echo", "local", "public", "private", "protected", "final", "val",
    "select", "insert", "update", "delete", "create", "table", "into", "values", "join", "on", "group", "order",
    "by", "SELECT", "INSERT", "UPDATE", "DELETE", "CREATE", "TABLE", "INTO", "VALUES", "FROM", "WHERE", "JOIN",
    "ON", "GROUP", "ORDER", "BY", "AND", "OR", "NOT", "NULL", "AS", "LIMIT",
];

fn comment_markers(lang: &str) -> &'static [&'static str] {
    match lang {
        "py" | "python" | "sh" | "bash" | "zsh" | "shell" | "console" | "rb" | "ruby" | "yaml" | "yml" | "toml"
        | "r" | "perl" | "dockerfile" | "make" | "makefile" | "ini" | "conf" => &["#"],
        "sql" | "lua" | "haskell" | "hs" => &["--"],
        "html" | "xml" | "md" | "markdown" | "text" | "txt" | "json" => &[],
        "" => &["//"],
        _ => &["//", "/*"],
    }
}

/// Colour runs for one line of code. Deliberately simple: strings,
/// line comments, numbers, common keywords and Capitalised types.
pub fn highlight(line: &str, lang: &str) -> Vec<(Range<usize>, Tok)> {
    let mut out = Vec::new();
    let markers = comment_markers(lang);
    let single_quote_strings = !matches!(lang, "rust" | "rs" | "");
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < line.len() {
        let rest = &line[i..];
        if markers.iter().any(|m| rest.starts_with(m)) {
            out.push((i..line.len(), Tok::Comment));
            break;
        }
        let c = rest.chars().next().unwrap();
        if c == '"' || c == '`' || (c == '\'' && single_quote_strings) {
            let mut j = i + 1;
            while j < line.len() {
                if bytes[j] == b'\\' {
                    j += 2;
                    continue;
                }
                if bytes[j] == c as u8 {
                    j += 1;
                    break;
                }
                j += 1;
            }
            let j = j.min(line.len());
            out.push((i..j, Tok::Str));
            i = j;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let len = rest.find(|ch: char| !(ch.is_alphanumeric() || ch == '_')).unwrap_or(rest.len());
            let word = &rest[..len];
            let tok = if word.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
                Some(Tok::Number)
            } else if KEYWORDS.contains(&word) {
                Some(Tok::Keyword)
            } else if word.chars().next().is_some_and(char::is_uppercase) && word.len() > 1 && lang != "" {
                Some(Tok::Type)
            } else {
                None
            };
            if let Some(t) = tok {
                out.push((i..i + len, t));
            }
            i += len;
            continue;
        }
        i += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(src: &str) -> Vec<(String, Span)> {
        let (text, spans) = inline(src);
        spans.into_iter().map(|(r, s)| (text[r].to_string(), s)).collect()
    }

    #[test]
    fn inline_styles() {
        assert_eq!(inline("a *b* c").0, "a b c");
        assert!(styled("a *b* c").contains(&("b".into(), Span::Italic)));
        assert!(styled("**bold** and _it_").contains(&("bold".into(), Span::Bold)));
        assert!(styled("**bold** and _it_").contains(&("it".into(), Span::Italic)));
        assert!(styled("~~gone~~").contains(&("gone".into(), Span::Strike)));
        // Underscores inside identifiers and lone stars stay literal.
        assert_eq!(inline("snake_case_name").0, "snake_case_name");
        assert_eq!(inline("2 * 3 = 6").0, "2 * 3 = 6");
        assert_eq!(inline("`a*b*c`").0, "a*b*c");
        assert_eq!(styled("`a*b*c`"), vec![("a*b*c".into(), Span::Code)]);
    }

    #[test]
    fn links() {
        let (text, _, links) = inline_links("See [docs](https://a.dev/x) or https://b.dev/y.");
        assert_eq!(text, "See docs or https://b.dev/y.");
        assert_eq!(links[0], (4..8, "https://a.dev/x".to_string()));
        assert_eq!(&text[links[1].0.clone()], "https://b.dev/y");
        assert_eq!(links[1].1, "https://b.dev/y");
        assert!(inline_links("`https://not.a/link`").2.is_empty());
        let (_, _, links) = inline_links("[font](<fonts/My Font.ttf>) [doc](a(b).md \"title\")");
        assert_eq!(links[0].1, "fonts/My Font.ttf");
        assert_eq!(links[1].1, "a(b).md");
    }

    #[test]
    fn blocks() {
        let src = "# Title\n\n> quoted\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n---\n\n```rust\nfn x() {}\n```\n- one\n- [x] done";
        let blocks = parse(src);
        assert!(matches!(&blocks[0], MdBlock::Para { kind: ParaKind::Heading, text, .. } if text == "Title"));
        assert!(matches!(&blocks[1], MdBlock::Para { kind: ParaKind::Quote, text, .. } if text == "quoted"));
        match &blocks[2] {
            MdBlock::Table { rows, header } => {
                assert!(*header);
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[1][1].0, "2");
            }
            _ => panic!("expected a table"),
        }
        assert!(matches!(blocks[3], MdBlock::Rule));
        assert!(matches!(&blocks[4], MdBlock::Code { lang, .. } if lang == "rust"));
        assert!(matches!(&blocks[5], MdBlock::Para { text, .. } if text == "•  one\n☑  done"));
    }

    #[test]
    fn table_cells_split_only_on_bare_pipes() {
        let cells = |row: &str| -> Vec<String> {
            let blocks = parse(&format!("| h |\n|---|\n{row}"));
            let MdBlock::Table { rows, .. } = &blocks[0] else { panic!("expected a table") };
            rows[1].iter().map(|(text, _)| text.clone()).collect()
        };
        assert_eq!(cells("| x \\| y | `p|q` and z |"), ["x | y", "p|q and z"]);
        assert_eq!(cells("| ``a|b`` | c |"), ["a|b", "c"]);
        assert_eq!(cells("| it's 5` | foo | bar |"), ["it's 5", "foo", "bar"]);
        assert_eq!(cells("| a | b \\|"), ["a", "b |"]);
        assert_eq!(cells("|| a |"), ["", "a"]);
    }

    #[test]
    fn only_the_header_rule_is_dropped_from_a_table() {
        let blocks = parse("| k | v |\n|---|---|\n| - | - |");
        let MdBlock::Table { rows, header } = &blocks[0] else { panic!("expected a table") };
        assert!(*header);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1][0].0, "-");
    }

    #[test]
    fn media_stands_alone() {
        let shape = |src: &str| -> Vec<String> {
            parse(src)
                .into_iter()
                .map(|b| match b {
                    MdBlock::Para { text, .. } => text,
                    MdBlock::Media { alt, src } => format!("{alt}|{src}"),
                    _ => "other".into(),
                })
                .collect()
        };
        assert_eq!(shape("Here:\n![A shot](/tmp/a.png)\nDone."), ["Here:", "A shot|/tmp/a.png", "Done."]);
        assert_eq!(shape("![](</tmp/my shot (1).png>)"), ["|/tmp/my shot (1).png"]);
        assert_eq!(shape("![x](/tmp/my shot (1).png \"Title\")"), ["x|/tmp/my shot (1).png"]);
        assert_eq!(shape("- ![x](a.png)\n- text"), ["x|a.png", "•  text"]);
        assert_eq!(shape("[![Badge](b.svg)](https://a.dev) after"), ["Badge|b.svg", " after"]);
        assert_eq!(shape("<img width=\"9\" data-src=\"no\" src='a.png' alt=\"A\">"), ["A|a.png"]);
        assert_eq!(shape("<video controls><source src=\"d.mp4\"></video>"), ["|d.mp4"]);
        // Code, half-written images and plain text stay text.
        assert_eq!(shape("use `![x](a.png)` here"), ["use ![x](a.png) here"]);
        assert_eq!(shape("wow ![x](/tmp/a"), ["wow ![x](/tmp/a"]);
        assert_eq!(shape("an unclosed ` tick ![x](a.png)"), ["an unclosed  tick", "x|a.png"]);
        assert_eq!(shape("`héllo` → ![é](ü.png)"), ["héllo →", "é|ü.png"]);
        assert_eq!(shape("a <imgx src=\"b\">"), ["a <imgx src=\"b\">"]);
    }

    #[test]
    fn code_colours() {
        let line = "let x = \"hi\"; // note";
        let toks: Vec<_> = highlight(line, "rust").into_iter().map(|(r, t)| (&line[r], t)).collect();
        assert!(toks.contains(&("let", Tok::Keyword)));
        assert!(toks.contains(&("\"hi\"", Tok::Str)));
        assert!(toks.contains(&("// note", Tok::Comment)));
    }
}
