//! One gateway: what all its phones share (`voice_gateway.py` `Gateway`, `Deps` and the tables its modules hold).

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;

use velody_logic::access::Network;
use velody_logic::phrases;
use velody_out::net::SecretString;
use velody_serve::{Cancel, Chance, Clock, Ids};

use crate::agent_jobs::Jobs;
use crate::config::Config;
use crate::deps::Deps;
use crate::phone::PhoneRef;
use crate::spawn::Tasks;

/// What every phone and the actions reach.
pub struct Core {
    pub config: Config,
    pub clock: Clock,
    pub ids: Ids,
    pub chance: Chance,
    pub deps: Deps,
    /// The patterns of `phrases.py`.
    pub phrases: phrases::Patterns,
    /// `agent_jobs._jobs`: his agent's jobs.
    pub jobs: RefCell<Jobs>,
    /// `_learning`: work that goes on when the phone hangs up.
    pub learning: Tasks,
}

impl fmt::Debug for Core {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Core")
    }
}

impl Core {
    /// # Errors
    ///
    /// When a pattern of the phrases cannot be read.
    pub fn new(config: Config, clock: Clock, ids: Ids, chance: Chance, deps: Deps) -> Result<Rc<Self>, String> {
        Ok(Rc::new(Self {
            config,
            clock,
            ids,
            chance,
            deps,
            phrases: phrases::Patterns::load()?,
            jobs: RefCell::default(),
            learning: Tasks::new(&Cancel::new()),
        }))
    }
}

pub struct Gateway {
    pub core: Rc<Core>,
    /// What a phone or a browser shows to be let in.
    pub token: SecretString,
    /// The devices that may connect without it (`access.load`).
    pub trusted: Vec<Network>,
    /// `sessions`: the phones that are connected, the newest last. `Actions` keeps the newest of each device.
    pub phones: RefCell<Vec<PhoneRef>>,
}

impl Gateway {
    #[must_use]
    pub fn new(core: Rc<Core>, token: SecretString, trusted: Vec<Network>) -> Rc<Self> {
        Rc::new(Self { core, token, trusted, phones: RefCell::default() })
    }
}

impl fmt::Debug for Gateway {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Gateway")
    }
}
