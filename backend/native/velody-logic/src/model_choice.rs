//! Which language model does what, from `backend/model_choice.py`: the roles, the models that may take one, and how a model is
//! asked and answers. Reading the choice and the gateway's list, and asking, are the caller's.

use crate::py::{
    date::DateTime,
    num,
    raised::{Raised, Result, re},
    text::{self, strip},
    value,
};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// Mistral 5 Nano on this workstation.
pub const DMVM_FLASH: &str = "local/dmvm-flash";
/// Muse Glimmer 1.5 on this workstation.
pub const DMVM_NANO: &str = "local/dmvm-nano";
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
const DMVM_NANO_TEMPERATURE: f64 = 0.3;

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
    if model != DMVM_NANO {
        return Ok(payload);
    }
    let skips = matches!(effort, None | Some("none" | "minimal"));
    if !payload.contains_key("temperature") {
        // one answer taken whole without a thought is a verdict or a pick: sampled, the ear took others' words for his
        let whole = payload.get("stream").and_then(Value::as_bool) != Some(true);
        payload.insert("temperature".to_owned(), if skips && whole { json!(0) } else { json!(DMVM_NANO_TEMPERATURE) });
    }
    if skips {
        // not `remove`: where the map keeps its order, that would move the last entry into the gap
        payload.retain(|key, _| key != "reasoning_effort");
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
/// Stands in first, before any Claude model; the models of this workstation come last.
const GLM: &str = "zai/glm-5.4";

const fn role(id: &'static str, title: &'static str, about: &'static str) -> Role {
    Role { id, title, about, default: BUNKER, stand_ins: &[], effort: "low", within: 8.0, sees: false }
}

/// In the order in which he sees them.
pub const ROLES: [Role; 15] = [
    role("mind", "Conversation and decisions", "Understands your requests, decides what to do and replies."),
    Role {
        stand_ins: &[GLM, SONNET, DMVM_FLASH, DMVM_NANO],
        effort: "none",
        within: 2.0,
        ..role("fast", "Quick decisions", "Distinguishes side conversations and summarizes results. Must respond within 2 seconds.")
    },
    Role { stand_ins: &[GLM, DMVM_FLASH, DMVM_NANO], ..role("screen", "Screen design", "Draws a screen for each reply.") },
    Role {
        default: SONNET,
        stand_ins: &[GLM, DMVM_FLASH, DMVM_NANO],
        within: 30.0,
        ..role("lesson", "Lessons", "Writes and checks step-by-step lessons.")
    },
    Role {
        default: OPUS,
        stand_ins: &[GLM, DMVM_FLASH, DMVM_NANO],
        within: 30.0,
        ..role("speech", "Public speaking", "Prepares remarks while Velody greets the audience. Slower models can work here.")
    },
    Role {
        stand_ins: &[GLM, OPUS, DMVM_FLASH, DMVM_NANO],
        effort: "none",
        within: 4.0,
        sees: true,
        ..role("eyes", "Image and video review", "Selects images and stage videos. Must interpret images within 4 seconds.")
    },
    // What others say around him: whoever he chooses, nobody outside this workstation stands in.
    Role {
        default: DMVM_FLASH,
        stand_ins: &[DMVM_FLASH, DMVM_NANO],
        effort: "none",
        within: 7.0,
        ..role("support", "Conversation support", "Listens to nearby conversations and selects helpful cards.")
    },
    Role {
        default: SONNET,
        stand_ins: &[GLM, DMVM_FLASH, DMVM_NANO],
        ..role("cards", "Support cards", "Reads sources and writes cards using the question and recent conversation.")
    },
    Role {
        default: DMVM_FLASH,
        stand_ins: &[DMVM_FLASH, DMVM_NANO],
        effort: "none",
        within: 90.0,
        ..role("notes", "Conversation summaries", "Turns transcripts into meeting notes.")
    },
    Role {
        stand_ins: &[GLM, DMVM_FLASH, DMVM_NANO],
        ..role("song", "Song scenes", "Directs scenes and writes new songs. Changes take effect on the next track.")
    },
    Role {
        stand_ins: &[GLM, OPUS, DMVM_FLASH, DMVM_NANO],
        effort: "none",
        ..role("dance", "Choreography", "Plans dance movements for songs.")
    },
    Role {
        stand_ins: &[GLM, OPUS, SONNET, DMVM_FLASH, DMVM_NANO],
        effort: "none",
        ..role("lyrics", "Lyrics translation", "Translates lyrics into Korean.")
    },
    Role {
        stand_ins: &[GLM, OPUS, DMVM_FLASH, DMVM_NANO],
        within: 30.0,
        ..role("agent", "Tasks", "Handles research, file organization and other requests.")
    },
    Role { stand_ins: &[GLM, DMVM_FLASH, DMVM_NANO], within: 30.0, ..role("app", "App development", "Adds features and fixes Velody.") },
    // It reads his words and the journal: nobody outside this workstation stands in. It should be of another family than the one that writes.
    Role {
        default: DMVM_FLASH,
        stand_ins: &[DMVM_FLASH, DMVM_NANO],
        within: 30.0,
        ..role(
            "review",
            "App review",
            "Two reviewers check changes independently. Velody tries one fix and always asks before applying changes.",
        )
    },
];

pub fn named(id: &str) -> Option<&'static Role> {
    ROLES.iter().find(|role| role.id == id)
}

