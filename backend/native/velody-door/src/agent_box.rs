use crate::args::{Answer, Args, Asked, NotAsked, base64, got};
use serde::Serialize;
use serde_json::{Map, Value};
use velody_logic::agent_box::{self, Job, Refused};

fn answer(of: Result<impl Serialize, Refused>) -> Asked {
    match of {
        Ok(kept) => got(kept),
        Err(Refused::NotOurs(why)) => Ok(Answer::Says("ValueError", why.to_owned())),
        Err(Refused::Misshapen(_)) => Err(NotAsked("not shaped as a request".to_owned())),
    }
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    args.json_keys()?;
    let given = |name| args.read::<Map<String, Value>>(0, name, None);
    match name {
        "reach" => {
            #[derive(serde::Deserialize)]
            struct Spec {
                private: bool,
                means: Option<Vec<String>>,
                chore: Option<bool>,
            }
            let spec: Spec = args.read(0, "spec", None)?;
            let left_out = |field: &str| NotAsked(format!("a job without {field}"));
            got(agent_box::reach(&if spec.private {
                Job::Private { means: spec.means.as_deref().ok_or_else(|| left_out("means"))? }
            } else if spec.chore.ok_or_else(|| left_out("chore"))? {
                Job::Chore
            } else {
                Job::Open
            }))
        }
        "model_request" => {
            let body: Map<String, Value> = serde_json::from_slice(&args.bytes(0, "body")?).map_err(|e| NotAsked(e.to_string()))?;
            answer(agent_box::model_request(&body, &args.texts(1, "models")?).map(|kept| base64(&kept)))
        }
        "_plain" => {
            let keys = args.texts(1, "keys")?;
            got(agent_box::plain(&given("given")?, &keys.iter().map(String::as_str).collect::<Vec<_>>()))
        }
        "_message" => answer(agent_box::message(&Value::Object(given("message")?))),
        "_part" => answer(agent_box::part(&Value::Object(given("part")?))),
        "_tool" => answer(agent_box::tool(&Value::Object(given("tool")?))),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
