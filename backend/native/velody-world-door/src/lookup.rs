//! S16 and S17, the new side: `stage/lookup.py` as its callers use it. The old side is `kit/world/slices/lookup.py`; what the
//! other parts of the stage would answer (finder, painter, solids, maps) both sides read from the case.

#[path = "../../velody-stage/src/lookup/house.rs"]
mod house;
#[path = "../../velody-stage/src/lookup/look.rs"]
mod look;
#[path = "../../velody-stage/src/lookup/sources.rs"]
mod sources;

use crate::models::stage as models;
use house::{Fail, Homes, House, Later, Others, Places};
use models::{Models, Process};
use serde_json::{Value, json};
use std::cell::{OnceCell, RefCell};
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::LocalSet;
use velody_logic::lookup::Object;
use velody_logic::sys;
use velody_out::web::Lookups;
use velody_serve::{Cancel, Clock, Stop};

const CHAT: &str = "http://127.0.0.1:10100/v1/chat/completions";

/// `between::LookUp`.
pub(crate) struct LookUp {
    pub ask: String,
    pub model: String,
    pub have: Option<Object>,
    pub location: Option<Value>,
    pub said: String,
    pub guests: bool,
    pub facts_only: bool,
    pub ahead: bool,
}

/// What the stand-ins for the other parts of the stage say, and what they were asked.
#[derive(Default)]
struct Stand {
    says: RefCell<Value>,
    asked: RefCell<Vec<String>>,
}

impl Stand {
    /// Notes the asking and gives what stands under `name`, after its delay.
    fn ask(self: &Rc<Self>, name: &'static str, with: String) -> Later<Result<Value, Fail>> {
        self.asked.borrow_mut().push(format!("{name} {with}"));
        let says = self.says.borrow();
        let value = says.get(name).cloned().unwrap_or(Value::Null);
        let after = says.get(format!("{name}_after")).and_then(Value::as_f64).unwrap_or(0.0);
        Box::pin(async move {
            // what is there at once is there at once: a timer of no time would let another part go first
            if after > 0.0 {
                tokio::time::sleep(Duration::from_secs_f64(after)).await;
            }
            match value.as_str() {
                Some("fails") => Err(house::fail("RuntimeError")),
                Some("person") => Err(Fail::Person),
                _ => Ok(value),
            }
        })
    }
}

struct Neighbours(Rc<Stand>);

fn text(value: Value) -> Result<String, Fail> {
    value.as_str().map(str::to_owned).ok_or_else(|| house::fail("TypeError"))
}

impl Others for Neighbours {
    fn photos(&self, en: String, ko: String, free: bool, product: bool) -> Later<Result<Vec<Value>, Fail>> {
        let of_goods = if product { "|product" } else { "" };
        let asked = self.0.ask("photos", format!("{en}|{ko}|{free}{of_goods}"));
        Box::pin(async move { Ok(asked.await?.as_array().cloned().unwrap_or_default()) })
    }

    fn cut(&self, photo: String) -> Later<Result<String, Fail>> {
        let asked = self.0.ask("cut", photo.clone());
        Box::pin(async move {
            let cut = asked.await?;
            Ok(cut.as_str().map_or_else(|| format!("cut-{photo}"), str::to_owned))
        })
    }

    fn solid(&self, en: String, ko: String) -> Later<Result<Option<Object>, Fail>> {
        let asked = self.0.ask("solid", format!("{en}|{ko}"));
        Box::pin(async move { Ok(asked.await?.as_object().cloned()) })
    }

    fn order(&self, source: String) -> Later<Result<Option<String>, Fail>> {
        let asked = self.0.ask("order", source);
        Box::pin(async move {
            let key = asked.await?;
            if key.is_null() { Ok(None) } else { text(key).map(Some) }
        })
    }

    fn making(&self, file: &Path) -> bool {
        let name = file.file_name().and_then(|name| name.to_str()).unwrap_or("");
        self.0.asked.borrow_mut().push(format!("making {name}"));
        self.0.says.borrow().get("making").and_then(Value::as_bool).unwrap_or(false)
    }

    fn paint(&self, lat: Value, lon: Value, zoom: u32) -> Later<Result<String, Fail>> {
        let asked = self.0.ask("paint", format!("{lat} {lon} {zoom}"));
        Box::pin(async move { text(asked.await?) })
    }
}

struct Home(Rc<House>);

impl Homes for Home {
    fn house(self: &Rc<Self>) -> Result<Rc<House>, Fail> {
        Ok(Rc::clone(&self.0))
    }
}

/// What one case keeps between its calls.
#[derive(Default)]
pub(crate) struct State {
    home: OnceCell<Rc<Home>>,
    stand: Rc<Stand>,
    /// Where what goes on after an answer lives.
    loop_thread: LocalSet,
}

fn work_log() -> PathBuf {
    sys::env_var("TMPDIR").map_or_else(|_unset| PathBuf::from("/tmp"), PathBuf::from).join("context.db")
}

impl State {
    fn home(&self) -> Result<Rc<Home>, Fail> {
        if let Some(home) = self.home.get() {
            return Ok(Rc::clone(home));
        }
        let user = sys::home_dir();
        let share = user.join(".local/share/velody");
        let materials = share.join("stage/materials");
        std::fs::create_dir_all(&materials)?;
        let at = Places {
            state: share.join("state.json"),
            work_log: work_log(),
            materials,
            models_file: user.join(".config/velody/models.json"),
            stage_url: "http://100.97.34.29:8122".to_owned(),
            map_credit: "© OpenStreetMap contributors",
        };
        let clock = Clock::system();
        let models = Models::new(Process::default(), clock.clone(), CHAT);
        let web = Arc::new(Lookups::in_session("0".repeat(32)));
        let house = House::new(clock, models, web, at, Box::new(Neighbours(Rc::clone(&self.stand))))?;
        Ok(Rc::clone(self.home.get_or_init(|| Rc::new(Home(house)))))
    }

