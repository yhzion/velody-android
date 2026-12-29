//! The services she reads for him, as he sees them in the settings of the app, from `backend/connectors.py`: how each stands, what
//! he can do about it, and what of it he lets her read. The words of the cards are `velody_logic::connectors`.
//!
//! A touch in the settings is his own. Neither the mind nor a page has any way to it.

use crate::calendar::{Company, Connector, Error, Way};
use crate::microsoft::{self, Microsoft, Scope, State};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use velody_logic::connectors::{self as rules, Kept, KeptState, SignedIn};
use velody_logic::py::value;
use velody_logic::sys;

/// The connector of his Claude account, with how it stands (`company_read.state`, `company_read.look`).
pub trait Claude: Connector {
    fn state(&self) -> Kept;
    /// Looks whether it is there and he is signed in; `again` also when that has just been looked at.
    fn look_again(&self, again: bool) -> impl Future<Output = Result<(), Error>> + Send;
}

/// What he lets be read of his company (`means`).
pub trait Consents: Send + Sync {
    /// `means.reads_company`
    fn reads(&self, scope: Scope) -> bool;
    /// `means.allow`, by the name of the consent.
    fn allow(&self, consent: &str, on: bool) -> Result<(), Error>;
    /// Whether he has decided about it already, either way.
    fn asked_before(&self, consent: &str) -> bool;
}

/// What the phone is told: the kind of the message, and what is in it.
pub type Told = (&'static str, Value);

pub struct Connectors<C, M> {
    company: Arc<Company<C>>,
    claude: C,
    consents: M,
}

/// `means.COMPANY`: the consent to each.
fn consent(scope: Scope) -> &'static str {
    match scope {
        Scope::Mail => "company_mail",
        Scope::Calendar => "company",
    }
}

fn title(scope: Scope) -> &'static str {
    match scope {
        Scope::Mail => "email",
        Scope::Calendar => "calendar",
    }
}

impl<C: Claude, M: Consents> Connectors<C, M> {
    pub fn new(company: Arc<Company<C>>, claude: C, consents: M) -> Self {
        Self { company, claude, consents }
    }

    fn microsoft(&self) -> &Microsoft {
        &self.company.microsoft
    }

    /// What the phone is told when he has opened the list or touched something there.
    pub async fn answer(&self, device: &str, data: &Map<String, Value>) -> Result<Told, Error> {
        let kind = data.get("type").ok_or(Error::Failed("KeyError"))?;
        // the browser says only which sign-in it was
        let id = if kind == "signed_in" {
            let state = data.get("state").filter(|state| value::truthy(state)).map_or_else(String::new, value::str);
            Value::from(state.split('.').next().unwrap_or_default())
        } else {
            data.get("id").cloned().unwrap_or(Value::Null)
        };
        let about = rules::connectors().into_iter().find(|one| id == one.id);
        let trouble = match self.touched(device, data, kind, about.as_ref()).await {
            Ok(Some(told)) => return Ok(told),
            Ok(None) => String::new(),
            Err(Error::Microsoft(microsoft::Error::NotSignedIn(label))) => label.to_owned(),
            Err(why) if why.unread().is_some() => "Could not update the connection. Try again.".to_owned(),
            Err(why) => return Err(why),
        };
        Ok(("connectors", json!({"items": self.cards(device, about.as_ref().map(|one| one.id), &trouble)?})))
    }

    async fn touched(
        &self,
        device: &str,
        data: &Map<String, Value>,
        kind: &Value,
        about: Option<&rules::Connector>,
    ) -> Result<Option<Told>, Error> {
        if kind == "connectors" {
            self.look().await?;
            return Ok(None);
        }
        if kind == "set_connector" {
            let named = match data.get("name") {
                Some(Value::Array(_) | Value::Object(_)) => return Err(Error::Failed("TypeError")),
                named => named.and_then(Value::as_str),
            };
            let scope = Scope::ALL.into_iter().find(|scope| Some(scope.name()) == named);
            if let (Some(scope), Some(on)) = (scope, data.get("on").and_then(Value::as_bool)) {
                self.consents.allow(consent(scope), on)?;
                return Ok(None);
            }
        }
        let Some(one) = about.filter(|one| one.signs_in) else { return Ok(None) };
        if kind == "connect" {
            let url = self.microsoft().begin(device)?;
            return Ok(Some(("sign_in", json!({"id": one.id, "url": url}))));
        }
        if kind == "disconnect" {
            self.microsoft().forget().await?;
        }
        if kind == "signed_in" {
            self.microsoft().finish(device, data).await?;
            self.his_yes()?;
        }
        Ok(None)
    }

