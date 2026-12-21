//! The task panel's project knowledge: which commands a project offers, and
//! which file a line of their output points at.
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

/// A shell command to run in a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub label: String,
    pub command: String,
    pub dir: PathBuf,
}

impl Task {
    pub fn new(command: impl Into<String>, dir: &Path) -> Self {
        let command = command.into();
        Self { label: command.clone(), command, dir: dir.to_path_buf() }
    }
}

/// The usual commands for the build files in `root`.
pub fn detect(root: &Path) -> Vec<Task> {
    let has = |name: &str| root.join(name).is_file();
    let mut commands: Vec<String> = Vec::new();
    if has("Cargo.toml") {
        commands.extend(["cargo check", "cargo build", "cargo test", "cargo clippy", "cargo run"].map(String::from));
    }
    if let Ok(text) = std::fs::read_to_string(root.join("package.json")) {
        let runner = [("pnpm-lock.yaml", "pnpm run"), ("yarn.lock", "yarn run"), ("bun.lock", "bun run"), ("bun.lockb", "bun run")]
            .into_iter()
            .find(|(lock, _)| has(lock))
            .map_or("npm run", |(_, runner)| runner);
        let json: Option<serde_json::Value> = serde_json::from_str(&text).ok();
        if let Some(scripts) = json.as_ref().and_then(|json| json.get("scripts")?.as_object()) {
            commands.extend(scripts.keys().map(|name| format!("{runner} {}", quote(name))));
        }
    }
    if let Some(text) = ["Makefile", "makefile", "GNUmakefile"].iter().find_map(|name| std::fs::read_to_string(root.join(name)).ok()) {
        commands.extend(make_targets(&text).into_iter().map(|target| format!("make {target}")));
    }
    if has("CMakeLists.txt") {
        commands.extend(["cmake -B build", "cmake --build build"].map(String::from));
    }
    if has("gradlew") {
        commands.extend(["./gradlew build", "./gradlew test"].map(String::from));
    } else if has("build.gradle") || has("build.gradle.kts") {
        commands.extend(["gradle build", "gradle test"].map(String::from));
    }
    if has("pom.xml") {
        let maven = if has("mvnw") { "./mvnw" } else { "mvn" };
        commands.extend([format!("{maven} compile"), format!("{maven} test")]);
    }
    if has("pyproject.toml") || has("setup.py") || has("pytest.ini") || has("tox.ini") {
        commands.push("python3 -m pytest".to_string());
    }
    if has("Package.swift") {
        commands.extend(["swift build", "swift test"].map(String::from));
    }
    if has("go.mod") {
        commands.extend(["go build ./...", "go test ./..."].map(String::from));
    }
    commands.into_iter().map(|command| Task::new(command, root)).collect()
}

/// Explicit targets, without pattern rules, special targets and variables.
fn make_targets(text: &str) -> Vec<String> {
    static TARGET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([A-Za-z0-9][A-Za-z0-9_-]*)\s*:(?:[^=]|$)").unwrap());
    let mut targets: Vec<String> = Vec::new();
    for line in text.lines() {
        if let Some(name) = TARGET.captures(line).map(|c| c[1].to_string())
            && !targets.contains(&name)
        {
            targets.push(name);
        }
    }
    targets.truncate(30);
    targets
}

/// `arg` as a single word of a shell command.
pub fn quote(arg: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:=@%+,".contains(c);
    if !arg.is_empty() && arg.chars().all(plain) {
        return arg.to_string();
    }
    if cfg!(windows) { format!("\"{}\"", arg.replace('"', "\\\"")) } else { format!("'{}'", arg.replace('\'', r"'\''")) }
}

/// A place in a file, 0-based.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
}

/// The first place `text` mentions that exists: `file:line:col` as most
/// compilers write it, `file(line,col)`, or Python's `File "x", line 3`.
/// Relative paths are tried against `dir` and then its parents up to `root`,
/// since Cargo reports them from the workspace's root.
pub fn find_location(text: &str, dir: &Path, root: &Path) -> Option<Location> {
    static PLACES: LazyLock<[Regex; 3]> = LazyLock::new(|| {
        [
            Regex::new(r#"File "([^"]+)", line (\d+)()"#).unwrap(),
            Regex::new(r#"([^\s:"'()<>\[\]]+)\((\d+),(\d+)\)"#).unwrap(),
            Regex::new(r#"((?:[A-Za-z]:[\\/])?[^\s:"'()<>\[\]]+):(\d+)(?::(\d+))?"#).unwrap(),
        ]
    });
    // Nothing points into a minified bundle printed on one line.
    if text.len() > 4096 {
        return None;
    }
    PLACES.iter().flat_map(|regex| regex.captures_iter(text)).find_map(|captures| {
        let number = |i: usize| captures.get(i).and_then(|m| m.as_str().parse::<usize>().ok());
        let line = number(2)?.checked_sub(1)?;
        let col = number(3).unwrap_or(1).saturating_sub(1);
        let name = captures[1].strip_prefix("file://").unwrap_or(&captures[1]).to_string();
        Some(Location { path: resolve(Path::new(&name), dir, root)?, line, col })
    })
}

fn resolve(name: &Path, dir: &Path, root: &Path) -> Option<PathBuf> {
    if name.is_absolute() {
        return name.is_file().then(|| name.to_path_buf());
    }
    let name: PathBuf = name.components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect();
    dir.ancestors()
        .take_while(|ancestor| ancestor.starts_with(root))
        .chain([root])
        .map(|ancestor| ancestor.join(&name))
        .find(|path| path.is_file())
}

/// How a line of output should stand out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Plain,
    Error,
    Warning,
    Success,
}

pub fn classify(text: &str) -> LineKind {
    static ERROR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^\s*(?:error|fatal|failed|panicked)\b|[:\s](?:fatal )?error(?:\[|:|\s[A-Z]+\d+:)|\bFAILED\b|' panicked at|^E  ").unwrap());
    static WARNING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*warn(?:ing)?\b|[:\s]warning(?:\[|:|\s[A-Z]+\d+:)").unwrap());
    static SUCCESS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^test .* \.\.\. ok$|^test result: ok\.|^\s*Finished ").unwrap());
    if text.len() > 4096 {
        LineKind::Plain
    } else if ERROR.is_match(text) {
        LineKind::Error
    } else if WARNING.is_match(text) {
        LineKind::Warning
    } else if SUCCESS.is_match(text) {
        LineKind::Success
    } else {
        LineKind::Plain
    }
}

/// `text` without terminal colour codes, and with only what a terminal would
/// still show of a line that was redrawn with `\r`.
pub fn clean_line(text: &str) -> String {
    static ESCAPE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-Z\\-_])").unwrap());
    let text = text.trim_end_matches(['\n', '\r']);
    let shown = text.rsplit('\r').find(|part| !part.is_empty()).unwrap_or("");
    ESCAPE.replace_all(shown, "").replace('\t', "    ").chars().filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
#[path = "tests/tasks.rs"]
mod tests;
