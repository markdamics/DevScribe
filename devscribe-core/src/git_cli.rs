//! The index-writing and history-reading git operations `git.rs`'s
//! read-only `gix` wrapper deliberately doesn't do: line blame and staging
//! or unstaging a file or a single hunk. These shell out to the `git` CLI,
//! the same way gitsigns.nvim does: `gix` has no stable index writer, and
//! a hunk stage is exactly `git apply --cached` of one hunk's patch.
//!
//! Every operation is async (`async_process`) so the UI thread never waits
//! on a subprocess; the pure parsing halves (`parse_blame`, `parse_hunks`,
//! `hunk_at_line`) are split out so they can be tested without a repo.
use std::path::{Path, PathBuf};

use futures::io::AsyncWriteExt;

/// One line's `git blame --porcelain` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// Abbreviated (8-char) commit id; `None` for a line that isn't
    /// committed yet (porcelain reports the all-zero id for those).
    pub commit: Option<String>,
    pub author: String,
    /// `author-time`, seconds since the Unix epoch.
    pub author_time: i64,
    pub summary: String,
}

impl BlameLine {
    /// gitsigns' current-line blame format: `author, 3 days ago · summary`.
    pub fn describe(&self, now_unix: i64) -> String {
        match &self.commit {
            None => "Not committed yet".to_string(),
            Some(id) => format!("{}, {} \u{b7} {} ({id})", self.author, relative_time(now_unix - self.author_time), self.summary),
        }
    }
}

