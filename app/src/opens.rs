//! Which app calendar files (`.ics`) open in on this computer: whether it is
//! Datebook, and how it becomes that. The choice is Olo's own, the one that
//! Open With in Tracker makes. It is looked at when Datebook opens, unless
//! the person doesn't want that.

use olo_xdg::open::{self, Handler};

use crate::{APP_ID, words::w};

const KIND: &str = "text/calendar";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Where {
    /// Nobody looked, or Olo doesn't know Datebook as an app for them (one
    /// that isn't installed).
    #[default]
    Unknown,
    Here,
    /// The name of the other app. None: no app opens them.
    Elsewhere(Option<String>),
}

fn ours() -> Option<Handler> {
    open::handler_of_id(&format!("{APP_ID}.desktop")).filter(|h| matches!(h, Handler::Entry(e) if e.mime_types.iter().any(|m| m == KIND)))
}

/// Reads files, so never on a window's thread.
pub fn look() -> Where {
    let Some(ours) = ours() else { return Where::Unknown };
    match open::handler(KIND) {
        Some(h) if open::handler_id(&h) == open::handler_id(&ours) => Where::Here,
        other => Where::Elsewhere(other.map(|h| h.name())),
    }
}

/// From now on they open in Datebook. Or why not. (Writes files.)
pub fn choose() -> Result<(), String> {
    let ours = ours().ok_or_else(|| w("Olo has no entry for Datebook.").to_string())?;
    open::set_default(KIND, Some(&ours)).map_err(|e| e.to_string())
}
