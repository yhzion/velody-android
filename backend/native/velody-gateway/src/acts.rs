//! What the gateway asks of `agent_acts.py` (`velody_out::acts`): doing a frozen act, and the tabs there are now
//! (`agent_reach.tabs`); and that his company calendar is read anew after a change. What he is asked about an act is a rule
//! (`velody_logic::agent_acts`).

use std::path::Path;
use std::rc::Rc;

use serde::Deserialize;
use serde_json::{Map, Value};
use velody_logic::agent_acts::Short;
use velody_out::acts::Error;
use velody_serve::Stop;

use crate::actions::ActionsRef;
use crate::gateway::Core;
use crate::spawn;

/// What is said of an act that was done.
pub struct Done {
    pub text: String,
    /// `agent_acts.Short.note`: "partly", "not done" or "unsure" where less was done than was asked; "" for all of it.
    pub note: String,
}

/// Why a frozen act was not done, or why nobody knows whether it was.
pub enum NotDone {
    /// `Changed` and `Refused`: nothing was done.
    No(String),
    /// `Unsure`: it was sent off and no answer says whether it was done.
    Unsure(String),
    /// Anything else it fails with, by the name of its kind: it may hold what is private.
    Failed(String),
    Stop(Stop),
}

/// `agent_acts.do`: does a frozen act whose files lie in `folder`; `before` keeps what it replaces. A cancel does not
/// stop what has begun.
///
/// # Errors
/// Why it was not done.
pub async fn do_act(core: &Rc<Core>, act: &Map<String, Value>, folder: &Path, before: &Path) -> Result<Done, NotDone> {
    let begun = core.accounts.acts.begin(Value::Object(act.clone()), folder.to_owned(), before.to_owned());
    let ended = spawn::wait(begun).await.map_err(|cancelled| NotDone::Stop(cancelled.into()))?;
    match ended.map_err(|why| NotDone::Stop(Stop::Failed(Box::new(why))))? {
        Ok(done) => Ok(Done { text: done.text, note: done.short.map_or("", Short::note).to_owned() }),
        Err(why @ (Error::Changed(_) | Error::Refused(_))) => Err(NotDone::No(why.to_string())),
        Err(why @ Error::Unsure(_)) => Err(NotDone::Unsure(why.to_string())),
        Err(Error::Failed(kind)) => Err(NotDone::Failed(kind.to_owned())),
        Err(Error::Telegram(_)) => Err(NotDone::Failed("RuntimeError".to_owned())),
    }
}

/// A terminal there is now.
#[derive(Deserialize)]
pub struct Tab {
    pub block: String,
    pub session: String,
    pub tab: String,
    pub title: String,
}

/// `agent_reach.tabs`.
///
/// # Errors
/// When Rex does not say.
pub async fn tabs(core: &Rc<Core>) -> Result<Vec<Tab>, Stop> {
    let listed = core.accounts.acts.reach.tabs().await.map_err(|why| Stop::Failed(format!("{why:?}").into()))?;
    listed.into_iter().map(|one| serde_json::from_value(one).map_err(|why| Stop::Failed(Box::new(why)))).collect()
}

/// `Diary.forget`: what she tells him of his day next is what stands there now.
pub fn forget_diary(actions: &ActionsRef) {
    let diary = actions.borrow().diary.clone();
    if let Some(diary) = diary {
        diary.forget();
    }
}
