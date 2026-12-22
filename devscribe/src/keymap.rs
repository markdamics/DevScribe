//! The leader-key layer: Neovim-style key sequences, typed after the
//! leader chord (`Ctrl+Space` — DevScribe isn't modal, so a bare `Space`
//! or `;` has to keep typing a space or a semicolon). This table is the one
//! source for dispatch (`resolve`), the which-key popup
//! (`continuations`) and the Shortcuts page, so the three can't drift.
//!
//! The second half of the file is the ordinary `Ctrl+…` shortcuts, which the
//! user can change: `SHORTCUTS` lists them with their defaults, and `Keymap`
//! adds the user's own choices on top.
//!
//! Leader keys are written as typed text — `"t"`, `"K"` (Shift+k), `";"` — plus
//! `"<Tab>"` / `"<S-Tab>"` for the two named keys the layer uses.

use std::collections::BTreeMap;

use iced::keyboard;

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

/// One key with the modifiers held for it, such as `Ctrl+Shift+F`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Chord {
    /// `Cmd` on macOS, `Ctrl` everywhere else.
    pub primary: bool,
    pub alt: bool,
    pub shift: bool,
    /// A lowercase character, or one of `NAMED_KEYS`' names.
    pub key: String,
}

use keyboard::key::Named;

/// The keys without a character that can be part of a shortcut.
const NAMED_KEYS: &[(&str, Named)] = &[
    ("F1", Named::F1),
    ("F2", Named::F2),
    ("F3", Named::F3),
    ("F4", Named::F4),
    ("F5", Named::F5),
    ("F6", Named::F6),
    ("F7", Named::F7),
    ("F8", Named::F8),
    ("F9", Named::F9),
    ("F10", Named::F10),
    ("F11", Named::F11),
    ("F12", Named::F12),
    ("Up", Named::ArrowUp),
    ("Down", Named::ArrowDown),
    ("Left", Named::ArrowLeft),
    ("Right", Named::ArrowRight),
    ("Home", Named::Home),
    ("End", Named::End),
    ("PageUp", Named::PageUp),
    ("PageDown", Named::PageDown),
    ("Insert", Named::Insert),
    ("Delete", Named::Delete),
    ("Backspace", Named::Backspace),
    ("Enter", Named::Enter),
    ("Tab", Named::Tab),
    ("Space", Named::Space),
    ("Escape", Named::Escape),
];

/// Chords with a fixed meaning that can't be given away.
const RESERVED: &[&str] = &[
    "Ctrl+A",
    "Ctrl+C",
    "Ctrl+X",
    "Ctrl+V",
    "Ctrl+Z",
    "Ctrl+Shift+Z",
    "Ctrl+Y",
    "Ctrl+Tab",
    "Ctrl+Shift+Tab",
    "Ctrl+Space",
    "Ctrl+Enter",
    "Ctrl+Left",
    "Ctrl+Right",
    "Ctrl+Shift+Left",
    "Ctrl+Shift+Right",
    "Ctrl+PageUp",
    "Ctrl+PageDown",
    // Renames in the file tree.
    "F2",
];

