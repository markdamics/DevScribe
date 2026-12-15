//! Launching the user's *default* terminal emulator — for the sidebar's
//! "Open terminal" button (`launch_in_dir`) and the chat panel's
//! "/design-login" helper (`launch_running`).
//!
//! On Linux there's no single "default terminal" setting, so this follows
//! the same lookup order the desktop's own tooling does, stopping at the
//! first configured terminal that's actually installed:
//!
//! 1. `xdg-terminal-exec` on `PATH` — the freedesktop default-terminal
//!    launcher, which itself honors `xdg-terminals.list`.
//! 2. `xdg-terminals.list` read directly (desktop-specific
//!    `<desktop>-xdg-terminals.list` first), resolving each listed desktop
//!    ID to its `.desktop` file's `Exec` line — so the choice still wins
//!    when the `xdg-terminal-exec` script itself isn't installed.
//! 3. `$TERMINAL`.
//! 4. GNOME's `org.gnome.desktop.default-applications.terminal exec`.
//! 5. KDE's `kdeglobals` `TerminalApplication`.
//! 6. Debian's `x-terminal-emulator` alternative.
//! 7. A last-resort list of common emulators.
//!
//! macOS opens Terminal.app via `open`, Windows goes through `start`
//! (which honors Windows 11's "default terminal application" setting).

use std::path::Path;
#[cfg(all(unix, not(target_os = "macos")))]
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Opens the default terminal with its shell rooted at `dir`. Returns
/// whether some terminal actually spawned.
pub fn launch_in_dir(dir: &Path) -> bool {
    platform::launch(Some(dir), None)
}

/// Opens the default terminal running `program` (e.g. `claude`). Returns
/// whether some terminal actually spawned.
pub fn launch_running(program: &str) -> bool {
    platform::launch(None, Some(program))
}

