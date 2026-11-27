//! Lexical JSX boundaries for editing in .jsx and .tsx. Track nested tags and
//! expression braces so a JSX child and the JavaScript inside it can use
//! different comment delimiters.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Context {
    JavaScript(usize),
    Children(usize),
    Other,
}

enum Mode {
    JavaScript {
        start: usize,
        braces: usize,
        operand: bool,
    },
    Children(usize),
    Tag {
        start: usize,
        closing: bool,
        type_args: usize,
    },
    Template,
}

impl Mode {
    fn context(&self) -> Context {
        match *self {
            Self::JavaScript { start, .. } => Context::JavaScript(start),
            Self::Children(start) => Context::Children(start),
            Self::Tag { .. } | Self::Template => Context::Other,
        }
    }

    fn expression(start: usize) -> Self {
        Self::JavaScript {
            start,
            braces: 1,
            operand: true,
        }
    }
}

fn identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte >= 128 || matches!(byte, b'_' | b'$')
}

fn starts_tag(rest: &str, in_children: bool) -> bool {
    let name = rest[1..]
        .bytes()
        .take_while(|&b| identifier_byte(b))
        .count();
    let after = rest[1 + name..].trim_start();
    // TypeScript uses the same opening characters for generic call signatures.
    rest.starts_with("<>")
        || (name > 0
            && (in_children
                || (!after.starts_with([',', '='])
                    && !after
                        .strip_prefix("extends")
                        .is_some_and(|s| s.starts_with(char::is_whitespace))
                    && !after
                        .strip_prefix('>')
                        .is_some_and(|s| has_arrow_parameters(s.trim_start())))))
}

fn has_arrow_parameters(rest: &str) -> bool {
    if !rest.starts_with('(') {
        return false;
    }
    let bytes = rest.as_bytes();
    let mut depth = 1;
    let mut i = 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => {
                i = quoted(bytes, i, true);
                continue;
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return rest[i + 1..].trim_start().starts_with("=>");
                }
            }
            b'<' if bytes.get(i + 1) == Some(&b'/') => return false,
            _ => {}
        }
        i += 1;
    }
    false
}

fn quoted(bytes: &[u8], start: usize, escapes: bool) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if escapes => i += 2,
            b'\n' if escapes => break,
            byte if byte == quote => return i + 1,
            _ => i += 1,
        }
    }
    i.min(bytes.len())
}

fn regex_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    let mut class = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'\n' | b'\r' => return None,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Offsets where the comment context changes, including both sides of a JSX
/// child. Tag IDs let a caller find the end of a multiline child.
pub(super) fn boundaries(text: &str) -> Vec<(usize, Context)> {
    let bytes = text.as_bytes();
    let mut modes = vec![Mode::expression(0)];
    let mut boundaries = vec![(0, Context::JavaScript(0))];
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        let mut next = i + 1;
        match modes.last_mut().unwrap() {
            Mode::JavaScript {
                start,
                braces,
                operand,
            } => match byte {
                b'{' => {
                    *braces += 1;
                    *operand = true;
                }
                b'}' if *start != 0 && *braces == 1 => {
                    modes.pop();
                }
                b'}' => {
                    *braces = braces.saturating_sub(1);
                    *operand = false;
                }
                b'\'' | b'"' => {
                    next = quoted(bytes, i, true);
                    *operand = false;
                }
                b'`' => {
                    *operand = false;
                    modes.push(Mode::Template);
                }
                b'/' if bytes.get(next) == Some(&b'/') => {
                    next = text[i..].find('\n').map_or(bytes.len(), |n| i + n);
                }
                b'/' if bytes.get(next) == Some(&b'*') => {
                    next = text[i + 2..].find("*/").map_or(bytes.len(), |n| i + n + 4);
                }
                b'/' if *operand => {
                    if let Some(end) = regex_end(bytes, i) {
                        next = end;
                        *operand = false;
                    }
                }
                b'<' if *operand && starts_tag(&text[i..], false) => {
                    *operand = false;
                    modes.push(Mode::Tag {
                        start: i,
                        closing: false,
                        type_args: 0,
                    });
                }
                b if identifier_byte(b) => {
                    while bytes.get(next).is_some_and(|&b| identifier_byte(b)) {
                        next += 1;
                    }
                    *operand = matches!(
                        &bytes[i..next],
                        b"return" | b"yield" | b"await" | b"case" | b"throw" | b"void"
                    );
                }
                b if b.is_ascii_whitespace() => {}
                b => {
                    *operand = matches!(
                        b,
                        b'(' | b'['
                            | b'='
                            | b'>'
                            | b'!'
                            | b'?'
                            | b':'
                            | b','
                            | b';'
                            | b'&'
                            | b'|'
                            | b'+'
                            | b'-'
                            | b'*'
                            | b'/'
                            | b'%'
                    )
                }
            },
            Mode::Children(_) => match byte {
                b'<' if bytes.get(next) == Some(&b'/') => {
                    *modes.last_mut().unwrap() = Mode::Tag {
                        start: i,
                        closing: true,
                        type_args: 0,
                    };
                }
                b'<' if starts_tag(&text[i..], true) => {
                    modes.push(Mode::Tag {
                        start: i,
                        closing: false,
                        type_args: 0,
                    });
                }
                b'{' => modes.push(Mode::expression(i)),
                _ => {}
            },
            Mode::Tag {
                start,
                closing,
                type_args,
            } => match byte {
                b'\'' | b'"' => next = quoted(bytes, i, false),
                b'{' => modes.push(Mode::expression(i)),
                b'<' => *type_args += 1,
                b'>' if *type_args > 0 => *type_args -= 1,
                b'>' if *closing || bytes.get(i - 1) == Some(&b'/') => {
                    modes.pop();
                }
                b'>' => {
                    *modes.last_mut().unwrap() = Mode::Children(*start);
                }
                _ => {}
            },
            Mode::Template => match byte {
                b'\\' => next = (i + 2).min(bytes.len()),
                b'`' => {
                    modes.pop();
                }
                b'$' if bytes.get(next) == Some(&b'{') => {
                    modes.push(Mode::expression(next));
                    next += 1;
                }
                _ => {}
            },
        }
        let context = modes.last().unwrap().context();
        if boundaries.last().unwrap().1 != context {
            boundaries.push((next, context));
        }
        i = next;
    }
    boundaries
}
