//! Lantern: a small static site generator.

mod page;
mod render;
mod site;

use std::path::PathBuf;
use std::process::ExitCode;

use site::Site;

fn main() -> ExitCode {
    let root = std::env::args().nth(1).map_or_else(|| PathBuf::from("."), PathBuf::from);
    match Site::load(&root).and_then(|site| site.build()) {
        Ok(count) => {
            println!("Built {count} pages");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("lantern: {err}");
            ExitCode::FAILURE
        }
    }
}
