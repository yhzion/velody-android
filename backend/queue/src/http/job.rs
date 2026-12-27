use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::auth::hex_encode;
use crate::db::O_NOFOLLOW;
use crate::store::table::{ResolveAnswer, SavedEpisode};
use crate::store::{self, Answer, Event, State, reads};

use super::{
    AppState, BUSY, Failure, INTERNAL, MAX_COUNTER, Reply, decimal, decode, episode_id, hex, json,
    storage,
};

pub(super) enum Action {
    Cancel,
    Retry,
    Approve(i64),
    Decline(i64),
    Resolve,
    Told,
}

impl Action {
    pub(super) fn read<'a>(mut parts: impl Iterator<Item = &'a str>) -> Option<Self> {
        let action = match parts.next() {
            Some("cancel") => Self::Cancel,
            Some("retry") => Self::Retry,
            Some("resolve") => Self::Resolve,
            Some("told") => Self::Told,
            Some("effects") => {
                let n = decimal(parts.next()?).filter(|n| *n > 0)?;
                match parts.next()? {
                    "approve" => Self::Approve(n),
                    "decline" => Self::Decline(n),
                    _ => return None,
                }
            }
            _ => return None,
        };
        parts.next().is_none().then_some(action)
    }

    pub(super) fn has_json(&self) -> bool {
        matches!(self, Self::Approve(_) | Self::Resolve | Self::Told)
    }
}

fn payload(app: &AppState, id: &str, strict: bool, n: i64) -> PathBuf {
    let settings = &app.runner.settings;
    let base = if strict {
        settings.runtime.clone()
    } else {
        settings.home.join("work")
    };
    base.join(id)
        .join("payload")
        .join(format!("effect-{n}.json"))
}

/// These are regular files, not a place for a worker or a caller to hold a reader.
fn read_file(path: &Path) -> Reply<Option<Vec<u8>>> {
    const MAX_RECORD: u64 = 1 << 20;
    const O_NONBLOCK: i32 = 0o4000;
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file.map_err(|_| INTERNAL)?,
    };
    let metadata = file.metadata().map_err(|_| INTERNAL)?;
    if !metadata.is_file() || metadata.len() > MAX_RECORD {
        return Err(INTERNAL);
    }
    let mut bytes = Vec::new();
    file.take(MAX_RECORD + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| INTERNAL)?;
    if bytes.len() as u64 > MAX_RECORD {
        return Err(INTERNAL);
    }
    Ok(Some(bytes))
}

fn text(bytes: Vec<u8>) -> Reply<String> {
    String::from_utf8(bytes).map_err(|_| INTERNAL)
}
fn hash_matches(bytes: &[u8], hash: &str) -> bool {
    hex_encode(&Sha256::digest(bytes)) == hash
}

pub(super) fn inspect(app: &AppState, id: &str) -> Reply {
    let mut view = storage(app, Some(id), |conn| reads::inspect(conn, id))?;
    let j = view.job();
    let strict = j.strict;
    let wants_text =
        strict && j.state == State::Succeeded && j.told_at.is_none() && j.result_state == "strict";
    if wants_text {
        let runtime = &app.runner.settings.runtime;
        let bytes = if j.text_due {
            read_file(&runtime.join(id).join("result/result.txt"))?
        } else {
            None
        };
        if bytes.is_none() {
            j.result_state = "lost".into();
        }
        view.result_text = bytes.map(text).transpose()?;
    }
    if let Some(e) = view.proposed() {
        let bytes = read_file(&payload(app, id, strict, e.n))?;
        e.payload_text = bytes
            .filter(|b| hash_matches(b, &e.payload_hash))
            .map(text)
            .transpose()?;
    }
    Ok(json(200, view))
}

fn apply(
    conn: &mut Connection,
    app: &AppState,
    id: &str,
    v: i64,
    event: Event,
) -> Result<Answer, store::Error> {
    store::apply(conn, &app.runner.settings.prefix, id, v, event)
}