    /// Waits for what goes on after the answer.
    pub(crate) async fn settle(&self) {
        // the old side gives a thread that goes on 30 s as well
        if let Some(home) = self.home.get() {
            let _still_under_way = tokio::time::timeout(Duration::from_secs(30), self.loop_thread.run_until(home.0.settle())).await;
        }
    }
}

fn kind(why: &Fail) -> &'static str {
    match why {
        Fail::Lookup => "LookupError",
        Fail::Person | Fail::Other(_) => "failed",
    }
}

fn stopped(why: Stop) -> Fail {
    match why {
        Stop::Cancelled => house::fail("CancelledError"),
        Stop::Failed(why) => why.downcast_ref::<Fail>().cloned().unwrap_or_else(|| Fail::Other(why.to_string())),
    }
}

pub(crate) async fn call(state: &State, name: &str, args: &[Value]) -> Value {
    let got = state.loop_thread.run_until(Box::pin(asked(state, name, args))).await;
    let mut others = state.stand.asked.take();
    others.sort();
    match got {
        Ok(value) => json!({"got": {"value": value, "others": others}}),
        Err(why) => {
            // for whoever reads the judge's log
            sys::report(format_args!("{name}: {why}"));
            json!({"raises": kind(&why), "others": others})
        }
    }
}

fn arg(args: &[Value], at: usize) -> Value {
    args.get(at).cloned().unwrap_or(Value::Null)
}

fn string(args: &[Value], at: usize) -> String {
    args.get(at).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn flag(args: &[Value], at: usize) -> bool {
    args.get(at).and_then(Value::as_bool).unwrap_or(false)
}

fn given(value: Value) -> Option<Value> {
    (!value.is_null()).then_some(value)
}

fn looked_up(args: &[Value]) -> LookUp {
    LookUp {
        ask: string(args, 0),
        model: string(args, 1),
        have: args.get(2).and_then(Value::as_object).cloned(),
        location: given(arg(args, 3)),
        said: string(args, 4),
        guests: flag(args, 5),
        facts_only: flag(args, 6),
        ahead: flag(args, 7),
    }
}

async fn asked(state: &State, name: &str, args: &[Value]) -> Result<Value, Fail> {
    if name == "lookup.stand_ins" {
        *state.stand.says.borrow_mut() = arg(args, 0);
        return Ok(Value::Null);
    }
    if name == "lookup.log" {
        let path = work_log();
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        let db = velody_store::db::connect(&path).map_err(|why| Fail::Other(why.to_string()))?;
        // Only the disposable fixture writer skips disk flushes. The product opens its own read connection.
        db.pragma_update(None, "synchronous", "OFF")
            .and_then(|()| db.execute_batch(args.first().and_then(Value::as_str).unwrap_or("")))
            .map_err(|why| Fail::Other(why.to_string()))?;
        return Ok(Value::Null);
    }
    let home = state.home()?;
    let house = Rc::clone(&home.0);
    let never = Cancel::new();
    Ok(match name {
        "lookup.look_up" => Value::Object(look::look_up(&home, looked_up(args), &never).await.map_err(stopped)?),
        "lookup.stream" => {
            let mut parts = look::look_up_stream(&home, looked_up(args), &never);
            let mut all = Vec::new();
            while let Some(part) = parts.recv().await {
                all.push(Value::Object(part.map_err(stopped)?));
            }
            Value::Array(all)
        }
        "lookup.named" => {
            let found = look::named(&home, string(args, 0), arg(args, 1), string(args, 2), &never).await.map_err(stopped)?;
            Value::Object(found)
        }
        "lookup.money" => {
            let rows = |at| args.get(at).and_then(Value::as_array).cloned().unwrap_or_default();
            let elsewhere = Rc::new(RefCell::new(Vec::new()));
            let (told, broken) = (Rc::clone(&elsewhere), flag(args, 4));
            let search: sources::Elsewhere = Box::new(move |query| {
                told.borrow_mut().push(Value::from(query));
                Box::pin(std::future::ready(if broken { Err(Stop::from(house::fail("RuntimeError"))) } else { Ok(()) }))
            });
            let out = sources::money_and_sums(&home, rows(0), rows(1), search, string(args, 2), rows(3), &never).await;
            json!({"out": out.map_err(stopped)?, "elsewhere": elsewhere.take()})
        }
        "lookup.amounts" => json!(sources::amounts_in(&string(args, 0))),
        "lookup.youtube" => Value::Array(look::youtube(&house, &string(args, 0)).await?),
        "lookup.place_name" => sources::place_name(&house, &arg(args, 0), &arg(args, 1)).await?,
        "lookup.find_place" => Value::Object(Object::clone(&*sources::find_place(&house, &string(args, 0)).await?)),
        "lookup.route" => Value::Object(sources::route(&house, string(args, 0), string(args, 1), given(arg(args, 2))).await?),
        "lookup.nearby" => Value::Object(sources::nearby(&house, &string(args, 0), given(arg(args, 1)).as_ref()).await?),
        "lookup.chart" => Value::Object(sources::chart(&house, &string(args, 0), given(arg(args, 1))).await?),
        "lookup.weather" => {
            Value::Object(sources::weather(&house, given(arg(args, 0)).as_ref(), &string(args, 1), &string(args, 2)).await?)
        }
        _ => return Err(Fail::Other(format!("not asked: {name} {}", io::ErrorKind::Unsupported))),
    })
}