    /// That he signs in there says yes to what is read there, as soon as it can be. What he has decided himself stays as it is,
    /// and it is no yes to another way.
    fn his_yes(&self) -> Result<(), Error> {
        for scope in Scope::ALL {
            if self.microsoft().reads(scope)? && !self.consents.asked_before(consent(scope)) {
                self.consents.allow(consent(scope), true)?;
            }
        }
        Ok(())
    }

    /// He wants to know how everything stands now.
    async fn look(&self) -> Result<(), Error> {
        let missing = !self.microsoft().missing()?.is_empty();
        if missing {
            self.microsoft().check(true).await?;
            self.his_yes()?;
        }
        let mut elsewhere = missing;
        for scope in Scope::ALL {
            if elsewhere {
                break;
            }
            elsewhere = self.company.way(scope)? != Some(Way::Microsoft);
        }
        if elsewhere {
            let before = self.claude.state();
            let stale = before.state != Some(KeptState::On) && sys::wall_secs() - before.at > rules::AGAIN_S;
            self.claude.look_again(stale).await?;
        }
        Ok(())
    }

    fn official(&self, device: &str) -> Result<Map<String, Value>, Error> {
        let account = self.microsoft();
        let state = match account.state()? {
            State::Unregistered => SignedIn::Unregistered,
            State::Off => SignedIn::Off,
            State::On => SignedIn::On,
            State::Expired => SignedIn::Expired,
            State::Admin => SignedIn::Admin,
            State::Other => return Err(Error::Failed("KeyError")),
        };
        let missing: Vec<&str> = account.missing()?.into_iter().map(title).collect();
        let waits = account.waits(device);
        let all = Scope::ALL.map(title);
        Ok(rules::official(state, &missing, &all, waits, account.account(), microsoft::NO_APP, || account.admin_link()))
    }

    /// Each thing that can be read has one switch, at the way it is read by now. `trouble`: why what he has just done with
    /// `about` did not work.
    pub fn cards(&self, device: &str, about: Option<&str>, trouble: &str) -> Result<Vec<Value>, Error> {
        let mut ways = Vec::new();
        for scope in Scope::ALL {
            ways.push((scope, self.company.way(scope)?.unwrap_or(Way::Claude)));
        }
        let mut rests = true;
        for scope in Scope::ALL {
            rests = rests && self.microsoft().reads(scope)?;
        }
        let mut cards = Vec::new();
        for one in rules::connectors() {
            let mut card: Map<String, Value> = ["account", "note", "read", "connect", "disconnect", "again", "share"]
                .into_iter()
                .map(|key| (key.to_owned(), "".into()))
                .collect();
            let trouble = if about == Some(one.id) { trouble } else { "" };
            for (key, said) in [("id", one.id), ("name", one.name), ("by", one.by), ("about", &one.about), ("trouble", trouble)] {
                card.insert(key.to_owned(), said.into());
            }
            card.extend(if one.signs_in {
                self.official(device)?
            } else if rests {
                rules::rests()
            } else {
                rules::through_claude(&self.claude.state(), sys::wall_secs()).map_err(|_why| Error::Failed("ValueError"))?
            });
            let way = if one.signs_in { Way::Microsoft } else { Way::Claude };
            let reads: Vec<Value> = ways
                .iter()
                .filter(|(_, by)| *by == way)
                .map(|(scope, _)| json!({"id": scope.name(), "title": title(*scope), "on": self.consents.reads(*scope)}))
                .collect();
            card.insert("reads".to_owned(), reads.into());
            cards.push(card.into());
        }
        Ok(cards)
    }
}
