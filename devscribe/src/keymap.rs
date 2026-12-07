//! The leader-key layer: Neovim-style key sequences, typed after the
//! leader chord (`Ctrl+Space` — DevScribe isn't modal, so a bare `Space`
//! or `;` has to keep typing a space or a semicolon). This table is the one
//! source for dispatch (`resolve`), the which-key popup
//! (`continuations`) and the Shortcuts page, so the three can't drift.
//!
//! Keys are written as typed text — `"t"`, `"K"` (Shift+k), `";"` — plus
//! `"<Tab>"` / `"<S-Tab>"` for the two named keys the layer uses.

/// What a completed sequence does. Kept separate from `state::Message` so
/// the table stays a plain `const` (and testable without building `State`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaderAction {
    NewTab,
    NextTab,
    PrevTab,
    SplitOpen,
    /// Focus the pane in a direction — `true` for right/down, `false` for
    /// left/up. Only two panes exist, side by side, so `j`/`k` alias
    /// `l`/`h` rather than doing nothing.
    FocusPane(bool),
    SplitClose,
    CloseSavedTabs,
    Hover,
    SignatureHelp,
    PickFiles,
    PickGrep,
    PickDiagnostics,
    PickBuffers,
    ReopenPicker,
    ToggleDiffOverlay,
    NextHunk,
    PrevHunk,
    BlameLine,
    StageHunk,
    StageFile,
    CopyRelativePath,
    CopyAbsolutePath,
    CopySelectionMarkdown,
}

pub struct LeaderBinding {
    pub keys: &'static [&'static str],
    pub desc: &'static str,
    pub action: LeaderAction,
}

/// Prefix keys that open a group, with the label which-key shows for them.
pub const GROUPS: &[(&str, &str)] = &[
    ("t", "+tabs"),
    ("s", "+splits"),
    ("b", "+buffers"),
    (";", "+pickers"),
    ("g", "+git / lsp"),
    ("]", "+next"),
    ("[", "+previous"),
    ("y", "+yank path"),
    ("c", "+code"),
];

use LeaderAction::*;

pub const BINDINGS: &[LeaderBinding] = &[
    LeaderBinding { keys: &["t", "e"], desc: "New tab", action: NewTab },
    LeaderBinding { keys: &["<Tab>"], desc: "Next tab", action: NextTab },
    LeaderBinding { keys: &["<S-Tab>"], desc: "Previous tab", action: PrevTab },
    LeaderBinding { keys: &["s", "s"], desc: "Split window", action: SplitOpen },
    LeaderBinding { keys: &["s", "v"], desc: "Split window side by side", action: SplitOpen },
    LeaderBinding { keys: &["s", "h"], desc: "Focus left pane", action: FocusPane(false) },
    LeaderBinding { keys: &["s", "j"], desc: "Focus next pane", action: FocusPane(true) },
    LeaderBinding { keys: &["s", "k"], desc: "Focus previous pane", action: FocusPane(false) },
    LeaderBinding { keys: &["s", "l"], desc: "Focus right pane", action: FocusPane(true) },
    LeaderBinding { keys: &["s", "q"], desc: "Close split", action: SplitClose },
    LeaderBinding { keys: &["b", "d"], desc: "Close all saved tabs", action: CloseSavedTabs },
    LeaderBinding { keys: &["K"], desc: "Hover docs", action: Hover },
    LeaderBinding { keys: &["g", "K"], desc: "Signature help", action: SignatureHelp },
    LeaderBinding { keys: &[";", "f"], desc: "Find files", action: PickFiles },
    LeaderBinding { keys: &[";", "r"], desc: "Search text", action: PickGrep },
    LeaderBinding { keys: &[";", "e"], desc: "Diagnostics", action: PickDiagnostics },
    LeaderBinding { keys: &[";", ";"], desc: "Reopen last picker", action: ReopenPicker },
    LeaderBinding { keys: &["\\"], desc: "Open buffers", action: PickBuffers },
    LeaderBinding { keys: &["g", "d"], desc: "Toggle inline diff", action: ToggleDiffOverlay },
    LeaderBinding { keys: &["]", "c"], desc: "Next change", action: NextHunk },
    LeaderBinding { keys: &["[", "c"], desc: "Previous change", action: PrevHunk },
    LeaderBinding { keys: &["g", "b"], desc: "Blame line", action: BlameLine },
    LeaderBinding { keys: &["g", "h"], desc: "Stage / unstage hunk", action: StageHunk },
    LeaderBinding { keys: &["g", "s"], desc: "Stage / unstage file", action: StageFile },
    LeaderBinding { keys: &["y", "f"], desc: "Copy relative path#line", action: CopyRelativePath },
    LeaderBinding { keys: &["y", "p"], desc: "Copy absolute path#line", action: CopyAbsolutePath },
    LeaderBinding { keys: &["c", "c"], desc: "Copy selection as Markdown", action: CopySelectionMarkdown },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolve {
    /// The sequence names a binding — run it.
    Action(LeaderAction),
    /// The sequence is a strict prefix of at least one binding — wait.
    Prefix,
    /// No binding starts this way — drop the sequence.
    Unknown,
}

pub fn resolve(seq: &[String]) -> Resolve {
    if let Some(b) = BINDINGS.iter().find(|b| b.keys.len() == seq.len() && b.keys.iter().zip(seq).all(|(k, s)| k == s)) {
        return Resolve::Action(b.action);
    }
    let prefix = BINDINGS.iter().any(|b| b.keys.len() > seq.len() && b.keys.iter().zip(seq).all(|(k, s)| k == s));
    if prefix { Resolve::Prefix } else { Resolve::Unknown }
}

/// What which-key lists after `seq`: each possible next key with either
/// its binding's description or, for a key that opens a group, the
/// group's label. Table order, one entry per distinct next key.
pub fn continuations(seq: &[String]) -> Vec<(&'static str, &'static str)> {
    let mut out: Vec<(&'static str, &'static str)> = Vec::new();
    for b in BINDINGS {
        if b.keys.len() <= seq.len() || !b.keys.iter().zip(seq).all(|(k, s)| k == s) {
            continue;
        }
        let next = b.keys[seq.len()];
        if out.iter().any(|(k, _)| *k == next) {
            continue;
        }
        let desc = if b.keys.len() == seq.len() + 1 {
            b.desc
        } else {
            GROUPS.iter().find(|(k, _)| *k == next).map_or("+more", |(_, label)| *label)
        };
        out.push((next, desc));
    }
    out
}

/// A binding's keys as which-key / the Shortcuts page print them:
/// `"; f"`, `"Tab"`, `"Shift+Tab"`.
pub fn display_keys(keys: &[&str]) -> String {
    keys.iter()
        .map(|k| match *k {
            "<Tab>" => "Tab",
            "<S-Tab>" => "Shift+Tab",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
#[path = "tests/keymap.rs"]
mod tests;
