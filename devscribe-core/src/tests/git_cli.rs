use super::*;

#[test]
fn parse_blame_reads_a_committed_line() {
    let porcelain = "1234567890abcdef1234567890abcdef12345678 3 3 1\nauthor Ada\nauthor-mail <a@x>\nauthor-time 1700000000\nsummary Fix the thing\nfilename a.rs\n\tlet x = 1;\n";
    let b = parse_blame(porcelain).unwrap();
    assert_eq!(b.commit.as_deref(), Some("12345678"));
    assert_eq!(b.author, "Ada");
    assert_eq!(b.summary, "Fix the thing");
    assert_eq!(b.describe(1700000000 + 3 * 86_400), "Ada, 3 days ago \u{b7} Fix the thing (12345678)");
}

#[test]
fn parse_blame_marks_uncommitted_lines() {
    let porcelain = "0000000000000000000000000000000000000000 1 1 1\nauthor Not Committed Yet\nauthor-time 0\nsummary Version of a.rs from a.rs\n";
    assert_eq!(parse_blame(porcelain).unwrap().describe(0), "Not committed yet");
}

#[test]
fn relative_time_uses_singular_and_plural_units() {
    assert_eq!(relative_time(5), "just now");
    assert_eq!(relative_time(60), "1 minute ago");
    assert_eq!(relative_time(7_200), "2 hours ago");
    assert_eq!(relative_time(400 * 86_400), "1 year ago");
}

const DIFF: &str = "diff --git a/f.txt b/f.txt\nindex 1..2 100644\n--- a/f.txt\n+++ b/f.txt\n@@ -2 +2 @@\n-two\n+TWO\n@@ -5,0 +6,2 @@\n+six\n+seven\n@@ -9 +10,0 @@\n-nine\n";

#[test]
fn parse_hunks_splits_header_and_hunks() {
    let (header, hunks) = parse_hunks(DIFF).unwrap();
    assert!(header.starts_with("diff --git") && header.ends_with("+++ b/f.txt\n"));
    assert_eq!(hunks.len(), 3);
    assert_eq!((hunks[0].new_start, hunks[0].new_len), (2, 1));
    assert_eq!((hunks[1].new_start, hunks[1].new_len), (6, 2));
    assert_eq!((hunks[2].new_start, hunks[2].new_len), (10, 0));
    assert_eq!(hunks[1].text, "@@ -5,0 +6,2 @@\n+six\n+seven\n");
    assert!(parse_hunks("").is_none());
}

#[test]
fn hunk_at_line_covers_ranges_and_pure_deletions() {
    let (_, hunks) = parse_hunks(DIFF).unwrap();
    assert_eq!(hunk_at_line(&hunks, 2).map(|h| h.new_start), Some(2));
    assert_eq!(hunk_at_line(&hunks, 7).map(|h| h.new_start), Some(6));
    assert_eq!(hunk_at_line(&hunks, 8), None);
    assert_eq!(hunk_at_line(&hunks, 11).map(|h| h.new_start), Some(10), "the line after a deletion");
}