impl Chord {
    /// Reads `"Ctrl+Shift+F"`. `"Cmd"` means the same as `"Ctrl"`, so a
    /// settings file works on every platform.
    pub fn parse(text: &str) -> Option<Self> {
        let mut chord = Self { primary: false, alt: false, shift: false, key: String::new() };
        let mut rest = text.trim();
        // Not a plain split: the key itself may be `+`.
        while let Some((word, tail)) = rest.split_once('+').filter(|(word, tail)| !word.is_empty() && !tail.is_empty()) {
            match word.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "cmd" => chord.primary = true,
                "alt" | "option" => chord.alt = true,
                "shift" => chord.shift = true,
                _ => return None,
            }
            rest = tail.trim();
        }
        let named = NAMED_KEYS.iter().find(|(name, _)| name.eq_ignore_ascii_case(rest));
        chord.key = match named {
            Some((name, _)) => name.to_string(),
            None if rest.chars().count() == 1 => rest.to_lowercase(),
            None => return None,
        };
        Some(chord)
    }

    /// The chord a key press makes. `None` for a modifier on its own, or a
    /// key shortcuts can't use.
    pub fn from_key(key: &keyboard::Key, modifiers: keyboard::Modifiers) -> Option<Self> {
        let key = match key {
            keyboard::Key::Named(named) => NAMED_KEYS.iter().find(|(_, n)| n == named)?.0.to_string(),
            keyboard::Key::Character(c) if c.chars().count() == 1 => c.to_lowercase(),
            _ => return None,
        };
        Some(Self { primary: modifiers.command(), alt: modifiers.alt(), shift: modifiers.shift(), key })
    }

    /// How settings store it.
    pub fn id(&self) -> String {
        self.write("Ctrl")
    }

    /// How the app shows it.
    pub fn label(&self) -> String {
        self.write(if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" })
    }

    /// The chord as separate keys, for drawing keycaps.
    pub fn parts(&self) -> Vec<String> {
        self.words(if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" })
    }

    fn write(&self, primary: &str) -> String {
        self.words(primary).join("+")
    }

    fn words(&self, primary: &str) -> Vec<String> {
        let modifiers = [(self.primary, primary), (self.alt, "Alt"), (self.shift, "Shift")];
        let mut words: Vec<String> = modifiers.iter().filter(|(held, _)| *held).map(|(_, name)| name.to_string()).collect();
        let single = self.key.chars().count() == 1;
        words.push(if single { self.key.to_uppercase() } else { self.key.clone() });
        words
    }

    /// Why this can't be a shortcut, in words for the Shortcuts page.
    pub fn problem(&self) -> Option<String> {
        if RESERVED.iter().any(|r| Chord::parse(r).as_ref() == Some(self)) {
            return Some(format!("{} always does the same thing in DevScribe and can't be changed.", self.label()));
        }
        let function_key = self.key.len() > 1 && self.key.starts_with('F') && self.key[1..].parse::<u8>().is_ok();
        if !self.primary && !self.alt && !function_key {
            let primary = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
            return Some(format!("{} needs {primary} or Alt with it, or it would get in the way of typing.", self.label()));
        }
        None
    }

    /// The same chord without Shift, for symbols: on many keyboards a symbol
    /// can only be typed with Shift held. A letter's Shift always counts.
    fn without_symbol_shift(&self) -> Option<Self> {
        let mut chars = self.key.chars();
        let symbol = matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_alphabetic());
        (self.shift && symbol).then(|| Self { shift: false, ..self.clone() })
    }
}

/// Where a shortcut works.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Anywhere,
    /// Only while typing in a file. There it goes before an `Anywhere`
    /// shortcut with the same keys: `Ctrl+/` comments out a line in the
    /// editor and opens the Shortcuts page everywhere else.
    Editor,
}

pub struct Shortcut {
    pub action: ShortcutAction,
    /// Its name in the settings file. Never change one that has shipped.
    pub id: &'static str,
    pub label: &'static str,
    pub scope: Scope,
    /// `""`: none until the user picks one.
    pub default: &'static str,
}

macro_rules! shortcuts {
    ($( $group:literal { $( $action:ident $id:literal $label:literal $scope:ident $default:literal, )* } )*) => {
        /// Everything that can have a shortcut.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum ShortcutAction { $( $( $action, )* )* }

        /// Every shortcut, in the groups the Shortcuts page shows.
        pub const SHORTCUTS: &[(&str, &[Shortcut])] = &[
            $( ($group, &[ $( Shortcut {
                action: ShortcutAction::$action,
                id: $id,
                label: $label,
                scope: Scope::$scope,
                default: $default,
            }, )* ]), )*
        ];
    };
}

