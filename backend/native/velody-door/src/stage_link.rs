use crate::args::{Answer, Args, Asked, NotAsked, value};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use velody_logic::stage_link::{self, Lookups, Message, Outbox, Sound, Speech};

/// What the clock that only goes on shows while Python is asked.
const NOW: f64 = 5000.0;

/// The link of a case: what waits for the line, and who waits for an answer.
struct Link {
    written: Value,
    connected: bool,
    outbox: Outbox,
    lookups: Lookups,
}

fn read<T: DeserializeOwned>(written: &Value, name: &str) -> Result<T, NotAsked> {
    T::deserialize(&written[name]).map_err(|wrong| NotAsked(format!("{name}: {wrong}")))
}

impl Link {
    fn of(args: &Args) -> Result<Self, NotAsked> {
        let written: Value = args.read(0, "self", None)?;
        let waiting: Map<String, Value> = read(&written, "_lookups")?;
        // of a future only whether it is done counts here
        let done = |task: &Value| task.pointer("/$task/done").or_else(|| task.pointer("/$stub/done()")) == Some(&Value::Bool(true));
        let lookups = Lookups(waiting.iter().map(|(moment, task)| (moment.clone(), done(task).then_some(Value::Null))).collect());
        Ok(Link { connected: read(&written, "connected")?, outbox: Outbox(read(&written, "_outbox")?), lookups, written })
    }

    /// The object as it is afterwards.
    fn after(mut self) -> Asked {
        self.written["connected"] = json!(self.connected);
        self.written["_outbox"] = value(&self.outbox.0)?;
        if let Some(waiting) = self.written["_lookups"].as_object_mut() {
            waiting.retain(|moment, _| self.lookups.0.iter().any(|(one, _)| one == moment));
        }
        Ok(Answer::After(Value::Null, Map::from_iter([("0".to_owned(), self.written)])))
    }

    fn send(mut self, message: Message) -> Asked {
        self.outbox.send(NOW, self.connected, message, &mut self.lookups);
        self.written["_wake"] = json!({"$event": true});
        self.after()
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let text = |place, name| args.read::<String>(place, name, None);
    let any = |place, name| args.read::<Value>(place, name, None);
    let flag = |place, name| args.read::<bool>(place, name, Some(false));
    let number = |place, name| args.read::<i64>(place, name, None);
    let Some(method) = name.strip_prefix("StageLink.") else {
        return Err(NotAsked(format!("not ported: {name}")));
    };
    let mut link = Link::of(args)?;
    let message = match method {
        "_send" => {
            let written: Value = args.read(1, "message", None)?;
            let message = Message::deserialize(&written).map_err(|wrong| NotAsked(wrong.to_string()))?;
            if value(&message)? != written {
                return Err(NotAsked("more than a message of its kind holds".to_owned()));
            }
            message
        }
        "_settle" => {
            let data: Option<Value> = args.read(2, "data", None)?;
            link.lookups.settle(&args.read::<Option<String>>(1, "moment", None)?.unwrap_or_default(), data);
            return link.after();
        }
        "_lost" => {
            link.connected = false;
            link.outbox.lost(NOW, &mut link.lookups);
            return link.after();
        }
        "begin" => Message::Begin { id: text(1, "moment")? },
        "saying" => Message::saying(
            text(1, "moment")?,
            number(2, "n")?,
            number(3, "first")?,
            number(4, "last")?,
            args.number(5, "wait")?,
            args.number(6, "lasts")?,
        ),
        "said" => Message::Saying { id: text(1, "moment")?, sound: Sound::Over { done: true } },
        "answered" => Message::Answered { id: text(1, "moment")?, n: number(2, "n")?, said: text(3, "words")? },
        "thought" => Message::Speech { id: text(1, "moment")?, speech: Speech::Thought { thought: text(2, "text")? } },
        "facts" => Message::Facts { id: text(1, "moment")?, data: any(2, "data")?, private: flag(3, "private")? },
        "outside" => {
            let location: Option<Map<String, Value>> = args.read(2, "location", None)?;
            Message::Outside { device: text(1, "device")?, location: stage_link::neighbourhood(location.as_ref()) }
        }
        "perform" => Message::Perform { device: text(1, "device")?, track: any(2, "track")? },
        "prepare" => Message::Prepare { device: text(1, "device")?, track: any(2, "track")? },
        "scout" => {
            let tracks: Vec<Map<String, Value>> = args.read(1, "tracks", None)?;
            Message::Scout { tracks: tracks.iter().map(stage_link::short).collect() }
        }
        "lyrics" => Message::Lyrics { track: any(1, "track")? },
        "support" => Message::Support { device: text(1, "device")?, state: any(2, "state")? },
        "queue" => Message::Queue { device: text(1, "device")?, jobs: args.read(2, "jobs", None)? },
        "card" => Message::Card { device: text(1, "device")?, card: any(2, "card")? },
        "card_away" => Message::CardAway { device: text(1, "device")?, id: args.read(2, "id", Some(String::new()))? },
        "navigation" => {
            let way: Map<String, Value> = args.read(2, "message", None)?;
            if !link.connected {
                return link.after();
            }
            Message::Navigation { device: text(1, "device")?, way }
        }
        "clear" => Message::Clear { device: text(1, "device")?, anew: flag(2, "anew")?, song: flag(3, "song")? },
        "show" | "teach" | "speech" => return Err(NotAsked("makes a new random id".to_owned())),
        _ => return Err(NotAsked(format!("not ported: {name}"))),
    };
    link.send(message)
}
