use super::*;

fn found(checker: Checker, report: &str, path: &str, text: &str) -> Vec<(u32, u32, DiagnosticSeverity)> {
    let problems = checker.parse(report, Path::new(path), text);
    problems.into_iter().map(|p| (p.range.start.line, p.range.end.character, p.severity.unwrap())).collect()
}

#[test]
fn only_files_the_checkers_know() {
    let find = |path: &str, text: &str| Checker::find(Path::new(path), text);
    assert_eq!(find("a.service", "# x\n[Unit]\n"), Some(Checker::SystemdAnalyze));
    assert_eq!(find("a.desktop", ""), Some(Checker::DesktopFileValidate));
    assert_eq!(find("tool.path", "/usr/bin\n"), None);
    assert_eq!(find("a.network", "[Match]\n"), None);
    assert_eq!(find("Makefile", ""), None);
}

#[test]
fn places_systemd_messages() {
    let text = "[Unit]\nBogus=1\n\n[Service]\nExecStart=nope --a\n";
    let report = "/etc/x/a.service:2: Unknown key 'Bogus' in section [Unit], ignoring.\n\
        /etc/x/other.service:1: Something\n\
        other.service: Something\n\
        a.service: Command nope is not executable: No such file or directory\n\
        a.service: Service has no ExecStart=. Refusing.\n\
        Unit a.service has a bad unit file setting.\n";
    assert_eq!(
        found(Checker::SystemdAnalyze, report, "/etc/x/a.service", text),
        [(1, 7, DiagnosticSeverity::WARNING), (4, 18, DiagnosticSeverity::INFORMATION), (0, 6, DiagnosticSeverity::ERROR)]
    );
}

#[test]
fn places_desktop_entry_messages_in_the_right_group() {
    let text = "[Desktop Entry]\nNme=x\nExec=a\n\n[Desktop Action new]\nExec=b\n";
    let report = "a.desktop: error: file contains key \"Nme\" in group \"Desktop Entry\", but keys extending the format should start with \"X-\"\n\
        a.desktop: hint: value \"b\" for key \"Exec\" in group \"Desktop Action new\" is odd\n\
        a.desktop: error: required key \"Name\" in group \"Desktop Entry\" is not present\n";
    assert_eq!(
        found(Checker::DesktopFileValidate, report, "/x/a.desktop", text),
        [(1, 5, DiagnosticSeverity::ERROR), (5, 6, DiagnosticSeverity::HINT), (0, 15, DiagnosticSeverity::ERROR)]
    );
}

/// `cargo test -p devscribe-core -- --ignored real_checkers`
#[test]
#[ignore = "needs systemd and desktop-file-utils"]
fn real_checkers_report() {
    let files = [("a.service", "[Unit]\nBogus=1\n[Service]\nExecStart=/bin/true\n", 1), ("a.desktop", "[Desktop Entry]\nType=Application\nName=a\nExec=a\nNme=x\n", 4)];
    let dir = crate::web_project::tests::TempDir::new("real-checkers", &files.map(|(name, text, _)| (name, text)));
    for (name, text, line) in files {
        let path = dir.0.join(name);
        let problems = Checker::find(&path, text).unwrap().run(&path);
        assert_eq!(problems.iter().map(|p| p.range.start.line).collect::<Vec<_>>(), [line], "{problems:?}");
    }
}