shortcuts! {
    "GENERAL" {
        CommandPalette "command-palette" "Command palette" Anywhere "Ctrl+K",
        QuickOpen "quick-open" "Quick open recent file" Anywhere "Ctrl+E",
        ShortcutsHelp "shortcuts-help" "Keyboard shortcuts" Anywhere "Ctrl+/",
        OpenSettings "open-settings" "Settings" Anywhere "",
    }
    "FILES" {
        NewFile "new-file" "New file" Anywhere "Ctrl+N",
        NewFolder "new-folder" "New folder" Anywhere "Ctrl+Shift+N",
        Open "open" "Open" Anywhere "Ctrl+O",
        Save "save" "Save" Anywhere "Ctrl+S",
        SaveAs "save-as" "Save as" Anywhere "Ctrl+Shift+S",
        CopyPath "copy-path" "Copy path with line number" Anywhere "Ctrl+Alt+C",
    }
    "TABS & SEARCH" {
        CloseTab "close-tab" "Close tab" Anywhere "Ctrl+W",
        CloseOtherTabs "close-other-tabs" "Close other tabs" Anywhere "Ctrl+Alt+W",
        ReopenTab "reopen-tab" "Reopen closed tab" Anywhere "Ctrl+Shift+T",
        RevealInTree "reveal-in-tree" "Reveal in tree" Anywhere "Ctrl+Shift+E",
        SplitEditor "split-editor" "Split editor" Anywhere "Ctrl+\\",
        FindInFile "find" "Find in file" Anywhere "Ctrl+F",
        ReplaceInFile "replace" "Replace in file" Anywhere "Ctrl+H",
        FindInProject "find-in-project" "Find in project" Anywhere "Ctrl+Shift+F",
        ReplaceInProject "replace-in-project" "Replace in project" Anywhere "Ctrl+Shift+H",
        GoToLine "go-to-line" "Go to line" Anywhere "Ctrl+G",
    }
    "GIT & TASKS" {
        WorkingTreeDiff "working-tree-diff" "Working tree diff" Anywhere "Ctrl+Shift+D",
        CommitBox "commit" "Write a commit message" Anywhere "Ctrl+Shift+G",
        FileHistory "file-history" "File history" Anywhere "",
        NextConflict "next-conflict" "Next merge conflict" Anywhere "",
        TasksPanel "tasks-panel" "Show / hide tasks" Anywhere "Ctrl+J",
        RerunTask "rerun-task" "Run the last task again" Anywhere "Ctrl+Shift+B",
        RunTest "run-test" "Run the test at the cursor" Anywhere "",
    }
    "EDITING" {
        ToggleComment "toggle-comment" "Toggle line comment" Editor "Ctrl+/",
        NextOccurrence "select-next-occurrence" "Select next occurrence" Editor "Ctrl+D",
        JumpNextOccurrence "jump-next-occurrence" "Jump to next occurrence" Editor "Alt+]",
        JumpPrevOccurrence "jump-previous-occurrence" "Jump to previous occurrence" Editor "Alt+[",
        ToggleBookmark "toggle-bookmark" "Toggle bookmark" Editor "Ctrl+Shift+M",
        Fold "fold" "Fold block" Editor "Ctrl+Shift+[",
        Unfold "unfold" "Unfold block" Editor "Ctrl+Shift+]",
        Format "format" "Format document" Editor "Alt+Shift+F",
        CodeActions "code-actions" "Code actions" Editor "Ctrl+.",
        GoToDefinition "go-to-definition" "Go to definition" Editor "F12",
        PeekDefinition "peek-definition" "Peek definition" Editor "Alt+F12",
        FindReferences "find-references" "Find all references" Editor "Shift+F12",
    }
    "AI CHAT ASSIST" {
        ChatToggle "chat-toggle" "Toggle chat" Anywhere "Ctrl+I",
        ChatFocus "chat-focus" "Focus chat" Anywhere "Ctrl+Shift+I",
        ChatNewSession "chat-new-session" "New session" Anywhere "Ctrl+Alt+I",
        ChatActions "chat-actions" "Open actions menu" Anywhere "Ctrl+Shift+U",
        ChatAttach "chat-attach" "Attach file" Anywhere "Ctrl+U",
        InlineEdit "ai-inline-edit" "Edit selection with AI" Anywhere "Ctrl+Shift+K",
        FixWithAi "ai-fix" "Fix problem with AI" Anywhere "Alt+.",
    }
}

pub fn all_shortcuts() -> impl Iterator<Item = &'static Shortcut> {
    SHORTCUTS.iter().flat_map(|(_, group)| group.iter())
}

impl ShortcutAction {
    pub fn shortcut(self) -> &'static Shortcut {
        all_shortcuts().find(|s| s.action == self).expect("every action comes from the table")
    }

    pub fn default_chord(self) -> Option<Chord> {
        Chord::parse(self.shortcut().default)
    }
}

/// The shortcuts in use: the defaults, with the user's own choices on top.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Keymap {
    /// `None`: the user took the shortcut away.
    custom: BTreeMap<ShortcutAction, Option<Chord>>,
}

