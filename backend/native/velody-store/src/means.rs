//! What he lets her read (`backend/means.py`, the file of it): `means.json`, the same file for every program, which each
//! reads anew. The list of the means itself is `velody_logic::means`.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use velody_logic::{means::Means, py::num::json_dumps, sys};

/// `means.COMPANY`: the same of his company.
fn company(name: &str) -> Option<&'static str> {
    match name {
        "mail" => Some("company_mail"),
        "calendar" => Some("company"),
        _ => None,
    }
}

/// The settings in the file at `path`. A file that cannot be read says nothing.
#[derive(Clone, Copy, Debug)]
pub struct Settings<'a> {
    pub path: &'a Path,
}

impl Settings<'_> {
    fn read(self) -> Map<String, Value> {
        let text = std::fs::read_to_string(self.path).unwrap_or_default();
        match serde_json::from_str(&text) {
            Ok(Value::Object(found)) => found,
            _ => Map::new(),
        }
    }

    /// Whether it may be used: one he does not switch always may.
    #[must_use]
    pub fn allowed(self, means: &Means) -> bool {
        means.allows.is_empty() || self.read().get(means.name) == Some(&Value::Bool(true))
    }

    /// Whether he has decided about it already, either way: he is not asked a second time by itself.
    #[must_use]
    pub fn asked_before(self, name: &str) -> bool {
        self.read().contains_key(name)
    }

    /// Whether his company calendar or mail (`name`) may be read. That he has put the address of the calendar on this
    /// machine, or has connected it, says so, until he says otherwise; for the mail he has to say yes.
    #[must_use]
    pub fn reads_company(self, name: &str) -> bool {
        let said = self.read();
        if name == "mail" {
            said.get("company_mail").or_else(|| said.get("mail")) == Some(&Value::Bool(true))
        } else {
            said.get("company") != Some(&Value::Bool(false))
        }
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn allow(self, name: &str, on: bool) -> io::Result<()> {
        let mut said = self.read();
        said.insert(name.to_owned(), on.into());
        let text = json_dumps(&Value::Object(said), false, false, false);
        // `write_text`: who may read it is left to the umask
        sys::replace_file(&PathBuf::from(self.path), 0o666, text.as_bytes())
    }

    /// His own word. What he says of his mail and his calendars goes for those of his company, too.
    ///
    /// # Errors
    /// When the file cannot be written, or `name` is neither of the two.
    pub fn switch(self, name: &str, on: bool) -> io::Result<()> {
        self.allow(name, on)?;
        let company = company(name).ok_or(io::ErrorKind::InvalidInput)?;
        self.allow(company, on)
    }
}

#[cfg(test)]
mod tests {
    use velody_logic::means::switched;

    use super::*;

    /// Off until he says yes; he is asked by himself only once; a no to his mail goes for his company's, too.
    #[test]
    fn a_means_is_off_until_he_says_yes() {
        let folder = std::env::temp_dir().join(format!("velody-means-{}", std::process::id()));
        let path = folder.join("means.json");
        let settings = Settings { path: &path };
        let mail = switched("mail").expect("a means he switches");
        assert!(!settings.allowed(mail) && !settings.asked_before("mail"));
        assert!(!settings.reads_company("mail") && settings.reads_company("calendar"));
        settings.allow("mail", false).expect("written");
        assert!(!settings.allowed(mail) && settings.asked_before("mail"));
        settings.switch("mail", true).expect("written");
        assert!(settings.allowed(mail) && settings.reads_company("mail"));
        assert_eq!(std::fs::read_to_string(&path).ok().as_deref(), Some(r#"{"mail": true, "company_mail": true}"#));
        settings.switch("calendar", false).expect("written");
        assert!(!settings.reads_company("calendar"));
        std::fs::remove_dir_all(&folder).expect("removed");
    }
}
