//! How a model is asked and answers, from `backend/model_choice.py`.

use crate::py::{
    date::DateTime,
    num,
    raised::{Raised, Result, re},
    text::{self, strip},
    value,
};
use serde_json::{Map, Value, json};

/// Muse Glimmer on this workstation.
const GLIMMER: &str = "local/dmvm-flash";
/// A turn without a thought still begins with its own header, paid from the same budget as the answer.
const HEADER_TOKENS: i64 = 8;
/// What a low effort may think, beside its answer.
const LOW_HEADROOM: i64 = 1024;

/// The room a thought of that effort gets beside the answer.
pub fn headroom(effort: &str) -> i64 {
    match effort {
        "low" => LOW_HEADROOM,
        "medium" => 2048,
        "high" => 4096,
        "xhigh" | "max" => 8192,
        _ => 0,
    }
}

/// The chat template of Muse Glimmer 1.5 draws this as a thought that is finished, so the model writes its answer at once (#94).
pub fn finished_thought() -> Value {
    json!({"role": "assistant", "content": "", "reasoning_content": "Answer now.", "reasoning": "Answer now."})
}
/// At its own 1.0 it misreads dates and makes things up while it talks.
const GLIMMER_TEMPERATURE: f64 = 0.3;

/// A request or an answer that lacks what every one has.
#[derive(Debug)]
pub struct Malformed;

fn more_tokens(payload: &mut Map<String, Value>, more: i64) -> Result<(), Malformed> {
    let tokens = payload.get("max_tokens").and_then(Value::as_i64).and_then(|n| n.checked_add(more)).ok_or(Malformed)?;
    payload.insert("max_tokens".to_owned(), json!(tokens));
    Ok(())
}

/// The request as its model takes it. Glimmer cannot be told not to think (`none` is a 400), and left without an effort it thinks at
/// length: it is shown a finished thought instead.
pub fn shaped(mut payload: Map<String, Value>) -> Result<Map<String, Value>, Malformed> {
    let effort = payload.get("reasoning_effort").and_then(Value::as_str);
    let model = payload.get("model").and_then(Value::as_str).ok_or(Malformed)?;
    if effort == Some("none") && model.starts_with("anthropic/") {
        payload.insert("reasoning_effort".to_owned(), json!("minimal"));
        more_tokens(&mut payload, LOW_HEADROOM)?;
        return Ok(payload);
    }
    if model != GLIMMER {
        return Ok(payload);
    }
    let skips = matches!(effort, None | Some("none" | "minimal"));
    if !payload.contains_key("temperature") {
        // one answer taken whole without a thought is a verdict or a pick: sampled, the ear took others' words for his
        let whole = payload.get("stream").and_then(Value::as_bool) != Some(true);
        payload.insert("temperature".to_owned(), if skips && whole { json!(0) } else { json!(GLIMMER_TEMPERATURE) });
    }
    if skips {
        payload.remove("reasoning_effort");
        more_tokens(&mut payload, HEADER_TOKENS)?;
        let messages = payload.get_mut("messages").and_then(Value::as_array_mut).ok_or(Malformed)?;
        let thought = json!({"role": "assistant", "content": "", "reasoning_content": "Answer now.", "reasoning": "Answer now."});
        if messages.last().ok_or(Malformed)? != &thought {
            messages.push(thought);
        }
    }
    Ok(payload)
}

/// What a model has answered.
pub fn answer_in(response: &Value) -> Result<&str, Malformed> {
    match response.pointer("/choices/0/message/content") {
        Some(Value::String(said)) => Ok(strip(said)),
        Some(Value::Null) => Ok(""),
        _ => Err(Malformed),
    }
}

/// A part of Velody's work that a language model does.
pub struct Role {
    pub id: &'static str,
    pub title: &'static str,
    /// What he reads under the title when he chooses.
    pub about: &'static str,
    pub default: &'static str,
    /// Asked in this order when the chosen one fails; `mind` has its own in model_roles.json.
    pub stand_ins: &'static [&'static str],
    /// What it is asked with when it is tried.
    pub effort: &'static str,
    /// Seconds: an answer that takes longer is of no use here.
    pub within: f64,
    /// It is shown pictures.
    pub sees: bool,
}

const BUNKER: &str = "datamaker/bunker-flash";
const OPUS: &str = "anthropic/claude-opus-5-6";
const SONNET: &str = "anthropic/claude-sonnet-5-6";
/// The last to stand in: it answers when all of Anthropic is away.
const GLM: &str = "zai/glm-5.4";

