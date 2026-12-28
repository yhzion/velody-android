use crate::args::{Answer, Args, Asked, NotAsked, base64, got};
use crate::side_talk::{changed, float, number};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::collections::VecDeque;
use velody_logic::voice_gateway::card::{self, Card};
use velody_logic::voice_gateway::gate::{HearingGate, Passed};
use velody_logic::voice_gateway::segments::VadSegmenter;
use velody_logic::voice_gateway::sound::{self, SAMPLE_RATE, WavError};
use velody_logic::voice_gateway::turns::{TAP_IDLE_SECONDS, TurnClock};

type Fields = Map<String, Value>;

/// A frame of a case: its samples, and as it stands there.
struct Frame {
    samples: Vec<f32>,
    as_given: Value,
}

impl AsRef<[f32]> for Frame {
    fn as_ref(&self) -> &[f32] {
        &self.samples
    }
}

fn no(why: &str) -> NotAsked {
    NotAsked(why.to_owned())
}

/// `{"__array_interface__": {"data": float32 bytes}}`: an array of the case's own making, which Python can encode again.
fn frame(value: &Value) -> Result<Frame, NotAsked> {
    let data = value.get("__array_interface__").and_then(|array| array.get("data")).ok_or_else(|| no("no array of samples"))?;
    let bytes = Args::from_line(&json!({ "args": [data] })).bytes(0, "data")?;
    let (samples, odd) = bytes.as_chunks::<4>();
    if !odd.is_empty() {
        return Err(no("half a sample"));
    }
    Ok(Frame { samples: samples.iter().map(|sample| f32::from_le_bytes(*sample)).collect(), as_given: value.clone() })
}

fn part<T: DeserializeOwned>(fields: &Fields, name: &str) -> Result<T, NotAsked> {
    let value = fields.get(name).ok_or_else(|| no(name))?;
    serde_json::from_value(value.clone()).map_err(|wrong| NotAsked(format!("{name}: {wrong}")))
}

fn frames(fields: &Fields, name: &str) -> Result<Vec<Frame>, NotAsked> {
    fields.get(name).and_then(Value::as_array).ok_or_else(|| no(name))?.iter().map(frame).collect()
}

fn shown(frames: &[Frame]) -> Value {
    frames.iter().map(|frame| frame.as_given.clone()).collect()
}

fn vad(given: &Fields) -> Result<VadSegmenter<Frame>, NotAsked> {
    let count = |name: &str| part::<usize>(given, name);
    let measure = |name: &str| number(given.get(name).ok_or_else(|| no(name))?);
    let mut vad = VadSegmenter::new(
        count("start_frames")?,
        count("end_frames")?,
        count("preroll")?,
        count("min_frames")?,
        count("max_frames")?,
        measure("ratio")?,
        measure("floor")?,
    );
    vad.noise = measure("noise")?;
    vad.recent = frames(given, "_recent")?;
    vad.speech = frames(given, "speech")?;
    vad.lead = count("_lead")?;
    vad.voiced_run = count("_voiced_run")?;
    vad.quiet_run = count("_quiet_run")?;
    vad.tail = count("tail")?;
    vad.active = part(given, "active")?;
    Ok(vad)
}

fn vad_fields(vad: &VadSegmenter<Frame>) -> Fields {
    let Value::Object(fields) = json!({
        "start_frames": vad.start_frames, "end_frames": vad.end_frames, "preroll": vad.preroll, "min_frames": vad.min_frames,
        "max_frames": vad.max_frames, "ratio": float(vad.ratio), "noise": float(vad.noise), "floor": float(vad.floor),
        "_recent": shown(&vad.recent), "_lead": vad.lead, "speech": shown(&vad.speech), "_voiced_run": vad.voiced_run,
        "_quiet_run": vad.quiet_run, "active": vad.active, "tail": vad.tail
    }) else {
        return Fields::new();
    };
    fields
}