/// A role as he sees it.
#[derive(Serialize)]
pub struct Offered {
    pub id: &'static str,
    pub title: &'static str,
    pub about: &'static str,
}

pub fn offered() -> impl Iterator<Item = Offered> {
    ROLES.iter().map(|role| Offered { id: role.id, title: role.title, about: role.about })
}

/// The model in use for every role: what is stored over the defaults, in the order in which Python writes them.
pub fn current(stored: Map<String, Value>) -> Map<String, Value> {
    let mut all: Map<String, Value> = ROLES.iter().map(|role| (role.id.to_owned(), json!(role.default))).collect();
    all.extend(stored);
    all
}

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
    if id == DMVM_FLASH {
        return Ok("Mistral 5 Nano".to_owned());
    }
    if id == DMVM_NANO {
        return Ok("Muse Glimmer 1.5".to_owned());
    }
    let tail = re!(r"-(\d{8}|value)$").sub("", last(id))?;
    let tail = re!(r"(?<=-\d)-(?=\d\b)").sub(".", &tail)?;
    let name = spell(tail.split('-'))?;
    Ok(re!(r"^(GPT|GLM) (?=\d)").sub(r"\1-", &name)?)
}

// --- The list he chooses from ---

/// Best standing first; a provider not named here follows them.
const PROVIDERS: [(&str, &str); 10] = [
    ("local", "This workstation"),
    ("anthropic", "Anthropic"),
    ("openai", "OpenAI"),
    ("datamaker", "Datamaker"),
    ("zai", "Z.AI"),
    ("opencode-go", "OpenCode Go"),
    ("coralbricks", "Coral Bricks"),
    ("hydra-gw", "Hydra"),
    ("opencode-console", "OpenCode Console"),
    ("fold8-npu", "Fold8"),
];

/// The models of the gateway's list (its `data`) that can talk, provider by provider in the order in which they appear, each
/// provider's by their standing.
pub fn by_provider(listed: &Value) -> Result<Vec<(String, Vec<String>)>> {
    let models = match listed {
        Value::Array(models) => models.as_slice(),
        // what has no words in it to walk through
        Value::Object(fields) if fields.is_empty() => &[],
        Value::String(words) if words.is_empty() => &[],
        Value::Object(_) | Value::String(_) => return Err(Raised::Python("AttributeError")),
        Value::Null | Value::Bool(_) | Value::Number(_) => return Err(Raised::Python("TypeError")),
    };
    let mut found: Vec<(&str, Vec<&str>)> = Vec::new();
    for model in models {
        let model = model.as_object().ok_or(Raised::Python("AttributeError"))?;
        if !can_talk(model)? {
            continue;
        }
        let id = model.get("id").and_then(Value::as_str).ok_or(Raised::Python("KeyError"))?;
        match found.iter_mut().find(|(name, _)| *name == provider(id)) {
            Some((_, ids)) => ids.push(id),
            None => found.push((provider(id), vec![id])),
        }
    }
    found
        .into_iter()
        .map(|(name, ids)| {
            let mut ids = ids.into_iter().map(standing).collect::<Result<Vec<_>>>()?;
            ids.sort();
            Ok((name.to_owned(), ids.into_iter().map(|stands| stands.4.to_owned()).collect()))
        })
        .collect()
}

