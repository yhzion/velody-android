//! His accounts and what is done outside for him, built once for the gateway: what the Python keeps as the state of its modules
//! (`microsoft`, `company_read`, `company`, `calendars`, `mails`, `connectors`, `agent_acts`, `agent_reach`).

use std::path::PathBuf;
use std::sync::Arc;

use velody_logic::calendars::Calendar;
use velody_logic::means::switched;
use velody_out::acts::{Acts, Places};
use velody_out::calendar::{Calendars, Company, Error};
use velody_out::company_read::{self, ClaudeCode, KeptAt};
use velody_out::connectors::{Connectors, Consents};
use velody_out::mail::Mails;
use velody_out::microsoft::{Microsoft, Scope};
use velody_out::model_choice::Models;
use velody_out::phone::Phones;
use velody_out::reach::Reach;
use velody_store::means::Settings;

use crate::config::Config;

/// What he lets be read of his company, in the file of the means.
pub struct Consent(PathBuf);

impl Consent {
    fn settings(&self) -> Settings<'_> {
        Settings { path: &self.0 }
    }
}

impl Consents for Consent {
    fn reads(&self, scope: Scope) -> bool {
        self.settings().reads_company(scope.name())
    }

    fn allow(&self, consent: &str, on: bool) -> Result<(), Error> {
        self.settings().allow(consent, on).map_err(|why| {
            tracing::warn!("the means are not written: {why}");
            Error::Failed("OSError")
        })
    }

    fn asked_before(&self, consent: &str) -> bool {
        self.settings().asked_before(consent)
    }
}

pub struct Accounts {
    pub company: Arc<Company<ClaudeCode>>,
    pub connectors: Connectors<ClaudeCode, Consent>,
    /// Shared with the task that goes on with what has begun.
    pub acts: Arc<Acts<ClaudeCode>>,
}

impl Accounts {
    pub fn new(config: &Config, models: &Arc<Models>) -> Self {
        let kept = KeptAt { company: config.company_state.clone(), google: config.google_state.clone(), gmail: config.gmail_state.clone() };
        let claude = ClaudeCode::new(company_read::program(), kept);
        let company = Arc::new(Company::new(Microsoft::at_home(), claude.clone()));
        let calendars = Arc::new(Calendars::new(Arc::clone(&company)));
        let mails = Arc::new(Mails::new(claude.clone()));
        let connectors = Connectors::new(Arc::clone(&company), claude, Consent(config.means_file.clone()));
        // the code she runs from, which no act changes
        let code = config.backend.join("..");
        let places = Places { home: config.home.clone(), code: code.canonicalize().unwrap_or(code), run: config.agent_run.clone() };
        let means = config.means_file.clone();
        let allowed = Box::new(move |calendar| {
            let settings = Settings { path: &means };
            match calendar {
                Calendar::Company => settings.reads_company("calendar"),
                Calendar::Google => switched("calendar").is_some_and(|means| settings.allowed(means)),
            }
        });
        let acts = Acts::new(places, calendars, mails, Arc::clone(models), Reach::from_env(), Phones::from_env(), allowed);
        Self { company, connectors, acts: Arc::new(acts) }
    }
}
