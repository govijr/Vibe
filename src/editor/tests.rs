use super::*;

fn ed(text: &str) -> Editor {
    let mut e = Editor::default();
    e.insert(text);
    e
}

#[test]
fn insert_move_delete() {
    let mut e = ed("hello world");
    e.word_left(false);
    assert_eq!(e.cursor(), 6);
    e.insert("big ");
    assert_eq!(e.text, "hello big world");
    e.backspace(Unit::Word);
    assert_eq!(e.text, "hello world");
    e.doc_end(false);
    e.backspace(Unit::Char);
    assert_eq!(e.text, "hello worl");
}

#[test]
fn selection_and_undo() {
    let mut e = ed("abc");
    e.left(true);
    e.left(true);
    assert_eq!(e.selected_text(), Some("bc"));
    e.insert("Z");
    assert_eq!(e.text, "aZ");
    e.undo();
    assert_eq!(e.text, "abc");
    e.redo();
    assert_eq!(e.text, "aZ");
}

#[test]
fn unicode_and_utf16() {
    let mut e = ed("héllo 😀");
    e.left(false);
    assert_eq!(&e.text[e.cursor()..], "😀");
    assert_eq!(e.range_to_utf16(&(0..e.text.len())), 0..8);
    assert_eq!(e.range_from_utf16(&(6..8)), 7..11);
    e.select_word_at(2);
    assert_eq!(e.selected_text(), Some("héllo"));
}

#[test]
fn ime_composition() {
    let mut e = ed("a");
    e.ime_replace_and_mark(None, "k", None);
    assert_eq!(e.ime_marked(), Some(1..2));
    e.ime_replace_and_mark(None, "か", None);
    assert_eq!(e.text, "aか");
    e.ime_replace(None, "火");
    assert_eq!(e.text, "a火");
    assert_eq!(e.ime_marked(), None);
}
