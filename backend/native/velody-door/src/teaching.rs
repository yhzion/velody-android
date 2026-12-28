use crate::args::{Answer, Args, Asked, NotAsked, got};
use crate::helpers::raw;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use velody_logic::py::num::float_str;
use velody_logic::teaching::{self, Place};

/// The fields of a `Teaching` that its buttons look at.
#[derive(Deserialize)]
struct Lesson {
    at: i64,
    steps: Vec<Value>,
    playing: bool,
    steered: bool,
}

fn place(args: &Args) -> Result<Place, NotAsked> {
    let lesson: Lesson = args.read(0, "self", None)?;
    let steps = i64::try_from(lesson.steps.len()).map_err(|wrong| NotAsked(wrong.to_string()))?;
    Ok(Place { at: lesson.at, steps, playing: lesson.playing, steered: lesson.steered })
}

fn after(place: &Place) -> Asked {
    let changed = json!({"at": place.at, "steered": place.steered});
    Ok(Answer::After(Value::Null, Map::from_iter([("0".to_owned(), changed)])))
}

/// A clip as the voice model gives it: numbers of 32 bits.
fn clip(args: &Args) -> Result<Vec<f32>, NotAsked> {
    let samples: Vec<f64> = args.read(0, "audio", None)?;
    let narrow = |x: f64| {
        let near = x as f32;
        // the threshold itself compares another way in 64 bits than in 32
        (f64::from(near) == x && near != 0.012).then_some(near).ok_or_else(|| NotAsked("no number of 32 bits".to_owned()))
    };
    samples.into_iter().map(narrow).collect()
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "onset" => {
            let clip = clip(args)?;
            let (begins, ends) = teaching::onset(&clip);
            // numpy's numbers are written down as numpy writes them
            let numpy = |at: f64| json!({"$float": format!("np.float64({})", float_str(at))});
            let loud = begins != 0.0 || ends != clip.len() as f64 / 24_000.0;
            got(if loud { (numpy(begins), numpy(ends)) } else { (json!(begins), json!(ends)) })
        }
        "Teaching.steer" => {
            let button = raw(args, 1, "do")?.as_str().ok_or_else(|| NotAsked("a button is named".to_owned()))?;
            let mut place = place(args)?;
            place.steer(button);
            after(&place)
        }
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