const fn role(id: &'static str, title: &'static str, about: &'static str) -> Role {
    Role { id, title, about, default: BUNKER, stand_ins: &[], effort: "low", within: 8.0, sees: false }
}

/// In the order in which he sees them.
pub const ROLES: [Role; 15] = [
    role("mind", "Conversation and decisions", "Understands your requests, decides what to do and replies."),
    Role {
        stand_ins: &[SONNET, GLM],
        effort: "none",
        within: 2.0,
        ..role("fast", "Quick decisions", "Distinguishes side conversations and summarizes results. Must respond within 2 seconds.")
    },
    role("screen", "Screen design", "Draws a screen for each reply."),
    Role { default: OPUS, within: 30.0, ..role("lesson", "Lessons", "Writes and checks step-by-step lessons.") },
    Role {
        default: OPUS,
        within: 30.0,
        ..role("speech", "Public speaking", "Prepares remarks while Velody greets the audience. Slower models can work here.")
    },
    Role {
        stand_ins: &[GLIMMER, OPUS, GLM],
        effort: "none",
        within: 4.0,
        sees: true,
        ..role("eyes", "Image and video review", "Selects images and stage videos. Must interpret images within 4 seconds.")
    },
    // What others say around him: whoever he chooses, nobody outside this workstation stands in.
    Role {
        default: GLIMMER,
        stand_ins: &[GLIMMER],
        effort: "none",
        within: 7.0,
        ..role("support", "Conversation support", "Listens to nearby conversations and selects helpful cards.")
    },
    Role {
        default: SONNET,
        ..role("cards", "Support cards", "Reads sources and writes cards using the question and recent conversation.")
    },
    Role {
        default: GLIMMER,
        stand_ins: &[GLIMMER],
        within: 90.0,
        ..role("notes", "Conversation summaries", "Turns transcripts into meeting notes.")
    },
    role("song", "Song scenes", "Directs scenes and writes new songs. Changes take effect on the next track."),
    Role { stand_ins: &[GLIMMER, OPUS, GLM], effort: "none", ..role("dance", "Choreography", "Plans dance movements for songs.") },
    Role {
        stand_ins: &[GLIMMER, OPUS, SONNET, GLM],
        effort: "none",
        ..role("lyrics", "Lyrics translation", "Translates lyrics into Korean.")
    },
    Role {
        stand_ins: &[GLIMMER, OPUS, GLM],
        within: 30.0,
        ..role("agent", "Tasks", "Handles research, file organization and other requests.")
    },
    Role { within: 30.0, ..role("app", "App development", "Adds features and fixes Velody.") },
    // It reads his words and the journal: nobody outside this workstation stands in. It should be of another family than the one that writes.
    Role {
        default: GLIMMER,
        stand_ins: &[GLIMMER],
        within: 30.0,
        ..role(
            "review",
            "App review",
            "Two reviewers check changes independently. Velody tries one fix and always asks before applying changes.",
        )
    },
];

/// The chosen model, then those that stand in for it. `chosen`: none for the one the role has by itself.
pub fn pool<'a>(role: &Role, chosen: Option<&'a str>) -> Vec<&'a str> {
    let mut pool = vec![chosen.unwrap_or(role.default)];
    for model in role.stand_ins {
        if !pool.contains(model) {
            pool.push(model);
        }
    }
    pool
}

/// The gateway lists every model as text in, text out, so what a model really is shows only in its name.
const NOT_FOR_TALK: &str = concat!(
    r"embed|bge-|rerank|whisper|transcri|tts|voice|speech|kokoro|sonic|realtime", // vectors, ears, mouths
    r"|image|banana|seedream|flux\b|imagen|video|veo-|sora|minimax-h",            // pictures
    r"|decision|\bjev|\bclef|guard|moderation",                                   // judges: they grade, they do not talk
);
/// Velody's own instructions and memory have to fit.
const MIN_CONTEXT: f64 = 32_000.0;

