//! Whether she may speak, as it is kept for the next time he connects.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Map, Value};
use tokio::io::duplex;
use tokio::task::LocalSet;
use velody_gateway::config::Config;
use velody_gateway::deps::{Deps, Later};
use velody_gateway::gateway::Core;
use velody_gateway::line;
use velody_gateway::phone::{Phone, PhoneRef};
use velody_gateway::spawn::Tasks;
use velody_gateway::support::{self, Hands, Support};
use velody_serve::socket::{self, Limits};
use velody_serve::{Cancel, Chance, Clock, Ids, Stop};
use velody_store::support_store::Store;

/// Nothing around it answers.
struct Still;

impl Hands for Still {
    fn goes_silent(&self, _phone: PhoneRef) -> Later<Result<(), Stop>> {
        Box::pin(async { Ok(()) })
    }

    fn may_speak(&self, _phone: PhoneRef) -> Later<Result<(), Stop>> {
        Box::pin(async { Ok(()) })
    }

    fn unheard(&self, _phone: PhoneRef, _words: String) -> Later<Result<(), Stop>> {
        Box::pin(async { Ok(()) })
    }

    fn lyrics_now(&self, _phone: &PhoneRef) -> String {
        String::new()
    }

    fn support(&self, _device: &str, _state: &Map<String, Value>) {}

    fn card(&self, _device: &str, _card: &Value) {}

    fn cards_away(&self, _device: &str) {}

    fn ask(&self, _role: &'static str, _system: String, _user: String, _max_tokens: i64, _within: f64) -> Later<Result<String, String>> {
        Box::pin(async { Ok("{}".to_owned()) })
    }

    fn sense(&self, _audio: Rc<Vec<f32>>) -> Later<Result<Vec<(String, f64)>, String>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// He says where he is and switches support on at once. If what is kept were the state of before the switch, she would speak in
/// his meeting as soon as the phone connects again.
#[tokio::test(flavor = "current_thread")]
async fn what_he_switched_last_is_kept_although_he_said_where_he_is_at_the_same_moment() {
    let room = std::env::temp_dir().join(format!("velody-support-mode-{}", std::process::id()));
    std::fs::create_dir_all(&room).expect("a folder");
    let mut config = Config::read().expect("surroundings");
    config.support_db = room.join("support.db");
    let store = Arc::new(Store::new(&config.support_db).expect("a store"));
    let core = Core::new(config, Clock::system(), Ids::Random, Chance::Random, Deps::default()).expect("a gateway");
    let wrong = LocalSet::new()
        .run_until(async {
            let (near, _far) = duplex(1 << 16);
            let (socket, _incoming) = socket::open(near, Limits::new(1 << 16), Clock::system(), &Cancel::new()).await;
            let state = line::State { socket, aecho_declared: false };
            let mut phone = Phone::new(Rc::clone(&core), "0123456789ab".to_owned(), state, &Cancel::new());
            phone.device = "d".to_owned();
            let phone = Rc::new(RefCell::new(phone));
            let support = Support::with(&core, &phone, Rc::new(Still), Arc::clone(&store)).expect("support");
            phone.borrow_mut().support = Some(support);
            let tasks = Tasks::new(&Cancel::new());
            let mut wrong = 0;
            for turn in 0..12 {
                let on = turn % 2 == 0;
                let (says, switches) = (Rc::clone(&phone), Rc::clone(&phone));
                let says = tasks.spawn("says", |_| async move { support::touched(&says, "situation", "meeting").await });
                let switches = tasks.spawn("switches", move |_| async move { support::switch(&switches, on, "").await });
                says.done().await;
                switches.done().await;
                if store.mode("d").expect("a mode").on != on {
                    wrong += 1;
                }
            }
            support::close(&phone);
            wrong
        })
        .await;
    std::fs::remove_dir_all(&room).expect("removed");
    assert_eq!(wrong, 0, "of 12");
}
