use super::*;

#[test]
fn insert_marks_dirty_and_updates_text() {
    let mut doc = Document::from_str("hello world");
    assert!(!doc.is_dirty());
    doc.insert(5, ",");
    assert!(doc.is_dirty());
    assert_eq!(doc.text().to_string(), "hello, world");
}

#[test]
fn remove_marks_dirty_and_updates_text() {
    let mut doc = Document::from_str("hello, world");
    doc.remove(5..6);
    assert_eq!(doc.text().to_string(), "hello world");
}

#[test]
fn save_without_path_errors() {
    let mut doc = Document::from_str("no path");
    assert!(doc.save().is_err());
}

#[test]
fn line_char_range_with_terminator_includes_the_newline() {
    let doc = Document::from_str("a\nb\nc\n");
    // "b\n" is chars 2..4.
    assert_eq!(doc.line_char_range_with_terminator(1), 2..4);
}

#[test]
fn line_char_range_with_terminator_stops_at_document_end_on_the_last_untermined_line() {
    let doc = Document::from_str("a\nb");
    // "b" has no trailing newline, so the range can't extend past it.
    assert_eq!(doc.line_char_range_with_terminator(1), 2..3);
}

#[test]
fn save_writes_buffer_and_clears_dirty() {
    let path = std::env::temp_dir().join(format!("devscribe-core-save-test-{}", std::process::id()));
    std::fs::write(&path, "original").unwrap();

    let mut doc = Document::open(&path).unwrap();
    doc.insert(0, "edited ");
    assert!(doc.is_dirty());

    doc.save().unwrap();
    assert!(!doc.is_dirty());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited original");

    std::fs::remove_file(&path).unwrap();
}

#[test]
fn line_count_matches_rope() {
    let doc = Document::from_str("a\nb\nc");
    assert_eq!(doc.line_count(), 3);
}

#[test]
fn line_len_chars_excludes_terminator() {
    let doc = Document::from_str("abc\ndef\r\ngh");
    assert_eq!(doc.line_len_chars(0), 3);
    assert_eq!(doc.line_len_chars(1), 3);
    assert_eq!(doc.line_len_chars(2), 2);
}

#[test]
fn line_text_excludes_terminator() {
    let doc = Document::from_str("abc\ndef\r\ngh");
    assert_eq!(doc.line_text(0), "abc");
    assert_eq!(doc.line_text(1), "def");
    assert_eq!(doc.line_text(2), "gh");
}

#[test]
fn char_index_and_line_col_round_trip() {
    let doc = Document::from_str("abc\ndef\ngh");
    assert_eq!(doc.char_index(1, 2), 6);
    assert_eq!(doc.line_col(6), (1, 2));
    // Column past end-of-line clamps to the line's length.
    assert_eq!(doc.char_index(0, 99), 3);
}

#[test]
fn line_text_capped_truncates_to_max_chars() {
    let doc = Document::from_str("abcdef\ngh");
    assert_eq!(doc.line_text_capped(0, 3), "abc");
    // A cap wider than the line is not padding — it just yields the line.
    assert_eq!(doc.line_text_capped(0, 99), "abcdef");
    assert_eq!(doc.line_text_capped(1, 99), "gh");
}

#[test]
fn line_text_capped_cuts_on_char_boundaries_not_bytes() {
    // The editor canvas caps by *column*, so a multi-byte line must yield
    // whole chars — slicing this by bytes would panic or produce mojibake.
    let doc = Document::from_str("héllo wörld");
    assert_eq!(doc.line_text_capped(0, 4), "héll");
    assert_eq!(doc.line_text_capped(0, 8), "héllo wö");
}

#[test]
fn line_text_capped_never_includes_the_terminator() {
    let doc = Document::from_str("abc\r\ndef\n");
    // Cap wider than the line: the \r\n must still be excluded.
    assert_eq!(doc.line_text_capped(0, 99), "abc");
    assert_eq!(doc.line_text_capped(1, 99), "def");
}

struct TempFile(std::path::PathBuf);

impl TempFile {
    fn new(tag: &str, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("devscribe-document-{tag}-{}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn legacy_files_keep_their_encoding_when_saved() {
    let file = TempFile::new("legacy", b"Stra\xDFe, K\xF6ln und gr\xFCne B\xE4ume\r\n");
    let mut doc = Document::open(&file.0).unwrap();
    assert_eq!(doc.line_text(0), "Straße, Köln und grüne Bäume");
    doc.insert(0, "Ü");
    doc.save().unwrap();
    assert_eq!(std::fs::read(&file.0).unwrap(), b"\xDCStra\xDFe, K\xF6ln und gr\xFCne B\xE4ume\r\n");
    assert_eq!(doc.reread().unwrap().text(), doc.text());

    // A character it can't hold fails the save and leaves the file alone.
    doc.insert(0, "→");
    assert!(doc.save().unwrap_err().to_string().contains('→'));
    assert!(doc.is_dirty());
    assert_eq!(std::fs::read(&file.0).unwrap()[0], 0xDC);
    doc.set_encoding(Encoding::Utf8);
    doc.save().unwrap();
    assert!(std::fs::read_to_string(&file.0).unwrap().starts_with("→Ü"));
}

#[test]
fn rereading_keeps_a_picked_encoding_but_notices_a_conversion() {
    let file = TempFile::new("reread", "é\n".as_bytes());
    let latin = Encoding::Legacy(encoding_rs::WINDOWS_1252);
    let picked = Document::open_as(&file.0, latin).unwrap();
    assert_eq!(picked.line_text(0), "Ã©");
    assert_eq!(picked.reread().unwrap().text(), picked.text());

    std::fs::write(&file.0, b"caf\xE9 na\xEFve\n").unwrap();
    let guessed = Document::open(&file.0).unwrap();
    assert!(matches!(guessed.encoding(), Encoding::Legacy(_)));
    std::fs::write(&file.0, "café\n").unwrap();
    assert_eq!(guessed.reread().unwrap().line_text(0), "café");
}

#[test]
fn a_projects_charset_only_decides_what_the_bytes_do_not() {
    let latin = Encoding::Legacy(encoding_rs::WINDOWS_1252);
    let file = TempFile::new("charset", b"plain");
    assert_eq!(Document::open_with_default(&file.0, Some(latin)).unwrap().encoding(), latin);
    assert_eq!(Document::open_with_default(&file.0, Some(Encoding::Utf16Le)).unwrap().encoding(), Encoding::Utf8);
    std::fs::write(&file.0, "ü").unwrap();
    assert_eq!(Document::open_with_default(&file.0, Some(latin)).unwrap().encoding(), Encoding::Utf8);
    std::fs::write(&file.0, b"\xFC").unwrap();
    assert_eq!(Document::open_with_default(&file.0, Some(latin)).unwrap().line_text(0), "ü");
}