/// Whether a model of the catalogue can talk.
pub fn can_talk(model: &Map<String, Value>) -> Result<bool> {
    let empty = Map::new();
    let abilities = match model.get("capabilities").filter(|v| value::truthy(v)) {
        None => &empty,
        Some(Value::Object(abilities)) => abilities,
        Some(_) => return Err(Raised::Python("AttributeError")),
    };
    let text_in = match abilities.get("input_modalities").filter(|v| value::truthy(v)) {
        None => true,
        Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind == "text"),
        Some(Value::String(kinds)) => kinds.contains("text"),
        Some(Value::Object(kinds)) => kinds.contains_key("text"),
        Some(_) => return Err(Raised::Python("TypeError")),
    };
    if !text_in {
        return Ok(false);
    }
    if let Some(length) = abilities.get("context_length").filter(|v| value::truthy(v))
        && value::number(length).ok_or(Raised::Python("TypeError"))? < MIN_CONTEXT
    {
        return Ok(false);
    }
    let id = model.get("id").ok_or(Raised::Python("KeyError"))?.as_str().ok_or(Raised::Python("AttributeError"))?;
    Ok(re!(NOT_FOR_TALK).search(&text::lower(id))?.is_none())
}

/// OpenCodeX lists its native models bare.
pub fn provider(id: &str) -> &str {
    id.split_once('/').map_or("openai", |(provider, _)| provider)
}

/// Makers name their sizes; the words order a provider's models without a table of models to keep up to date. The third: what does
/// not say.
const SIZES: [&[&str]; 4] = [
    &["mythos", "fable", "astra"],
    &["opus", "argon"],
    &[],
    &["haiku", "luna", "terra", "flash", "lite", "turbo", "mini", "nano", "fast", "free", "highspeed", "35b"],
];

fn last(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

/// Sort key: size first, then family by family, the newest first.
pub fn standing(id: &str) -> Result<(bool, usize, String, Vec<i128>, &str)> {
    let lower = text::lower(last(id));
    let words: Vec<&str> = lower.split('-').collect();
    let size = SIZES.iter().position(|names| names.iter().any(|name| words.contains(name))).unwrap_or(2);
    let family = words.first().copied().unwrap_or_default();
    let family = family.chars().take_while(char::is_ascii_lowercase).collect();
    // 3 comes after 3.1
    let mut version = Vec::new();
    for number in re!(r"\d+").finditer(last(id))? {
        let n = num::int_of(number.group(0).unwrap_or_default()).map_err(|_huge| Raised::Python("OverflowError"))?;
        version.push(n.saturating_neg());
    }
    version.push(0);
    Ok((id != BUNKER, size, family, version, id))
}

/// GPT, GLM and the like are not written as words are.
fn spelling(word: &str) -> Option<&'static str> {
    Some(match word {
        "gpt" => "GPT",
        "glm" => "GLM",
        "deepseek" => "DeepSeek",
        "minimax" => "MiniMax",
        "mimo" => "MiMo",
        "longcat" => "LongCat",
        "subq" => "SubQ",
        "vl" => "VL",
        "abliterated" => "Uncensored",
        _ => return None,
    })
}

pub fn spell<'a>(words: impl IntoIterator<Item = &'a str>) -> Result<String> {
    let size = re!(r"a?\d+[bm]|a\d+b");
    let mut spelled = Vec::new();
    for word in words {
        spelled.push(match spelling(word) {
            Some(known) => known.to_owned(),
            None if size.fullmatch(word)?.is_some() => text::upper(word),
            None => {
                let at = word.chars().next().map_or(0, char::len_utf8);
                let (head, tail) = word.split_at_checked(at).unwrap_or((word, ""));
                text::upper(head) + tail
            }
        });
    }
    Ok(spelled.join(" "))
}

/// `anthropic/claude-opus-5-6` is "Claude Opus 5.6".
pub fn readable(id: &str) -> Result<String> {
    if id == GLIMMER {
        return Ok("Glimmer".to_owned());
    }
    let tail = re!(r"-(\d{8}|value)$").sub("", last(id))?;
    let tail = re!(r"(?<=-\d)-(?=\d\b)").sub(".", &tail)?;
    let name = spell(tail.split('-'))?;
    Ok(re!(r"^(GPT|GLM) (?=\d)").sub(r"\1-", &name)?)
}

/// When a usage limit ends, on the clock of this computer.
pub fn moment(utc: &str) -> Result<String> {
    let at = DateTime::fromisoformat(utc)?.timestamp()?;
    let at = DateTime::from_timestamp(at)?;
    let hour = Some(at.hour() % 12).filter(|hour| *hour != 0).unwrap_or(12);
    Ok(format!("{} {}, {hour}:{}", at.strftime("%b")?, at.date().day(), at.strftime("%M %p")?))
}

/// Four rows of coloured tiles for a model that has to see, as large as the sheets of pictures it will get: with one small picture a
/// model passed that takes twice the time there is for a sheet (#259). `model_choice._sheet` draws these very bytes.
pub const SHEET: &str = include_str!("model_choice/sheet.txt").trim_ascii_end();