/// Spawns detached (null stdio) and reaps the child on a background thread
/// so short-lived launchers (`gnome-terminal`'s client, `open`, `start`)
/// don't linger as zombies.
fn spawn_detached(mut cmd: Command) -> bool {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    match cmd.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub fn launch(dir: Option<&Path>, program: Option<&str>) -> bool {
        match program {
            Some(program) => {
                let mut cmd = Command::new("osascript");
                cmd.args(["-e", &format!("tell application \"Terminal\" to do script \"{program}\""), "-e", "tell application \"Terminal\" to activate"]);
                spawn_detached(cmd)
            }
            None => {
                let mut cmd = Command::new("open");
                cmd.args(["-a", "Terminal"]);
                if let Some(dir) = dir {
                    cmd.arg(dir);
                }
                spawn_detached(cmd)
            }
        }
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    pub fn launch(dir: Option<&Path>, program: Option<&str>) -> bool {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", "start", ""]);
        if let Some(dir) = dir {
            cmd.arg("/D").arg(dir);
        }
        match program {
            Some(program) => cmd.args(["cmd", "/K", program]),
            None => cmd.arg("cmd"),
        };
        spawn_detached(cmd)
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use super::*;

    pub fn launch(dir: Option<&Path>, program: Option<&str>) -> bool {
        let mut seen: Vec<Vec<String>> = Vec::new();
        for candidate in candidates() {
            if candidate.is_empty() || seen.contains(&candidate) || !on_path(&candidate[0]) {
                continue;
            }
            let mut cmd = Command::new(&candidate[0]);
            cmd.args(&candidate[1..]).args(launch_args(&candidate[0], dir, program));
            if let Some(dir) = dir {
                cmd.current_dir(dir);
            }
            if spawn_detached(cmd) {
                return true;
            }
            seen.push(candidate);
        }
        false
    }

    /// Every terminal command line to try, most-preferred first. Lazy so
    /// the `gsettings` probe only runs when nothing earlier matched.
    fn candidates() -> impl Iterator<Item = Vec<String>> {
        let env = Env::from_process();
        let list_env = env.clone();
        let kde_env = env.clone();
        std::iter::once(vec!["xdg-terminal-exec".to_string()])
            .chain(std::iter::once_with(move || terminals_list_entries(&list_env)).flatten())
            .chain(std::env::var("TERMINAL").ok().map(|t| split_exec(&t)))
            .chain(std::iter::once_with(gnome_terminal).flatten())
            .chain(std::iter::once_with(move || kde_terminal(&kde_env)).flatten())
            .chain(
                ["x-terminal-emulator", "kitty", "foot", "ghostty", "wezterm", "alacritty", "konsole", "gnome-terminal", "ptyxis", "kgx", "xfce4-terminal", "xterm"]
                    .into_iter()
                    .map(|t| vec![t.to_string()]),
            )
    }

    /// Extra arguments for `terminal` (a program name or path): a working
    /// directory flag for terminals that don't reliably inherit the spawn's
    /// cwd (single-instance/server-based ones), then the per-emulator
    /// "run this command" syntax.
    pub(super) fn launch_args(terminal: &str, dir: Option<&Path>, program: Option<&str>) -> Vec<String> {
        let name = Path::new(terminal).file_name().and_then(|n| n.to_str()).unwrap_or(terminal);
        let mut args = Vec::new();
        if let Some(dir) = dir {
            let dir = dir.display().to_string();
            match name {
                "kitty" => args.extend(["--directory".to_string(), dir]),
                "konsole" => args.extend(["--workdir".to_string(), dir]),
                "gnome-terminal" | "ptyxis" | "kgx" => args.push(format!("--working-directory={dir}")),
                "wezterm" => args.extend(["start".to_string(), "--cwd".to_string(), dir]),
                _ => {}
            }
        }
        if let Some(program) = program {
            match name {
                "xdg-terminal-exec" | "kitty" | "foot" => {}
                "gnome-terminal" | "ptyxis" | "kgx" => args.push("--".to_string()),
                "wezterm" if dir.is_some() => args.push("--".to_string()),
                "wezterm" => args.extend(["start".to_string(), "--".to_string()]),
                "xfce4-terminal" => args.push("-x".to_string()),
                _ => args.push("-e".to_string()),
            }
            args.push(program.to_string());
        }
        args
    }

    fn on_path(program: &str) -> bool {
        if program.contains('/') {
            return Path::new(program).is_file();
        }
        std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|p| p.join(program).is_file()))
    }

    /// The XDG base-directory environment, captured once so the lookups
    /// below are testable against a fake tree.
    #[derive(Clone)]
    pub(super) struct Env {
        pub config_dirs: Vec<PathBuf>,
        pub data_dirs: Vec<PathBuf>,
        pub desktops: Vec<String>,
    }

    impl Env {
        fn from_process() -> Self {
            let home = dirs::home_dir().unwrap_or_default();
            let var_dirs = |name: &str, default: &str| -> Vec<PathBuf> {
                let value = std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string());
                value.split(':').filter(|s| !s.is_empty()).map(PathBuf::from).collect()
            };
            let mut config_dirs = vec![std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"))];
            config_dirs.extend(var_dirs("XDG_CONFIG_DIRS", "/etc/xdg"));
            let mut data_dirs = vec![std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"))];
            data_dirs.extend(var_dirs("XDG_DATA_DIRS", "/usr/local/share:/usr/share"));
            let desktops = std::env::var("XDG_CURRENT_DESKTOP")
                .unwrap_or_default()
                .split(':')
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase)
                .collect();
            Env { config_dirs, data_dirs, desktops }
        }
    }

    /// Terminal command lines from every `xdg-terminals.list` in
    /// precedence order (per config dir: desktop-specific lists, then the
    /// generic one), each desktop ID resolved to its `Exec` line.
    pub(super) fn terminals_list_entries(env: &Env) -> Vec<Vec<String>> {
        let mut out = Vec::new();
        for dir in &env.config_dirs {
            let names = env.desktops.iter().map(|d| format!("{d}-xdg-terminals.list")).chain(std::iter::once("xdg-terminals.list".to_string()));
            for name in names {
                let Ok(contents) = std::fs::read_to_string(dir.join(name)) else {
                    continue;
                };
                for line in contents.lines() {
                    let line = line.trim();
                    // Comments, and `+`/`-`/`/` directive lines some
                    // implementations accept, aren't desktop IDs.
                    if line.is_empty() || line.starts_with(['#', '+', '-', '/']) {
                        continue;
                    }
                    let id = line.split(':').next().unwrap_or(line);
                    if let Some(exec) = desktop_exec(env, id) {
                        out.push(exec);
                    }
                }
            }
        }
        out
    }

    /// The `[Desktop Entry]` `Exec` line of desktop ID `id`, tokenized with
    /// field codes (`%f`, `%U`, …) dropped.
    fn desktop_exec(env: &Env, id: &str) -> Option<Vec<String>> {
        let contents = env.data_dirs.iter().find_map(|d| std::fs::read_to_string(d.join("applications").join(id)).ok())?;
        let mut in_entry = false;
        for line in contents.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
            } else if in_entry && let Some(exec) = line.strip_prefix("Exec=") {
                let tokens = split_exec(exec);
                return (!tokens.is_empty()).then_some(tokens);
            }
        }
        None
    }

    /// Splits a desktop-entry-style command line on whitespace, honoring
    /// double quotes and backslash escapes, and drops `%x` field codes.
    pub(super) fn split_exec(exec: &str) -> Vec<String> {
        let mut tokens = Vec::new();
        let mut current = String::new();
        let mut has_token = false;
        let mut in_quotes = false;
        let mut chars = exec.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => {
                    in_quotes = !in_quotes;
                    has_token = true;
                }
                '\\' => {
                    if let Some(next) = chars.next() {
                        current.push(next);
                        has_token = true;
                    }
                }
                c if c.is_whitespace() && !in_quotes => {
                    if has_token {
                        tokens.push(std::mem::take(&mut current));
                        has_token = false;
                    }
                }
                c => {
                    current.push(c);
                    has_token = true;
                }
            }
        }
        if has_token {
            tokens.push(current);
        }
        tokens.retain(|t| !(t.len() == 2 && t.starts_with('%')));
        tokens
    }

    fn gnome_terminal() -> Option<Vec<String>> {
        let output = Command::new("gsettings")
            .args(["get", "org.gnome.desktop.default-applications.terminal", "exec"])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let value = String::from_utf8(output.stdout).ok()?;
        let value = value.trim().trim_matches('\'');
        (!value.is_empty()).then(|| split_exec(value))
    }

    fn kde_terminal(env: &Env) -> Option<Vec<String>> {
        let contents = env.config_dirs.iter().find_map(|d| std::fs::read_to_string(d.join("kdeglobals")).ok())?;
        let mut in_general = false;
        for line in contents.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_general = line == "[General]";
            } else if in_general && let Some(value) = line.strip_prefix("TerminalApplication=") {
                let tokens = split_exec(value);
                return (!tokens.is_empty()).then_some(tokens);
            }
        }
        None
    }
}