/// A model he can choose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub provider: String,
}

/// The list as he sees it, provider by provider, the best that answers now first. `resting`: the providers that turn every
/// request away now.
pub fn listing(mut found: Vec<(String, Vec<String>)>, resting: &BTreeSet<String>) -> Result<Vec<Listed>> {
    let known = |provider: &str| PROVIDERS.iter().position(|(name, _)| *name == provider).unwrap_or(PROVIDERS.len());
    found.sort_by(|(a, _), (b, _)| (resting.contains(a), known(a), a).cmp(&(resting.contains(b), known(b), b)));
    let mut out = Vec::new();
    for (name, ids) in found {
        let title = match PROVIDERS.iter().find(|(known, _)| *known == name) {
            Some((_, title)) => (*title).to_owned(),
            None => spell(name.split('-'))?,
        };
        for id in ids {
            out.push(Listed { name: readable(&id)?, provider: title.clone(), id });
        }
    }
    Ok(out)
}

/// Whether an answer of this status says that the provider takes no request now: out of credit, over its limit or down.
pub fn turns_away(status: u16) -> bool {
    matches!(status, 401..=403 | 429) || status >= 500
}

// --- The trial of a chosen model ---

/// Four rows of coloured tiles, for a model that has to see.
const TILES: &str = "GBYBRYGBBGYRYBRG";

/// What a model is asked to try it the way this role will use it.
pub fn trial(role: &Role) -> Vec<Value> {
    let ask = if role.sees {
        json!([
            {"type": "image_url", "image_url": {"url": SHEET}},
            {"type": "text", "text": "A sheet of 4 by 4 pictures, numbered 1 to 16 from left to right and from the top down. Which of them are red? Answer with JSON only: {\"best\": [numbers]}"},
        ])
    } else {
        json!("하늘은 무슨 색이야? 한 단어로 답해.")
    };
    vec![json!({"role": "system", "content": "한국어로 아주 짧게 답한다."}), json!({"role": "user", "content": ask})]
}

/// Whether the numbers a model names are those of the red tiles.
pub fn saw_red(said: &str) -> Result<bool> {
    let named = re!(r"\d+").finditer(said)?;
    let named = named.iter().map(|number| {
        let digits = number.group(0).unwrap_or("").chars().filter_map(text::decimal_digit);
        digits.fold(0u32, |so_far, digit| so_far.saturating_mul(10).saturating_add(digit))
    });
    Ok(named.eq((1u32..).zip(TILES.chars()).filter(|(_, tile)| *tile == 'R').map(|(number, _)| number)))
}

/// Why a model that was tried cannot be used, as far as the asking tells.
#[derive(Debug)]
pub enum Failed<'a> {
    /// Its server answered with this status and these words.
    Refused(u16, &'a str),
    TooSlow,
    NoConnection,
    Unreadable,
}

pub fn why(failed: &Failed<'_>, role: &Role) -> Result<String> {
    let said = match failed {
        Failed::Refused(402, _) => "No credits left.",
        Failed::Refused(429, detail) => {
            match re!(r"resets at (\d{4}-\d\d-\d\dT[\d:]+Z)").search(detail)?.and_then(|found| found.group(1)) {
                Some(until) => return Ok(format!("Usage limit reached. It resets on {}.", moment(until)?)),
                None => "Too many requests. Try again shortly.",
            }
        }
        Failed::Refused(401 | 403, _) => "You're signed out.",
        Failed::Refused(status, _) if *status >= 500 => "No response. Try again shortly.",
        Failed::Refused(..) if role.sees => "The model can't see images.",
        Failed::Refused(..) => "The model doesn't accept chat requests.",
        Failed::TooSlow => {
            return Ok(format!("Too slow for this role. The model didn't reply within {} seconds.", role.within));
        }
        Failed::NoConnection => "Couldn't connect to the model server.",
        Failed::Unreadable => "The reply was unreadable.",
    };
    Ok(said.to_owned())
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