/// A scratch repository with one committed file, for the subprocess-backed
/// operations. Skipped (not failed) on a machine without `git`.
struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(tag: &str) -> Option<Self> {
        let dir = std::env::temp_dir().join(format!("devscribe-git-cli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).ok()?;
        let run = |args: &[&str]| std::process::Command::new("git").current_dir(&dir).args(args).output().ok().filter(|o| o.status.success());
        run(&["init", "-q"])?;
        run(&["config", "user.email", "t@example.com"])?;
        run(&["config", "user.name", "Tester"])?;
        std::fs::write(dir.join("f.txt"), "one\ntwo\nthree\nfour\nfive\n").ok()?;
        run(&["add", "f.txt"])?;
        run(&["commit", "-q", "-m", "init"])?;
        Some(Self { dir })
    }

    fn staged_diff(&self) -> String {
        let out = std::process::Command::new("git").current_dir(&self.dir).args(["diff", "--cached", "-U0"]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).to_string()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn toggle_stage_hunk_stages_only_the_hunk_under_the_line_then_unstages_it() {
    let Some(repo) = Repo::new("hunk") else { return };
    std::fs::write(repo.dir.join("f.txt"), "one\nTWO\nthree\nfour\nFIVE\n").unwrap();
    let path = repo.dir.join("f.txt");

    let did = futures::executor::block_on(toggle_stage_hunk(repo.dir.clone(), path.clone(), 2)).unwrap();
    assert_eq!(did, "Staged hunk at line 2");
    let staged = repo.staged_diff();
    assert!(staged.contains("+TWO") && !staged.contains("+FIVE"), "only line 2's hunk: {staged}");

    let did = futures::executor::block_on(toggle_stage_hunk(repo.dir.clone(), path.clone(), 2)).unwrap();
    assert_eq!(did, "Unstaged hunk at line 2");
    assert!(repo.staged_diff().is_empty());

    assert!(futures::executor::block_on(toggle_stage_hunk(repo.dir.clone(), path, 3)).is_err(), "nothing changed on line 3");
}

#[test]
fn toggle_stage_file_round_trips() {
    let Some(repo) = Repo::new("file") else { return };
    std::fs::write(repo.dir.join("f.txt"), "changed\n").unwrap();
    let path = repo.dir.join("f.txt");
    assert_eq!(futures::executor::block_on(toggle_stage_file(repo.dir.clone(), path.clone())).unwrap(), "Staged f.txt");
    assert!(!repo.staged_diff().is_empty());
    assert_eq!(futures::executor::block_on(toggle_stage_file(repo.dir.clone(), path)).unwrap(), "Unstaged f.txt");
    assert!(repo.staged_diff().is_empty());
}

#[test]
fn blame_line_reports_the_commit_author() {
    let Some(repo) = Repo::new("blame") else { return };
    let b = futures::executor::block_on(blame_line(repo.dir.clone(), repo.dir.join("f.txt"), 2)).unwrap();
    assert_eq!(b.author, "Tester");
    assert_eq!(b.summary, "init");
    assert!(b.commit.is_some());
}

#[test]
fn parse_branch_list_skips_blank_and_detached_lines() {
    let out = "main\n  feature/x\n(HEAD detached at 1234abc)\n\n";
    assert_eq!(crate::git_cli::parse_branch_list(out), vec!["main".to_string(), "feature/x".to_string()]);
}

fn run_git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn commit_takes_the_staged_files_or_everything() {
    let Some(repo) = Repo::new("commit") else { return };
    let dir = repo.dir.clone();
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    std::fs::write(dir.join("b.txt"), "b").unwrap();
    run_git(&dir, &["add", "a.txt"]);
    let done = futures::executor::block_on(commit(dir.clone(), "Add a\n\n# body\n".into(), false)).unwrap();
    assert!(done.starts_with("Committed ") && done.ends_with(" Add a"), "{done}");
    assert_eq!(run_git(&dir, &["log", "-1", "--format=%B"]).trim(), "Add a\n\n# body");
    assert_eq!(run_git(&dir, &["status", "--porcelain"]).trim(), "?? b.txt");
    futures::executor::block_on(commit(dir.clone(), "Add b".into(), true)).unwrap();
    assert_eq!(run_git(&dir, &["status", "--porcelain"]), "");
    assert!(futures::executor::block_on(commit(dir.clone(), "Nothing".into(), true)).is_err());
    assert!(futures::executor::block_on(commit(dir, "  ".into(), true)).is_err());
}

#[test]
fn committing_everything_refuses_unresolved_conflicts() {
    let Some(repo) = Repo::new("conflict") else { return };
    let dir = repo.dir.clone();
    let start = run_git(&dir, &["branch", "--show-current"]).trim().to_string();
    let file = dir.join("c.txt");
    std::fs::write(&file, "base\n").unwrap();
    futures::executor::block_on(commit(dir.clone(), "base".into(), true)).unwrap();
    run_git(&dir, &["switch", "-q", "-c", "other"]);
    std::fs::write(&file, "theirs\n").unwrap();
    futures::executor::block_on(commit(dir.clone(), "theirs".into(), true)).unwrap();
    run_git(&dir, &["switch", "-q", &start]);
    std::fs::write(&file, "ours\n").unwrap();
    futures::executor::block_on(commit(dir.clone(), "ours".into(), true)).unwrap();
    run_git(&dir, &["merge", "other"]);
    let error = futures::executor::block_on(commit(dir.clone(), "merge".into(), true)).unwrap_err();
    assert!(error.contains("conflicts"), "{error}");
    let changed = crate::git::Repo::open(&dir).unwrap().changed_files();
    assert_eq!(changed.iter().map(|c| c.kind).collect::<Vec<_>>(), [crate::git::ChangeKind::Conflicted]);
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(crate::conflict::find_conflicts(text.lines()).len(), 1);
}

#[test]
fn history_follows_renames_and_shows_old_versions() {
    let Some(repo) = Repo::new("history") else { return };
    let dir = repo.dir.clone();
    std::fs::write(dir.join("old name.txt"), "red\ngreen\nblue\ngrey\n").unwrap();
    futures::executor::block_on(commit(dir.clone(), "first".into(), true)).unwrap();
    run_git(&dir, &["mv", "old name.txt", "new.txt"]);
    futures::executor::block_on(commit(dir.clone(), "rename".into(), true)).unwrap();
    std::fs::write(dir.join("new.txt"), "red\nGREEN\nblue\ngrey\n").unwrap();
    futures::executor::block_on(commit(dir.clone(), "change".into(), true)).unwrap();
    let history = futures::executor::block_on(file_history(dir.clone(), dir.join("new.txt"))).unwrap();
    assert_eq!(
        history.iter().map(|c| (c.summary.as_str(), c.path.as_str())).collect::<Vec<_>>(),
        [("change", "new.txt"), ("rename", "new.txt"), ("first", "old name.txt")]
    );
    let patch = futures::executor::block_on(commit_patch(dir.clone(), history[0].clone())).unwrap();
    assert!(patch.contains("-green\n+GREEN\n"), "{patch}");
    let first = futures::executor::block_on(file_at(dir, history[2].clone())).unwrap();
    assert_eq!(first, "red\ngreen\nblue\ngrey\n");
}

#[test]
fn changed_files_know_what_is_staged() {
    let Some(repo) = Repo::new("staged") else { return };
    let dir = repo.dir.clone();
    std::fs::write(dir.join("both.txt"), "1").unwrap();
    std::fs::write(dir.join("new.txt"), "1").unwrap();
    run_git(&dir, &["add", "both.txt"]);
    std::fs::write(dir.join("both.txt"), "22").unwrap();
    let changed = crate::git::Repo::open(&dir).unwrap().changed_files();
    let flags: Vec<_> = changed.iter().map(|c| (c.path.file_name().unwrap().to_str().unwrap(), c.staged, c.unstaged)).collect();
    assert_eq!(flags, [("both.txt", true, true), ("new.txt", false, true)]);
}