#[cfg(all(test, unix, not(target_os = "macos")))]
mod tests {
    use super::platform::*;
    use std::path::Path;

    #[test]
    fn split_exec_handles_quotes_and_field_codes() {
        assert_eq!(split_exec("kitty --single-instance %U"), vec!["kitty", "--single-instance"]);
        assert_eq!(split_exec(r#""/opt/My Term/term" -x "a b""#), vec!["/opt/My Term/term", "-x", "a b"]);
        assert_eq!(split_exec("  "), Vec::<String>::new());
    }

    #[test]
    fn launch_args_per_terminal() {
        let dir = Path::new("/p");
        assert_eq!(launch_args("kitty", Some(dir), None), vec!["--directory", "/p"]);
        assert_eq!(launch_args("/usr/bin/konsole", Some(dir), None), vec!["--workdir", "/p"]);
        assert_eq!(launch_args("alacritty", Some(dir), None), Vec::<String>::new());
        assert_eq!(launch_args("kitty", None, Some("claude")), vec!["claude"]);
        assert_eq!(launch_args("gnome-terminal", None, Some("claude")), vec!["--", "claude"]);
        assert_eq!(launch_args("wezterm", None, Some("claude")), vec!["start", "--", "claude"]);
        assert_eq!(launch_args("xterm", None, Some("claude")), vec!["-e", "claude"]);
        assert_eq!(launch_args("xdg-terminal-exec", None, Some("claude")), vec!["claude"]);
    }

    #[test]
    fn terminals_list_resolves_desktop_entries_in_order() {
        let root = std::env::temp_dir().join(format!("devscribe-term-test-{}", std::process::id()));
        let config = root.join("config");
        let data = root.join("data");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::create_dir_all(data.join("applications")).unwrap();
        std::fs::write(config.join("hyprland-xdg-terminals.list"), "# mine\nfoot.desktop\n").unwrap();
        std::fs::write(config.join("xdg-terminals.list"), "missing.desktop\nkitty.desktop:new-window\n").unwrap();
        std::fs::write(data.join("applications/foot.desktop"), "[Desktop Entry]\nExec=foot\n[Desktop Action x]\nExec=nope\n").unwrap();
        std::fs::write(data.join("applications/kitty.desktop"), "[Desktop Entry]\nName=kitty\nExec=kitty %U\n").unwrap();

        let env = Env { config_dirs: vec![config], data_dirs: vec![data], desktops: vec!["hyprland".into()] };
        assert_eq!(terminals_list_entries(&env), vec![vec!["foot".to_string()], vec!["kitty".to_string()]]);
        let _ = std::fs::remove_dir_all(root);
    }
}
