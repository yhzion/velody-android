//! One gateway: what all its phones share (`voice_gateway.py` `Gateway`, `Deps` and the tables its modules hold).

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use velody_logic::access::Network;
use velody_logic::{actions, handover, phrases, side_talk, speech, support};
use velody_out::model_choice::Models;
use velody_out::music::fetch::{self, Songs};
use velody_out::music::lyrics::Words;
use velody_out::net::SecretString;
use velody_out::places::Places;
use velody_out::roles::Roles;
use velody_out::web::Lookups;
use velody_serve::{Cancel, Chance, Clock, Ids};
use velody_store::scripture::Scripture;

use crate::accounts::Accounts;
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
    /// `music.py`: the songs of YouTube and their cache,
    pub songs: Arc<Songs>,
    /// and their words.
    pub words: Arc<Words>,
    /// The patterns of `phrases.py`.
    pub phrases: phrases::Patterns,
    pub patterns: Patterns,
    /// `agent_jobs._jobs`: his agent's jobs.
    pub jobs: RefCell<Jobs>,
    pub(crate) android_tasks: crate::android_tasks::Registry,
    /// His accounts and what is done outside for him.
    pub accounts: Accounts,
    /// `model_choice.py`: the models of the gateway, the boss's choice of them and what has been learnt since the start.
    pub models: Arc<Models>,
    /// `roles.py`: the model of each part of her work. The observer's thread asks it too.
    pub roles: Arc<Roles>,
    /// Places and the weather there (`weather.py`, `navigation.py`).
    pub places: Places,
    /// The web, with what `stage/lookup.py` keeps of it for a while.
    pub lookups: Lookups,
    /// The first named passage loads the text for all phones.
    pub scripture: Scripture,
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
        let models = Arc::new(Models::new(&config.models_url, config.models_file.clone()));
        let roles = Arc::new(Roles::new(Arc::clone(&models), config.backend.join("model_roles.json")));
        // the resident yt-dlp stays Python: it is made of yt-dlp's own classes
        let helper = vec!["/usr/bin/python3".into(), config.backend.join("music.py").into_os_string(), "helper".into()];
        let songs = Arc::new(Songs::new(fetch::Config::new(config.home.clone(), helper)));
        let words = Arc::new(Words::new(Arc::clone(&songs), Arc::clone(&models)));
        Ok(Rc::new(Self {
            accounts: Accounts::new(&config, &models),
            models,
            roles,
            places: Places::default(),
            lookups: Lookups::default(),
            songs,
            words,
            scripture: Scripture::new(config.bible_file.clone()),
            config,
            clock,
            ids,
            chance,
            deps,
            phrases: phrases::Patterns::load()?,
            patterns: Patterns::load()?,
            jobs: RefCell::default(),
            android_tasks: crate::android_tasks::Registry::default(),
            learning: Tasks::new(&Cancel::new()),
        }))
    }
}

/// What the rules of the slices read their words with, translated once.
pub struct Patterns {
    /// With `answer` and `consent` inside.
    pub actions: actions::Patterns,
    pub side_talk: side_talk::Rules,
    pub support: support::Rules,
    pub speech: speech::Patterns,
    pub handover: handover::Patterns,
}

impl Patterns {
    fn load() -> Result<Self, String> {
        Ok(Self {
            actions: actions::Patterns::load()?,
            side_talk: side_talk::Rules::load()?,
            support: support::Rules::load()?,
            speech: speech::Patterns::load()?,
            handover: handover::Patterns::load()?,
        })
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
