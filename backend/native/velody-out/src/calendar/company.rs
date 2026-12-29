//! His company's mail and calendar, whichever way they are read, from `backend/company.py`: with the sign-in of Velody's own
//! (`microsoft`), which costs him nothing, or else through the connector of his Claude account. The second is not asked at all for
//! what the first can read, and goes on when that has lapsed or was never approved. Both give the same.

use super::Error;
use crate::microsoft::{self, Mail, Mails, Microsoft, Scope};
use serde_json::{Map, Value};
use velody_logic::company_read::{self, Of, State};
use velody_logic::private_read::Search;
use velody_logic::py::date::DateTime;

/// The connectors of his Claude account, as `company_read.py` runs them.
pub trait Connector: Send + Sync + 'static {
    /// Whether there is such a connector, also when it cannot be used just now.
    fn there(&self, of: Of) -> bool;
    /// Looks whether it is there, when nobody has looked for a while.
    fn look(&self, of: Of) -> impl Future<Output = ()> + Send;
    fn events(&self, first: DateTime, last: DateTime) -> impl Future<Output = Result<Vec<Map<String, Value>>, Error>> + Send;
    fn mails(&self, asked: &Search) -> impl Future<Output = Result<Mails, Error>> + Send;
    fn mail(&self, id: &str) -> impl Future<Output = Result<Mail, Error>> + Send;
    /// What `tool` gives for each of `inputs`, all asked for at once: the parts of its answer.
    fn ask(&self, tool: &str, inputs: Vec<Value>) -> impl Future<Output = Result<Vec<Vec<Map<String, Value>>>, Error>> + Send;
}

/// By which way it is read now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Microsoft,
    Claude,
}

pub struct Company<C> {
    pub microsoft: Microsoft,
    pub(super) connector: C,
}

/// By which way his `scope` is read now; `connector` says whether the one of Claude is there, and is asked only when the
/// own sign-in does not read it. A sign-in that has lapsed is a way when there is no other: it says what he has to do.
pub fn way_of(microsoft: &Microsoft, scope: Scope, connector: impl FnOnce() -> bool) -> Result<Option<Way>, Error> {
    if microsoft.reads(scope)? {
        return Ok(Some(Way::Microsoft));
    }
    if connector() {
        return Ok(Some(Way::Claude));
    }
    Ok(microsoft.lapsed(scope)?.then_some(Way::Microsoft))
}

/// What a job may read of his company's, by the names of `means.COMPANY`.
pub fn consents_of(
    microsoft: &Microsoft,
    connector: impl Fn() -> bool,
    allowed: impl Fn(Scope) -> bool,
) -> Result<Vec<&'static str>, Error> {
    let mut consents = Vec::new();
    for (scope, consent) in [(Scope::Mail, "company_mail"), (Scope::Calendar, "company")] {
        if way_of(microsoft, scope, &connector)?.is_some() && allowed(scope) {
            consents.push(consent);
        }
    }
    Ok(consents)
}

/// Neither way is there.
fn gone() -> Error {
    Error::Unread(company_read::why(Of::Microsoft, Some(State::Gone)))
}

impl<C: Connector> Company<C> {
    pub fn new(microsoft: Microsoft, connector: C) -> Self {
        Self { microsoft, connector }
    }

    /// The connectors of his Claude account themselves, for what is not the company's.
    pub fn connector(&self) -> &C {
        &self.connector
    }

    /// See [`way_of`].
    pub fn way(&self, scope: Scope) -> Result<Option<Way>, Error> {
        way_of(&self.microsoft, scope, || self.connector.there(Of::Microsoft))
    }

    /// Whether the way through Claude is there, when something needs it.
    pub async fn look(&self) -> Result<(), Error> {
        for scope in Scope::ALL {
            if !self.microsoft.reads(scope)? {
                self.connector.look(Of::Microsoft).await;
                break;
            }
        }
        Ok(())
    }

    /// Whether his `scope` is read somewhere, and he lets it be (`allowed`, as `means.reads_company` says).
    pub fn reads(&self, scope: Scope, allowed: impl FnOnce() -> bool) -> Result<bool, Error> {
        Ok(self.way(scope)?.is_some() && allowed())
    }

    /// What a job may read of it, by the names of `means.COMPANY`.
    pub fn consents(&self, allowed: impl Fn(Scope) -> bool) -> Result<Vec<&'static str>, Error> {
        consents_of(&self.microsoft, || self.connector.there(Of::Microsoft), allowed)
    }

    /// Whether the calendar comes in a moment, and may be asked for as often as he likes.
    pub fn quick(&self) -> Result<bool, Error> {
        Ok(self.way(Scope::Calendar)? == Some(Way::Microsoft))
    }

    fn first_way(&self, scope: Scope) -> Result<Way, Error> {
        self.way(scope)?.ok_or_else(gone)
    }

    /// The other way, when `first` has shut itself by being asked; else what it has said.
    fn other_way(&self, scope: Scope, first: Way, why: Error) -> Result<Way, Error> {
        if !matches!(why, Error::Microsoft(microsoft::Error::Shut(_))) {
            return Err(why);
        }
        match self.way(scope)? {
            Some(then) if then != first => {
                tracing::warn!("the other way instead: {why}");
                Ok(then)
            }
            _ => Err(why),
        }
    }

    /// The entries of his calendar that touch this time.
    pub async fn events(&self, first: DateTime, last: DateTime) -> Result<Vec<Map<String, Value>>, Error> {
        let ask = |way| async move {
            match way {
                Way::Microsoft => self.microsoft.events(first, last).await.map_err(Error::from),
                Way::Claude => self.connector.events(first, last).await,
            }
        };
        let way = self.first_way(Scope::Calendar)?;
        match ask(way).await {
            Err(why) => ask(self.other_way(Scope::Calendar, way, why)?).await,
            found => found,
        }
    }

    /// The mails that fit.
    pub async fn mails(&self, asked: &Search) -> Result<Mails, Error> {
        let ask = |way| async move {
            match way {
                Way::Microsoft => self.microsoft.mails(asked).await.map_err(Error::from),
                Way::Claude => self.connector.mails(asked).await,
            }
        };
        let way = self.first_way(Scope::Mail)?;
        match ask(way).await {
            Err(why) => ask(self.other_way(Scope::Mail, way, why)?).await,
            found => found,
        }
    }

    /// One mail; it is read the way it was found.
    pub async fn mail(&self, id: &str) -> Result<Mail, Error> {
        if id.starts_with(microsoft::ID) { Ok(self.microsoft.mail(id).await?) } else { self.connector.mail(id).await }
    }
}