/// `seconds` as a coarse "N units ago", like git's own `--date=relative`.
pub fn relative_time(seconds: i64) -> String {
    let s = seconds.max(0);
    let (n, unit) = match s {
        0..60 => return "just now".to_string(),
        60..3_600 => (s / 60, "minute"),
        3_600..86_400 => (s / 3_600, "hour"),
        86_400..2_592_000 => (s / 86_400, "day"),
        2_592_000..31_536_000 => (s / 2_592_000, "month"),
        _ => (s / 31_536_000, "year"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

/// Parses one `git blame --porcelain -L n,n` record.
pub fn parse_blame(porcelain: &str) -> Option<BlameLine> {
    let mut lines = porcelain.lines();
    let sha = lines.next()?.split_whitespace().next()?;
    let mut author = String::new();
    let mut author_time = 0;
    let mut summary = String::new();
    for line in lines {
        if let Some(v) = line.strip_prefix("author ") {
            author = v.to_string();
        } else if let Some(v) = line.strip_prefix("author-time ") {
            author_time = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("summary ") {
            summary = v.to_string();
        }
    }
    let uncommitted = sha.chars().all(|c| c == '0');
    Some(BlameLine { commit: (!uncommitted).then(|| sha.chars().take(8).collect()), author, author_time, summary })
}

/// One `@@ -a,b +c,d @@` hunk of a `-U0` diff, with its patch text (the
/// `@@` line and every `-`/`+` line under it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HunkPatch {
    /// 1-based first line on the new side.
    pub new_start: usize,
    /// Lines on the new side; `0` for a pure deletion, which then sits
    /// *after* `new_start`.
    pub new_len: usize,
    pub text: String,
}

/// Splits a single-file `git diff -U0` into its file header (`diff --git`
/// through `+++`) and hunks. `None` when there's no change at all.
pub fn parse_hunks(diff: &str) -> Option<(String, Vec<HunkPatch>)> {
    let mut header = String::new();
    let mut hunks: Vec<HunkPatch> = Vec::new();
    for line in diff.split_inclusive('\n') {
        if let Some(rest) = line.strip_prefix("@@ ") {
            let new = rest.split_whitespace().find(|t| t.starts_with('+'))?;
            let mut parts = new[1..].splitn(2, ',');
            let new_start = parts.next()?.parse().ok()?;
            let new_len = parts.next().map_or(Some(1), |n| n.parse().ok())?;
            hunks.push(HunkPatch { new_start, new_len, text: line.to_string() });
        } else if let Some(hunk) = hunks.last_mut() {
            hunk.text.push_str(line);
        } else {
            header.push_str(line);
        }
    }
    (!hunks.is_empty()).then_some((header, hunks))
}

/// The hunk covering 1-based `line` on the new side. A pure deletion
/// (`new_len == 0`) has no lines of its own, so it claims the line it sits
/// after and the one after that, which is where the gutter marks it.
pub fn hunk_at_line(hunks: &[HunkPatch], line: usize) -> Option<&HunkPatch> {
    hunks.iter().find(|h| {
        if h.new_len == 0 {
            line == h.new_start || line == h.new_start + 1
        } else {
            (h.new_start..h.new_start + h.new_len).contains(&line)
        }
    })
}

async fn git(root: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    async_process::Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .await
        .map_err(|e| format!("couldn't run git: {e}"))
}

fn stderr_of(out: &std::process::Output) -> String {
    let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if msg.is_empty() { "git failed".to_string() } else { msg }
}

fn rel(root: &Path, path: &Path) -> PathBuf {
    path.strip_prefix(root).unwrap_or(path).to_path_buf()
}

/// Blame for 1-based `line` of `path` as it stands in the working tree.
pub async fn blame_line(root: PathBuf, path: PathBuf, line: usize) -> Result<BlameLine, String> {
    let rel = rel(&root, &path);
    let range = format!("{line},{line}");
    let rel_s = rel.to_string_lossy();
    let out = git(&root, &["blame", "--porcelain", "-L", &range, "--", &rel_s]).await?;
    if !out.status.success() {
        return Err(stderr_of(&out));
    }
    parse_blame(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| "no blame for this line".to_string())
}

async fn apply_cached(root: &Path, patch: &str, reverse: bool) -> Result<(), String> {
    let mut args = vec!["apply", "--cached", "--unidiff-zero", "--whitespace=nowarn"];
    if reverse {
        args.push("--reverse");
    }
    args.push("-");
    let mut child = async_process::Command::new("git")
        .current_dir(root)
        .args(&args)
        .stdin(async_process::Stdio::piped())
        .stdout(async_process::Stdio::null())
        .stderr(async_process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't run git: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(patch.as_bytes()).await.map_err(|e| e.to_string())?;
        stdin.close().await.map_err(|e| e.to_string())?;
    }
    let out = child.output().await.map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(stderr_of(&out)) }
}

/// gitsigns' `stage_hunk` / `undo_stage_hunk` in one: stages the unstaged
/// hunk under 1-based `line`, or — when that line has nothing unstaged but
/// a staged hunk covers it — unstages that one instead. Returns what it did.
pub async fn toggle_stage_hunk(root: PathBuf, path: PathBuf, line: usize) -> Result<String, String> {
    let rel = rel(&root, &path);
    let rel_s = rel.to_string_lossy().to_string();
    let unstaged = git(&root, &["diff", "-U0", "--no-color", "--no-ext-diff", "--", &rel_s]).await?;
    if let Some((header, hunks)) = parse_hunks(&String::from_utf8_lossy(&unstaged.stdout))
        && let Some(hunk) = hunk_at_line(&hunks, line)
    {
        apply_cached(&root, &format!("{header}{}", hunk.text), false).await?;
        return Ok(format!("Staged hunk at line {line}"));
    }
    let staged = git(&root, &["diff", "--cached", "-U0", "--no-color", "--no-ext-diff", "--", &rel_s]).await?;
    if let Some((header, hunks)) = parse_hunks(&String::from_utf8_lossy(&staged.stdout))
        && let Some(hunk) = hunk_at_line(&hunks, line)
    {
        apply_cached(&root, &format!("{header}{}", hunk.text), true).await?;
        return Ok(format!("Unstaged hunk at line {line}"));
    }
    Err(format!("No change at line {line}"))
}

/// gitsigns' `stage_buffer` / `reset_buffer_index`: stages the whole file
/// when it has unstaged changes (or is untracked), otherwise unstages it.
pub async fn toggle_stage_file(root: PathBuf, path: PathBuf) -> Result<String, String> {
    let rel = rel(&root, &path);
    let rel_s = rel.to_string_lossy().to_string();
    let name = rel.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| rel_s.clone());
    let status = git(&root, &["status", "--porcelain", "--", &rel_s]).await?;
    let line = String::from_utf8_lossy(&status.stdout).lines().next().unwrap_or("").to_string();
    // Porcelain `XY`: `Y` is the worktree column, `??` an untracked file.
    let worktree_dirty = line.starts_with("??") || line.chars().nth(1).is_some_and(|c| c != ' ');
    if worktree_dirty {
        let out = git(&root, &["add", "--", &rel_s]).await?;
        return if out.status.success() { Ok(format!("Staged {name}")) } else { Err(stderr_of(&out)) };
    }
    if line.is_empty() {
        return Err(format!("{name} has no changes"));
    }
    let out = git(&root, &["reset", "-q", "--", &rel_s]).await?;
    if out.status.success() { Ok(format!("Unstaged {name}")) } else { Err(stderr_of(&out)) }
}

#[cfg(test)]
#[path = "tests/git_cli.rs"]
mod tests;

/// Like `git`, but never waits on a credential prompt: there's no terminal
/// to answer one, so a push/pull that needs credentials fails fast with
/// git's own message instead of hanging.
async fn git_noninteractive(root: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    async_process::Command::new("git")
        .current_dir(root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(async_process::Stdio::null())
        .output()
        .await
        .map_err(|e| format!("couldn't run git: {e}"))
}

/// Local branch names, in git's own (alphabetical) order.
pub async fn list_branches(root: PathBuf) -> Result<Vec<String>, String> {
    let out = git(&root, &["branch", "--format=%(refname:short)"]).await?;
    if !out.status.success() {
        return Err(stderr_of(&out));
    }
    Ok(parse_branch_list(&String::from_utf8_lossy(&out.stdout)))
}

pub fn parse_branch_list(stdout: &str) -> Vec<String> {
    stdout.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('(')).map(str::to_string).collect()
}

pub async fn switch_branch(root: PathBuf, branch: String) -> Result<String, String> {
    let out = git(&root, &["switch", &branch]).await?;
    if !out.status.success() {
        return Err(stderr_of(&out));
    }
    Ok(format!("Switched to {branch}"))
}

/// `git pull --ff-only` — never creates a merge commit behind the user's back.
pub async fn pull(root: PathBuf) -> Result<String, String> {
    let out = git_noninteractive(&root, &["pull", "--ff-only"]).await?;
    if !out.status.success() {
        return Err(stderr_of(&out));
    }
    Ok("Pulled from upstream".to_string())
}

pub async fn push(root: PathBuf) -> Result<String, String> {
    let out = git_noninteractive(&root, &["push"]).await?;
    if !out.status.success() {
        return Err(stderr_of(&out));
    }
    Ok("Pushed to upstream".to_string())
}

/// `git commit`. With `all`, everything in the working tree goes in, new
/// files included; otherwise just what's staged.
pub async fn commit(root: PathBuf, message: String, all: bool) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("Write a commit message first".to_string());
    }
    if all {
        // `add -A` would mark conflicts as resolved, markers and all.
        let unmerged = git(&root, &["diff", "--name-only", "--diff-filter=U"]).await?;
        if !unmerged.stdout.is_empty() {
            return Err("Resolve the merge conflicts and stage those files first".to_string());
        }
        let out = git(&root, &["add", "-A"]).await?;
        if !out.status.success() {
            return Err(stderr_of(&out));
        }
    }
    let out = git_noninteractive(&root, &["commit", "-q", "-m", message.trim()]).await?;
    if !out.status.success() {
        // "nothing to commit" goes to stdout, a failing hook's reason to
        // either.
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Err(if out.stderr.is_empty() && !stdout.is_empty() { stdout } else { stderr_of(&out) });
    }
    let id = git(&root, &["log", "-1", "--format=%h"]).await?;
    let subject = message.trim().lines().next().unwrap_or_default();
    Ok(format!("Committed {} {subject}", String::from_utf8_lossy(&id.stdout).trim()))
}