fn gate(given: &Fields) -> Result<HearingGate<Frame>, NotAsked> {
    let count = |name: &str| part::<usize>(given, name);
    let measure = |name: &str| number(given.get(name).ok_or_else(|| no(name))?);
    let mut gate = HearingGate::new(measure("ratio")?, measure("absolute")?, measure("floor")?, [0.0; 4]);
    gate.window = count("window")?;
    gate.open_frames = count("open_frames")?;
    gate.hang_frames = count("hang_frames")?;
    gate.preroll = count("preroll")?;
    let levels = given.get("_levels").and_then(Value::as_array).ok_or_else(|| no("_levels"))?;
    gate.levels = levels.iter().map(number).collect::<Result<VecDeque<f64>, _>>()?;
    gate.recent = frames(given, "_recent")?;
    gate.voiced_run = count("_voiced_run")?;
    gate.quiet_run = count("_quiet_run")?;
    gate.is_open = part(given, "is_open")?;
    if gate.preroll == 0 {
        return Err(no("a pre-roll of no frames"));
    }
    Ok(gate)
}

fn gate_fields(gate: &HearingGate<Frame>) -> Fields {
    let levels: Vec<Value> = gate.levels.iter().map(|level| float(*level)).collect();
    let Value::Object(fields) = json!({
        "ratio": float(gate.ratio), "absolute": float(gate.absolute), "floor": float(gate.floor), "window": gate.window,
        "open_frames": gate.open_frames, "hang_frames": gate.hang_frames, "preroll": gate.preroll, "_levels": levels,
        "_recent": shown(&gate.recent), "_voiced_run": gate.voiced_run, "_quiet_run": gate.quiet_run, "is_open": gate.is_open
    }) else {
        return Fields::new();
    };
    fields
}

/// What a method answered, and what is different in its object.
fn after(answer: Value, before: &Fields, now: Fields) -> Answer {
    let new = changed(before, now);
    let after = if new.is_empty() { Map::new() } else { Map::from_iter([("0".to_owned(), Value::Object(new))]) };
    Answer::After(answer, after)
}

fn object(args: &Args) -> Result<&Fields, NotAsked> {
    args.positional.first().and_then(Value::as_object).ok_or_else(|| no("no object"))
}

fn argument<'a>(args: &'a Args, place: usize, name: &str) -> Result<&'a Value, NotAsked> {
    args.arg(place, name, None).ok_or_else(|| NotAsked(format!("missing argument {name}")))
}

fn segmenter(name: &str, args: &Args) -> Asked {
    let given = object(args)?;
    if name == "__init__" {
        let count = |place, name, default| args.read::<usize>(place, name, Some(default));
        let measure = |place, name, default| args.arg(place, name, None).map_or(Ok(default), number);
        let vad: VadSegmenter<Frame> = VadSegmenter::new(
            count(1, "start_frames", 2)?,
            count(2, "end_frames", 5)?,
            count(3, "preroll", 3)?,
            count(4, "min_frames", 3)?,
            count(5, "max_frames", 222)?,
            measure(6, "ratio", 3.0)?,
            measure(7, "floor", 0.004)?,
        );
        return Ok(after(Value::Null, &Fields::new(), vad_fields(&vad)));
    }
    let mut vad = vad(given)?;
    let before = vad_fields(&vad);
    let answer = match name {
        "threshold" => float(vad.threshold()),
        "quiet" => json!(vad.quiet()),
        "begins" => json!(vad.begins()),
        "feed" => Value::Array(vad.feed(frame(argument(args, 1, "frame")?)?).map(|sound| json!(sound)).into_iter().collect()),
        "flush" => json!(vad.flush()),
        _ => return Err(NotAsked(format!("VadSegmenter.{name} is not ported"))),
    };
    Ok(after(answer, &before, vad_fields(&vad)))
}

fn hearing(name: &str, args: &Args) -> Asked {
    let mut gate = gate(object(args)?)?;
    let before = gate_fields(&gate);
    let answer = match name {
        "noise_floor" => float(gate.noise_floor()),
        "threshold" => float(gate.threshold()),
        "set_floor" => {
            gate.set_floor(argument(args, 1, "floor")?);
            Value::Null
        }
        "feed" => {
            // A list of the case grows where the deque of the product drops its oldest.
            if gate.levels.len() >= gate.window {
                return Err(no("more levels than the window has"));
            }
            let silence = |samples| json!([vec![0.0; samples]]);
            match gate.feed(frame(argument(args, 1, "frame")?)?) {
                Passed::Silence(samples) => silence(samples),
                Passed::Preroll(frames) => shown(&frames),
                Passed::Frame(frame) => json!([frame.as_given]),
            }
        }
        _ => return Err(NotAsked(format!("HearingGate.{name} is not ported"))),
    };
    Ok(after(answer, &before, gate_fields(&gate)))
}