impl Keymap {
    /// Reads what `to_settings` wrote. Anything unknown or unusable, from a
    /// hand-edited or newer file, leaves that action on its default.
    pub fn from_settings(saved: &BTreeMap<String, String>) -> Self {
        let custom = all_shortcuts()
            .filter_map(|s| {
                let text = saved.get(s.id)?;
                if text.is_empty() {
                    return Some((s.action, None));
                }
                let chord = Chord::parse(text).filter(|c| c.problem().is_none())?;
                Some((s.action, Some(chord)))
            })
            .collect();
        Self { custom }
    }

    pub fn to_settings(&self) -> BTreeMap<String, String> {
        self.custom
            .iter()
            .map(|(action, chord)| (action.shortcut().id.to_string(), chord.as_ref().map(Chord::id).unwrap_or_default()))
            .collect()
    }

    pub fn chord(&self, action: ShortcutAction) -> Option<Chord> {
        match self.custom.get(&action) {
            Some(chord) => chord.clone(),
            None => action.default_chord(),
        }
    }

    pub fn is_custom(&self, action: ShortcutAction) -> bool {
        self.custom.contains_key(&action)
    }

    pub fn has_custom(&self) -> bool {
        !self.custom.is_empty()
    }

    /// What `chord` does in `scope`.
    pub fn action(&self, chord: &Chord, scope: Scope) -> Option<ShortcutAction> {
        self.exact(chord, scope).or_else(|| self.exact(&chord.without_symbol_shift()?, scope))
    }

    /// The user's choices are looked at first, so a default added in a later
    /// version can't take over a chord they picked.
    fn exact(&self, chord: &Chord, scope: Scope) -> Option<ShortcutAction> {
        let custom = self.custom.iter().find(|(a, c)| c.as_ref() == Some(chord) && a.shortcut().scope == scope);
        if let Some((action, _)) = custom {
            return Some(*action);
        }
        all_shortcuts()
            .filter(|s| s.scope == scope && !self.is_custom(s.action))
            .find(|s| Chord::parse(s.default).as_ref() == Some(chord))
            .map(|s| s.action)
    }

    /// Whether the user picked `chord` for something themselves.
    pub fn is_custom_chord(&self, chord: &Chord) -> bool {
        self.custom.values().any(|c| c.as_ref() == Some(chord))
    }

    /// Gives `chord` to `action`, taking it from whatever else had it.
    /// Returns those.
    pub fn assign(&mut self, action: ShortcutAction, chord: Chord) -> Vec<ShortcutAction> {
        let is_default = action.default_chord().as_ref() == Some(&chord);
        let taken_from: Vec<ShortcutAction> = all_shortcuts()
            .map(|s| s.action)
            .filter(|&other| other != action && self.chord(other).as_ref() == Some(&chord))
            // Two defaults may share keys in different scopes (`Ctrl+/`).
            .filter(|&other| !is_default || self.is_custom(other))
            .collect();
        for &other in &taken_from {
            self.custom.insert(other, None);
        }
        if is_default {
            self.custom.remove(&action);
        } else {
            self.custom.insert(action, Some(chord));
        }
        taken_from
    }

    pub fn unassign(&mut self, action: ShortcutAction) {
        if action.default_chord().is_none() {
            self.custom.remove(&action);
        } else {
            self.custom.insert(action, None);
        }
    }

    /// Back to the default. Returns what had to give up that chord for it.
    pub fn reset(&mut self, action: ShortcutAction) -> Vec<ShortcutAction> {
        match action.default_chord() {
            Some(chord) => self.assign(action, chord),
            None => {
                self.custom.remove(&action);
                Vec::new()
            }
        }
    }

    /// `"Ctrl+S"`, or `""` without a shortcut.
    pub fn label(&self, action: ShortcutAction) -> String {
        self.chord(action).map(|c| c.label()).unwrap_or_default()
    }

    /// `"Save (Ctrl+S)"`, or just `"Save"` without a shortcut.
    pub fn hint(&self, text: &str, action: ShortcutAction) -> String {
        match self.chord(action) {
            Some(chord) => format!("{text} ({})", chord.label()),
            None => text.to_string(),
        }
    }
}

#[cfg(test)]
#[path = "tests/keymap.rs"]
mod tests;
