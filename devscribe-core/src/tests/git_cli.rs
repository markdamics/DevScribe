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
