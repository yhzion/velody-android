//! His calendars, to be asked: the company's by whichever way it is read (`company.py`), the address Outlook publishes under
//! which only he knows (`company_calendar.py`), and his own at Google as entries an agent may name again (`calendars.py`). What
//! the entries mean and how a day is told stands in `velody_logic::{company_calendar, calendars}`.

mod both;
mod company;
mod diary;

pub use both::Calendars;
pub use company::{Company, Connector, Way, consents_of, way_of};
pub use diary::{Diary, address_at_home};

use crate::microsoft;
use std::fmt;

/// Why a calendar, or the company's mail, gave nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Velody's own sign-in.
    Microsoft(microsoft::Error),
    /// The connector of his Claude account, or the published address: words for the mind, holding nothing of what has come and no
    /// address.
    Unread(String),
    /// What `Connector::ask` gives for a tool that changes something, when it is known to have changed nothing: refused before
    /// anything was asked, or the connector is gone, signed out or spent. Every other `Unread` of such a tool leaves it open.
    Undone(String),
    /// What the agent wrote cannot be put into a calendar; the words are for it.
    Refused(String),
    /// What the Python only fell over.
    Failed(&'static str),
}

impl Error {
    /// The words of what cannot be read now, which the mind is told; none for what is a fault.
    pub fn unread(&self) -> Option<String> {
        match self {
            Self::Microsoft(microsoft::Error::Failed(_)) | Self::Refused(_) | Self::Failed(_) => None,
            Self::Microsoft(why) => Some(why.to_string()),
            Self::Unread(why) | Self::Undone(why) => Some(why.clone()),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Microsoft(why) => why.fmt(f),
            Self::Unread(words) | Self::Undone(words) | Self::Refused(words) => f.write_str(words),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

impl From<microsoft::Error> for Error {
    fn from(why: microsoft::Error) -> Self {
        Self::Microsoft(why)
    }
}

fn shape() -> Error {
    Error::Failed("an entry of a shape that cannot be read")
}
