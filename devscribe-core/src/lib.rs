pub mod bracket;
pub mod claude_agent;
pub mod copilot_agent;
pub mod copilot_completion;
pub mod diff;
pub mod document;
pub mod git;
pub mod git_cli;
pub mod lsp;
pub mod outline;
pub mod project_walk;
pub mod search;
pub mod syntax;
pub mod theme;
pub mod wallpaper;
pub mod watcher;

pub use document::{Document, Eol};
pub use theme::{Accent, Palette, Theme, ThemeMode};
