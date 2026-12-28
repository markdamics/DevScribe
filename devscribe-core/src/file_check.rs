//! Problems in systemd units and desktop entries, as reported by their own
//! checkers. Those read the file from disk, so this runs when a file is
//! opened or saved rather than while typing.
use std::path::{Component, Path};
use std::process::{Command, Stdio};

use async_lsp::lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checker {
    SystemdAnalyze,
    DesktopFileValidate,
}

impl Checker {
    /// The checker for the file `path` with the contents `text`.
    pub fn find(path: &Path, text: &str) -> Option<Self> {
        let has_section = |wanted: &[&str]| text.lines().any(|line| wanted.contains(&line.trim_end()));
        match path.extension()?.to_str()? {
            "desktop" => Some(Self::DesktopFileValidate),
            // Other programs use some of these extensions too.
            "service" | "socket" | "timer" | "target" | "mount" | "automount" | "swap" | "path" | "slice" => {
                has_section(&["[Unit]", "[Install]", "[Service]", "[Socket]", "[Timer]", "[Mount]", "[Automount]", "[Swap]", "[Path]", "[Slice]"])
                    .then_some(Self::SystemdAnalyze)
            }
            _ => None,
        }
    }

    /// The problems in the file at `path`. None if the checker isn't
    /// installed. Blocks until it's done.
    pub fn run(self, path: &Path) -> Vec<Diagnostic> {
        let mut command = match self {
            Self::SystemdAnalyze => {
                let mut command = Command::new("systemd-analyze");
                // Only this unit, not the ones it needs.
                command.args(["verify", "--man=no", "--recursive-errors=no"]);
                if path.components().any(|part| part == Component::Normal("user".as_ref())) {
                    command.arg("--user");
                }
                command
            }
            Self::DesktopFileValidate => Command::new("desktop-file-validate"),
        };
        let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
        let Ok(output) = command.arg(path).env("LC_ALL", "C").stdin(Stdio::null()).output() else { return Vec::new() };
        // One writes to stderr, the other to stdout.
        let report = [output.stdout, output.stderr].concat();
        self.parse(&String::from_utf8_lossy(&report), path, &text)
    }

    fn parse(self, report: &str, path: &Path, text: &str) -> Vec<Diagnostic> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let parse_line = |line: &str| match self {
            Self::SystemdAnalyze => systemd_problem(line, &path.to_string_lossy(), &name, text),
            Self::DesktopFileValidate => desktop_problem(line, text),
        };
        report.lines().filter_map(parse_line).collect()
    }

    fn name(self) -> &'static str {
        match self {
            Self::SystemdAnalyze => "systemd-analyze",
            Self::DesktopFileValidate => "desktop-file-validate",
        }
    }
}

/// `/full/path/a.service:3: message` or, about all of it, `a.service: message`.
fn systemd_problem(report: &str, path: &str, name: &str, text: &str) -> Option<Diagnostic> {
    let checker = Checker::SystemdAnalyze;
    if let Some((number, message)) = report.strip_prefix(path).and_then(|rest| rest.strip_prefix(':')?.split_once(": ")) {
        let line = number.parse::<usize>().ok()?.checked_sub(1)?;
        return Some(problem(checker, text, line, DiagnosticSeverity::WARNING, message));
    }
    let message = report.strip_prefix(name)?.strip_prefix(": ")?;
    // A program that will only be installed later isn't a mistake.
    if let Some(command) = message.strip_prefix("Command ").and_then(|rest| rest.split_once(" is not executable")).map(|(command, _)| command) {
        let line = text.lines().position(|line| line.starts_with("Exec") && line.contains(command)).unwrap_or(0);
        return Some(problem(checker, text, line, DiagnosticSeverity::INFORMATION, message));
    }
    Some(problem(checker, text, 0, DiagnosticSeverity::ERROR, message))
}

/// `a.desktop: error: message`, with the names it's about in quotes.
fn desktop_problem(report: &str, text: &str) -> Option<Diagnostic> {
    let (severity, message) = [("error", DiagnosticSeverity::ERROR), ("warning", DiagnosticSeverity::WARNING), ("hint", DiagnosticSeverity::HINT)]
        .into_iter()
        .find_map(|(word, severity)| Some((severity, report.split_once(&format!(": {word}: "))?.1)))?;
    let quoted = |before: &str| message.split_once(&format!("{before} \""))?.1.split_once('"').map(|(name, _)| name);
    let group = quoted("group").map(|group| format!("[{group}]"));
    let start = group.and_then(|group| text.lines().position(|line| line.trim_end() == group)).unwrap_or(0);
    let is_key = |line: &str, key: &str| line.split_once('=').is_some_and(|(name, _)| name.trim_end() == key);
    let line = quoted("key")
        .and_then(|key| text.lines().skip(start + 1).take_while(|line| !line.starts_with('[')).position(|line| is_key(line, key)))
        .map_or(start, |offset| start + 1 + offset);
    Some(problem(Checker::DesktopFileValidate, text, line, severity, message))
}

/// A problem with the whole of `line`.
fn problem(checker: Checker, text: &str, line: usize, severity: DiagnosticSeverity, message: &str) -> Diagnostic {
    let end = text.lines().nth(line).unwrap_or_default().trim_end().encode_utf16().count();
    let at = |character: usize| Position { line: line as u32, character: character as u32 };
    Diagnostic {
        range: Range { start: at(0), end: at(end) },
        severity: Some(severity),
        source: Some(checker.name().into()),
        message: message.into(),
        ..Diagnostic::default()
    }
}

#[cfg(test)]
#[path = "tests/file_check.rs"]
mod tests;