fn approve(app: &AppState, id: &str, n: i64, hash: &str) -> Reply<Answer> {
    for _ in 0..3 {
        let show = storage(app, Some(id), |conn| reads::approval(conn, id, n))?;
        let payload = if show.hash.as_deref() == Some(hash) {
            read_file(&payload(app, id, show.strict, n))
                .map(|bytes| bytes.is_some_and(|b| hash_matches(&b, hash)))
        } else {
            Ok(false)
        };
        // A changed version needs new evidence, not an approval for a different proposal.
        // The worker must hash the bytes it actually sends, after dispatch (section 7).
        let answer = storage(app, Some(id), |conn| {
            let v = reads::version(conn, id)?;
            if v != show.version {
                return Ok(None);
            }
            let answer = match payload {
                Ok(payload) => apply(
                    conn,
                    app,
                    id,
                    v,
                    Event::Approve {
                        effect: n,
                        payload_hash: hash.into(),
                        payload,
                    },
                )?,
                Err(failure) => return Ok(Some(Err(failure))),
            };
            Ok(Some(Ok(answer)))
        })?;
        if let Some(answer) = answer {
            return answer;
        }
    }
    Err(BUSY)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    payload_hash: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resolution {
    effect: i64,
    answer: ResolveAnswer,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Told {
    Episode(EpisodeTold),
    State(StateTold),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EpisodeTold {
    state: String,
    episode: String,
    order_no: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StateTold {
    state: String,
}

#[derive(Serialize)]
struct Changed<'a> {
    id: &'a str,
    state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    effect: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    already: Option<bool>,
}

#[derive(Serialize)]
struct Retry<'a> {
    id: String,
    retry_of: &'a str,
}

#[derive(Serialize)]
struct Acknowledged<'a> {
    id: &'a str,
    told: bool,
    already: bool,
}

pub(super) fn post(app: &AppState, id: &str, action: Action, body: &[u8]) -> Reply {
    let event = match action {
        Action::Cancel => Event::Cancel {},
        Action::Retry => Event::UserRetry {},
        Action::Decline(n) => Event::Decline { effect: n },
        Action::Approve(n) => {
            let input: Approval = decode(body, "payload_hash")?;
            if !hex(&input.payload_hash, 64) {
                return Err(Failure::invalid("payload_hash"));
            }
            let a = approve(app, id, n, &input.payload_hash)?;
            if a.changed {
                app.wake();
            }
            return Ok(json(
                200,
                Changed {
                    id,
                    state: a.state,
                    effect: Some(n),
                    already: Some(a.already),
                },
            ));
        }
        Action::Resolve => {
            let Resolution { effect: n, answer } = decode(body, "resolve")?;
            if !(0..=MAX_COUNTER).contains(&n) {
                return Err(Failure::invalid("resolve"));
            }
            match answer {
                ResolveAnswer::Applied => Event::ResolveApplied { effect: n },
                ResolveAnswer::NotApplied => Event::ResolveNotApplied { effect: n },
                ResolveAnswer::Dismiss => Event::ResolveDismiss { effect: n },
            }
        }
        Action::Told => {
            let (state, episode) = match decode(body, "told")? {
                Told::State(body) => (body.state, None),
                Told::Episode(EpisodeTold {
                    state,
                    episode,
                    order_no,
                }) => {
                    if !episode_id(&episode) || !(0..=MAX_COUNTER).contains(&order_no) {
                        return Err(Failure::invalid("told"));
                    }
                    (
                        state,
                        Some(SavedEpisode {
                            id: episode,
                            order_no,
                        }),
                    )
                }
            };
            Event::Told {
                state: State::deserialize(serde::de::value::StrDeserializer::<
                    serde::de::value::Error,
                >::new(&state))
                .ok(),
                episode,
            }
        }
    };
    let a = storage(app, Some(id), |conn| {
        let v = reads::version(conn, id)?;
        apply(conn, app, id, v, event)
    })?;
    if a.changed {
        app.wake();
    }
    let response = match action {
        Action::Retry => json(
            if a.already { 200 } else { 201 },
            Retry {
                id: a.id.ok_or(INTERNAL)?,
                retry_of: id,
            },
        ),
        Action::Told => json(
            200,
            Acknowledged {
                id,
                told: true,
                already: a.already,
            },
        ),
        _ => json(
            200,
            Changed {
                id,
                state: a.state,
                effect: None,
                already: (!matches!(action, Action::Cancel)).then_some(a.already),
            },
        ),
    };
    Ok(response)
}