fn turn_clock(given: &Fields) -> Result<TurnClock, NotAsked> {
    let time = |name: &str| number(given.get(name).ok_or_else(|| no(name))?);
    let held = match given.get("held").ok_or_else(|| no("held"))? {
        Value::Null => None,
        _ => Some(part(given, "held")?),
    };
    Ok(TurnClock {
        started: time("started")?,
        last_user_voice: time("last_user_voice")?,
        last_assistant_voice: time("last_assistant_voice")?,
        user_spoke: part(given, "user_spoke")?,
        assistant_spoke: part(given, "assistant_spoke")?,
        busy: part(given, "busy")?,
        held,
        let_go_at: time("let_go_at")?,
        last_words: time("last_words")?,
    })
}

fn turn_fields(turn: &TurnClock) -> Fields {
    let Value::Object(fields) = json!({
        "started": float(turn.started), "last_user_voice": float(turn.last_user_voice),
        "last_assistant_voice": float(turn.last_assistant_voice), "user_spoke": turn.user_spoke,
        "assistant_spoke": turn.assistant_spoke, "busy": turn.busy, "held": turn.held,
        "let_go_at": float(turn.let_go_at), "last_words": float(turn.last_words)
    }) else {
        return Fields::new();
    };
    fields
}

fn clock(name: &str, args: &Args) -> Asked {
    let mut clock = turn_clock(object(args)?)?;
    let now = number(argument(args, 1, "now")?)?;
    let answer = match name {
        "user_voice" => {
            clock.user_voice(now);
            Value::Null
        }
        "assistant_voice" => {
            clock.assistant_voice(now);
            Value::Null
        }
        "finished" => {
            let idle = args.arg(2, "idle_seconds", None).map_or(Ok(TAP_IDLE_SECONDS), number)?;
            json!(clock.finished(now, idle))
        }
        _ => return Err(NotAsked(format!("TurnClock.{name} is not ported"))),
    };
    // All of its fields: a case may give a whole number where the clock then has the same as a float, which Python tells apart.
    Ok(Answer::After(answer, Map::from_iter([("0".to_owned(), Value::Object(turn_fields(&clock)))])))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name.split_once('.') {
        Some(("VadSegmenter", name)) => return segmenter(name, args),
        Some(("HearingGate", name)) => return hearing(name, args),
        Some(("TurnClock", name)) => return clock(name, args),
        _ => {}
    }
    match name {
        "rms" => got(float(sound::rms(&frame(argument(args, 0, "audio")?)?.samples))),
        "wav_bytes" => {
            let audio = frame(argument(args, 0, "audio")?)?;
            let rate = args.arg(1, "rate", None).map_or(Ok(i64::from(SAMPLE_RATE)), |_| args.integer(1, "rate", None))?;
            // Python refuses what is not above nothing with the same words.
            let rate = u32::try_from(rate.max(0)).map_err(|_wrong| no("a rate that no header holds"))?;
            match sound::wav_bytes(&audio.samples, rate) {
                Ok(wav) => got(base64(&wav)),
                Err(wrong @ WavError::NoRate) => Ok(Answer::Says("Error", wrong.text().to_owned())),
                // Python fails in `struct` there; no case can hold so much sound.
                Err(wrong @ WavError::TooLong) => Err(no(wrong.text())),
            }
        }
        "without_velody_words" => got(card::without_velody_words(&args.text(0, "transcript")?)),
        "build_card" => {
            let word = |name: &str| args.read::<String>(usize::MAX, name, Some(String::new()));
            let is = |name: &str| args.flag(usize::MAX, name, false);
            let report = args.read::<Option<String>>(usize::MAX, "report", Some(None))?;
            got(card::build_card(&Card {
                boss_context: &word("boss_context")?,
                transcript: &word("transcript")?,
                report: report.as_deref(),
                situation_extra: &word("situation_extra")?,
                greeting: is("greeting")?,
                farewell: is("farewell")?,
                past: is("past")?,
                steering: &word("steering")?,
            }))
        }
        _ => Err(NotAsked(format!("voice_gateway.{name} is not ported"))),
    }
}
