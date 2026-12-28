//! What becomes of an order, and of his yes or no to a question that waits.

use super::{attributes_at, context, held, live_offers, now_of, without_answer};
use crate::answer::{after, deeds, fields, object, question, typed};
use crate::args::{Answer, Args, Asked, NotAsked, value};
use serde_json::{Value, json};
use velody_logic::actions::Patterns;
use velody_logic::actions::offers::{self, Decided, Kind, Order, Owned, Waiting};
use velody_logic::answer::Turn;
use velody_logic::py::value as python;

/// The deeds that the rules of this module put into a `Ready` or a `Question`.
pub(super) enum Deed<'a> {
    /// The one that whoever asks has given, with the order and whether he has agreed to it.
    Order {
        told: &'a str,
        agreed: bool,
    },
    /// Puts the same question about another order.
    Again,
    /// Tells the stage his wish for the screen of the song.
    Wish,
    Withdraw {
        waits: &'a str,
    },
    Carry,
}

impl Deed<'_> {
    pub(super) fn told(&self) -> Value {
        match self {
            Deed::Order { told, agreed } => json!({"name": "Fn", "kwargs": {"order": told, "agreed": agreed}}),
            Deed::Again => json!({"name": "Actions.own.<locals>.ask"}),
            Deed::Wish => json!({"name": "Actions.wish.<locals>.tell"}),
            Deed::Withdraw { waits } => json!({"name": "Actions.withdraw", "kwargs": {"waits": waits}}),
            Deed::Carry => json!({"name": "Actions.decide.<locals>.run"}),
        }
    }
}

/// The dataclass `Ready` with these fields, and Python's defaults for the rest.
pub(super) fn ready<const N: usize>(given: [(&str, Value); N]) -> Value {
    let mut whole = fields([
        ("run", Value::Null),
        ("after_words", json!(false)),
        ("told", json!("")),
        ("done", json!("")),
        ("remake", Value::Null),
        ("propose", Value::Null),
        ("settled", json!(false)),
        ("aloud", json!(false)),
    ]);
    whole.extend(fields(given));
    Value::Object(whole)
}

pub(super) fn own(p: &Patterns, args: &Args) -> Asked {
    let session = attributes_at(args, 1, "session")?;
    let mut context = context(&session)?;
    let given = object(args, 2, "turn")?;
    let turn: Turn = typed(&Value::Object(given.clone()))?;
    let raw = args.json_keys()?.arg(3, "raw", None).ok_or_else(|| NotAsked("missing argument raw".to_owned()))?;
    let written = rule!(offers::takes_orders(raw.as_str(), held(&given, "strange")?));
    let (_, at) = now_of(args)?;
    if !live_offers(&mut context, at)? {
        return Ok(Answer::Raises("KeyError"));
    }
    let kind = match args.read::<String>(5, "kind", None)?.as_str() {
        "order" => Kind::Order,
        "build" => Kind::Build,
        "memory" => Kind::Memory,
        _ => return Err(NotAsked("an order is for a tab, the app or the memory".to_owned())),
    };
    let way: String = args.read(6, "way", Some("이렇게 할까요?".to_owned()))?;
    let tabs: Vec<String> = args.read(7, "tabs", Some(Vec::new()))?;
    let last: Option<(String, f64)> = context.get("last_order").map(typed).transpose()?;
    let order = Order { written, kind, tabs: &tabs, last: last.as_ref().map(|(order, at)| (order.as_str(), *at)), waiting: None };
    if given.get("on").is_some_and(|on| !on.is_null() && !on.is_object()) {
        return Err(NotAsked("what is on the screen is a question".to_owned()));
    }
    let (said, told) = match rule!(offers::own(p, &turn, &order)) {
        Owned::Yes => {
            return Err(NotAsked("his yes to the order that waits: the case cannot say that it is that very question".to_owned()));
        }
        Owned::Run(told) => {
            let run = Deed::Order { told: &told, agreed: false }.told();
            let said = ready([("run", run), ("told", json!(told)), ("remake", Deed::Again.told())]);
            (said, told)
        }
        Owned::Ask { told, button, .. } => {
            let does = Deed::Order { told: &told, agreed: true }.told();
            let said = question(fields([
                ("text", json!(format!("'{told}' {way}"))),
                ("buttons", value(offers::yes_no())?),
                ("pressed", json!([does, null])),
                ("does", if button { Value::Null } else { does }),
                ("kind", json!(kind.word())),
                ("say", json!(offers::AGREED)),
                ("told", json!(told)),
                ("remake", Deed::Again.told()),
                ("button", json!(button)),
            ]));
            (Value::Object(said), told)
        }
    };
    let mut sent = turn.sent;
    sent.push(told);
    after(said, [(1, fields([("context", deeds(&Value::Object(context)))])), (2, fields([("sent", json!(sent))]))])
}

pub(super) fn decide(p: &Patterns, args: &Args) -> Asked {
    let session = attributes_at(args, 1, "session")?;
    let mut context = context(&session)?;
    let turn: Turn = args.read(2, "turn", None)?;
    let asked = object(args, 3, "question")?;
    let waiting: Waiting = typed(&Value::Object(asked.clone()))?;
    let approved: bool = args.read(4, "approved", None)?;
    let on_screen: bool = args.read(5, "on_screen", Some(true))?;
    let (_, at) = now_of(args)?;
    if !live_offers(&mut context, at)? {
        return Ok(Answer::Raises("KeyError"));
    }
    let offered = context.get("offers").and_then(|offers| offers.get(&waiting.waits));
    let Some(offered) = offered else { return Ok(Answer::Raises("KeyError")) };
    let songs = offered.get("tracks").is_some_and(python::truthy);
    let said = match rule!(offers::decide(p, &turn, &waiting, approved, on_screen, songs)) {
        Decided::Withdraw => ready([("run", Deed::Withdraw { waits: &waiting.waits }.told())]),
        Decided::Run { later } => ready([("run", Deed::Carry.told()), ("after_words", json!(later))]),
        Decided::Again { hint, repeated, heard, readings, until } => {
            let Value::Object(mut again) = deeds(&Value::Object(question(asked))) else {
                return Err(NotAsked("a question is an object".to_owned()));
            };
            let changes = [
                ("hint", json!(hint)),
                ("repeated", json!(repeated)),
                ("heard", json!(heard)),
                ("voice", Value::Null),
                ("read", json!(false)),
                ("readings", json!(readings)),
                ("until", json!(until)),
            ];
            again.extend(fields(changes));
            let Some(Value::Object(offers)) = context.get_mut("offers") else { return Err(NotAsked("offers are an object".to_owned())) };
            if waiting.waits == "action" {
                offers.shift_remove("action");
            } else if let Some(Value::Object(offer)) = offers.get_mut(&waiting.waits) {
                offer.insert("question".to_owned(), again.get("text").cloned().unwrap_or_default());
                offer.insert("again".to_owned(), Value::Object(again.clone()));
            }
            Value::Object(again)
        }
    };
    after(said, [(1, fields([("context", deeds(&Value::Object(context)))]))])
}
