//! Writes the README's screenshots. See `devscribe::demo`.
//!
//! `cargo run -p devscribe --features demo --example screenshots -- [--scale N] [--out DIR] [NAME...]`

use std::path::PathBuf;
use std::process::ExitCode;

use devscribe::demo::{self, Options};

const USAGE: &str = "usage: screenshots [--scale N] [--out DIR] [NAME...]";

fn main() -> ExitCode {
    let mut options = Options {
        out: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../docs")),
        scale: 1.5,
        only: Vec::new(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let ok = match arg.as_str() {
            "--out" => args.next().map(|dir| options.out = dir.into()).is_some(),
            "--scale" => match args.next().and_then(|n| n.parse().ok()) {
                Some(scale) if (0.5..=4.0).contains(&scale) => {
                    options.scale = scale;
                    true
                }
                _ => false,
            },
            name if demo::scene_names().any(|scene| scene == name) => {
                options.only.push(arg);
                true
            }
            _ => false,
        };
        if !ok {
            eprintln!("{USAGE}\nscreenshots: {}", demo::scene_names().collect::<Vec<_>>().join(", "));
            return ExitCode::FAILURE;
        }
    }
    match demo::run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("screenshots: {err}");
            ExitCode::FAILURE
        }
    }
}
