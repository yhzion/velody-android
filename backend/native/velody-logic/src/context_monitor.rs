//! What is kept of what a terminal shows, from `backend/context_monitor.py`.

use crate::py::{
    date::strftime_system,
    raised::{Result, re},
    text,
};

/// A capture without the colours and moves of a terminal.
pub fn clean(said: &str) -> Result<String> {
    Ok(text::strip(&re!(r"\x1b\[[0-9;?]*[ -/]*[@-~]").sub("", said)?).to_owned())
}

/// A context document with its heading.
pub fn doc_text(content: &str, updated_at: f64, session_label: &str, title: &str) -> Result<String> {
    let updated = strftime_system("%Y-%m-%d %H:%M:%S %Z", updated_at)?;
    Ok(format!("# {session_label} / {title}\n\nupdated: {updated}\n\n{}\n", text::strip(content)))
}
