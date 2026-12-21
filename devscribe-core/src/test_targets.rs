//! Finds the tests in a file and the command that runs one of them.
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;

use crate::syntax::Language;
use crate::tasks::{Task, quote};

/// A test, and the 0-based line its name is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestTarget {
    pub line: usize,
    pub name: String,
    /// Python: the class it's in.
    pub class: Option<String>,
}

/// The tests in a file, judged from its text line by line.
pub fn find_tests<S: AsRef<str>>(language: Language, path: &Path, lines: impl Iterator<Item = S>) -> Vec<TestTarget> {
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    match language {
        Language::Rust => attributed(lines, &RUST_ATTRIBUTE, &RUST_FN),
        Language::Java => attributed(lines, &JVM_ANNOTATION, &JAVA_METHOD),
        Language::Kotlin => attributed(lines, &JVM_ANNOTATION, &KOTLIN_FN),
        Language::Python if file.starts_with("test_") || file.ends_with("_test.py") => python(lines),
        Language::JavaScript | Language::TypeScript | Language::Tsx
            if file.contains(".test.") || file.contains(".spec.") || path.components().any(|c| c.as_os_str() == "__tests__") =>
        {
            javascript(lines)
        }
        _ => Vec::new(),
    }
}

static RUST_ATTRIBUTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*#\[(?:\w+::)*(?:test|rstest|test_case)\b").unwrap());
static RUST_FN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bfn\s+(\w+)").unwrap());
static JVM_ANNOTATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*@(?:\w+\.)*(?:Test|ParameterizedTest|RepeatedTest)\b").unwrap());
static JAVA_METHOD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bvoid\s+(\w+)\s*\(").unwrap());
static KOTLIN_FN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bfun\s+(?:`([^`]+)`|(\w+))\s*\(").unwrap());

/// Functions with a marker above them (or on the same line).
fn attributed<S: AsRef<str>>(lines: impl Iterator<Item = S>, marker: &Regex, function: &Regex) -> Vec<TestTarget> {
    let mut out = Vec::new();
    let mut pending = false;
    for (line, text) in lines.enumerate() {
        let text = text.as_ref();
        pending |= marker.is_match(text);
        if pending
            && !text.trim_start().starts_with("//")
            && let Some(captures) = function.captures(text)
        {
            let name = captures.iter().skip(1).flatten().next().map(|m| m.as_str().to_string()).unwrap_or_default();
            out.push(TestTarget { line, name, class: None });
            pending = false;
        }
    }
    out
}

fn python<S: AsRef<str>>(lines: impl Iterator<Item = S>) -> Vec<TestTarget> {
    static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^class\s+(\w+)").unwrap());
    static DEF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\s*)(?:async\s+)?def\s+(test\w*)").unwrap());
    let mut out = Vec::new();
    let mut class: Option<String> = None;
    for (line, text) in lines.enumerate() {
        let text = text.as_ref();
        if let Some(captures) = CLASS.captures(text) {
            class = Some(captures[1].to_string());
        } else if let Some(captures) = DEF.captures(text) {
            if captures[1].is_empty() {
                class = None;
            }
            out.push(TestTarget { line, name: captures[2].to_string(), class: class.clone() });
        } else if text.starts_with(|c: char| !c.is_whitespace() && !"#)]}@".contains(c)) {
            class = None;
        }
    }
    out
}

fn javascript<S: AsRef<str>>(lines: impl Iterator<Item = S>) -> Vec<TestTarget> {
    static CALL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"^\s*(?:it|test|describe)(?:\.\w+)*\(\s*(?:'((?:[^'\\]|\\.)+)'|"((?:[^"\\]|\\.)+)"|`([^`$]+)`)"#).unwrap()
    });
    lines
        .enumerate()
        .filter_map(|(line, text)| {
            let captures = CALL.captures(text.as_ref())?;
            let name = captures.iter().skip(1).flatten().next()?.as_str().replace('\\', "");
            Some(TestTarget { line, name, class: None })
        })
        .collect()
}

/// The command that runs `target` from the file at `path`, or why there's
/// none. Looks for the build files between the file and `root`.
pub fn command_for(language: Language, path: &Path, root: &Path, target: &TestTarget) -> Result<Task, String> {
    let nearest = |names: &[&str]| -> Option<PathBuf> {
        path.ancestors().skip(1).take_while(|dir| dir.starts_with(root)).find(|dir| names.iter().any(|n| dir.join(n).is_file())).map(Path::to_path_buf)
    };
    let class = || path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let (command, dir) = match language {
        Language::Rust => {
            let dir = nearest(&["Cargo.toml"]).ok_or("No Cargo.toml above this file")?;
            (format!("cargo test {}", quote(&target.name)), dir)
        }
        Language::Python => {
            let dir = nearest(&["pyproject.toml", "pytest.ini", "setup.cfg", "tox.ini", "setup.py"]).unwrap_or_else(|| root.to_path_buf());
            let file = path.strip_prefix(&dir).unwrap_or(path).to_string_lossy().into_owned();
            let id = [Some(file.as_str()), target.class.as_deref(), Some(&target.name)].into_iter().flatten().collect::<Vec<_>>().join("::");
            (format!("python3 -m pytest {}", quote(&id)), dir)
        }
        Language::JavaScript | Language::TypeScript | Language::Tsx => {
            let dir = nearest(&["package.json"]).ok_or("No package.json above this file")?;
            // In a monorepo the runner is often only listed at the top.
            let manifests: Vec<String> =
                dir.ancestors().take_while(|d| d.starts_with(root)).filter_map(|d| std::fs::read_to_string(d.join("package.json")).ok()).collect();
            let uses = |name: &str| manifests.iter().any(|text| text.contains(&format!("\"{name}\"")));
            let file = quote(&path.strip_prefix(&dir).unwrap_or(path).to_string_lossy());
            // `-t` takes a regex.
            let name = quote(&regex::escape(&target.name));
            let command = if uses("vitest") {
                format!("npx --no-install vitest run {file} -t {name}")
            } else if uses("jest") || uses("react-scripts") {
                format!("npx --no-install jest {file} -t {name}")
            } else if uses("mocha") {
                format!("npx --no-install mocha {file} -g {name}")
            } else {
                return Err("No vitest, jest or mocha in package.json".to_string());
            };
            (command, dir)
        }
        Language::Java | Language::Kotlin => {
            if let Some(dir) = nearest(&["gradlew"]) {
                (format!("./gradlew test --tests {}", quote(&format!("*{}.{}", class(), target.name))), dir)
            } else if let Some(dir) = nearest(&["build.gradle", "build.gradle.kts"]) {
                (format!("gradle test --tests {}", quote(&format!("*{}.{}", class(), target.name))), dir)
            } else {
                let dir = nearest(&["pom.xml"]).ok_or("No Gradle or Maven build above this file")?;
                let maven = if dir.join("mvnw").is_file() { "./mvnw" } else { "mvn" };
                (format!("{maven} test {}", quote(&format!("-Dtest={}#{}", class(), target.name))), dir)
            }
        }
        _ => return Err("Running tests isn't supported for this language".to_string()),
    };
    Ok(Task::new(command, &dir))
}

#[cfg(test)]
#[path = "tests/test_targets.rs"]
mod tests;