/// One commit that changed a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCommit {
    pub id: String,
    pub author: String,
    /// Seconds since the Unix epoch.
    pub time: i64,
    pub summary: String,
    /// What the file was called then, relative to the repository.
    pub path: String,
}

/// How many commits `file_history` returns at most.
pub const MAX_HISTORY: usize = 300;

/// The commits that changed `path`, newest first, followed across renames.
pub async fn file_history(root: PathBuf, path: PathBuf) -> Result<Vec<FileCommit>, String> {
    let rel_s = rel(&root, &path).to_string_lossy().to_string();
    let limit = format!("-n{MAX_HISTORY}");
    let args = [
        "-c",
        "core.quotePath=false",
        "log",
        "--follow",
        &limit,
        "--name-only",
        "--format=%x1e%H%x1f%an%x1f%at%x1f%s",
        "--",
        &rel_s,
    ];
    let out = git(&root, &args).await?;
    if !out.status.success() {
        return Err(stderr_of(&out));
    }
    Ok(parse_history(&String::from_utf8_lossy(&out.stdout), &rel_s))
}

pub fn parse_history(stdout: &str, path: &str) -> Vec<FileCommit> {
    let mut current = path.to_string();
    stdout
        .split('\u{1e}')
        .filter_map(|record| {
            let (header, names) = record.split_once('\n').unwrap_or((record, ""));
            let mut fields = header.split('\u{1f}');
            let (id, author) = (fields.next()?, fields.next()?);
            let time = fields.next()?.parse().ok()?;
            let summary = fields.next()?.to_string();
            // Merges list no names; the file is still called what it was.
            if let Some(name) = names.lines().map(str::trim_end).find(|l| !l.is_empty()) {
                current = name.to_string();
            }
            Some(FileCommit { id: id.to_string(), author: author.to_string(), time, summary, path: current.clone() })
        })
        .collect()
}

/// What `commit` changed in its file, as a patch.
pub async fn commit_patch(root: PathBuf, commit: FileCommit) -> Result<String, String> {
    let args = ["log", "-1", "--follow", "-p", "-m", "--first-parent", "--no-color", "--no-ext-diff", "--format=", &commit.id, "--", &commit.path];
    let out = git(&root, &args).await?;
    if !out.status.success() {
        return Err(stderr_of(&out));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The file's whole text as of `commit`.
pub async fn file_at(root: PathBuf, commit: FileCommit) -> Result<String, String> {
    let out = git(&root, &["show", &format!("{}:{}", commit.id, commit.path)]).await?;
    if !out.status.success() {
        return Err(stderr_of(&out));
    }
    crate::encoding::decode_detected(out.stdout).map(|(text, _)| text).map_err(|err| err.to_string())
}
