//! Times the settle-time reparse work on a file:
//! `cargo run --release -p devscribe-core --example reparse_bench -- FILE [REPEAT]`
//! "full" is the old UI-thread cost; "incremental" is what the UI thread pays
//! now after a one-character edit (highlighting runs on another thread).
use std::time::Instant;
use devscribe_core::{bracket, outline, syntax};
use ropey::Rope;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = &args[1];
    let repeat: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    let text = std::fs::read_to_string(path).unwrap().repeat(repeat);
    let ext = std::path::Path::new(path).extension().unwrap().to_str().unwrap();
    let lang = syntax::Language::from_extension(ext).unwrap();
    let mut rope = Rope::from_str(&text);
    let mut hl = syntax::Highlighter::new();
    let _ = hl.highlight(lang, &text);

    let t = Instant::now();
    let s = rope.to_string();
    let spans = hl.highlight(lang, &s);
    let _ = outline::parse(lang, &s);
    let _ = bracket::bracket_depths(&rope, &spans);
    let full = t.elapsed();

    let mut parser = outline::IncrementalParser::new(lang).unwrap();
    let mut tree = parser.reparse(&rope, None);
    let at = (rope.len_bytes() / 2..).find(|&b| s.is_char_boundary(b)).unwrap();
    let t = Instant::now();
    tree.as_mut().unwrap().edit(&outline::input_edit(&rope, at, 0, "x"));
    rope.insert(rope.byte_to_char(at), "x");
    tree = parser.reparse(&rope, tree.as_ref());
    let incremental = t.elapsed();

    let t = Instant::now();
    let folds = outline::fold_ranges(tree.as_ref().unwrap(), &rope);
    let fold_time = t.elapsed();

    println!("{} lines: full (old, on UI thread) {:?} | incremental tree after 1 char {:?} (tree {})", rope.len_lines(), full, incremental, tree.is_some());
    println!("fold ranges (background thread): {} in {:?}", folds.len(), fold_time);
}
