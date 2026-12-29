use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::auth::sha256_hex;
use crate::db::{O_NOFOLLOW, O_NONBLOCK};
use crate::store::table::{ResolveAnswer, SavedEpisode};
use crate::store::{self, Answer, Event, State, reads};

use super::{
    AppState, BUSY, Failure, INTERNAL, MAX_COUNTER, Reply, decimal, decode, episode_id, hex, json,
    mutate, storage,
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

/// A replacement is not a record. Check before opening (e.g. a device or pipe),
/// then check the actual file again and bound the read in case it grows.
fn read_text(path: &Path) -> Reply<Option<String>> {
    const MAX_RECORD: u64 = 1 << 20;
    const ELOOP: i32 = 40;
    let absent = |e: &io::Error| {
        matches!(
            e.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ) || e.raw_os_error() == Some(ELOOP)
    };
    let record = |md: &fs::Metadata| md.is_file() && md.len() <= MAX_RECORD;
    match fs::symlink_metadata(path) {
        Ok(md) if !record(&md) => return Ok(None),
        Err(e) if absent(&e) => return Ok(None),
        Err(error) => {
            tracing::debug!("job read: {error}");
            return Err(INTERNAL);
        }
        _ => {}
    }
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW | O_NONBLOCK)
        .open(path)
    {
        Err(e) if absent(&e) => return Ok(None),
        file => file.map_err(|error| {
            tracing::debug!("job read: {error}");
            INTERNAL
        })?,
    };
    if !record(&file.metadata().map_err(|error| {
        tracing::debug!("job metadata: {error}");
        INTERNAL
    })?) {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(MAX_RECORD + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            tracing::debug!("job result read: {error}");
            INTERNAL
        })?;
    if bytes.len() as u64 > MAX_RECORD {
        return Ok(None);
    }
    Ok(String::from_utf8(bytes).ok())
}

fn hash_matches(text: &str, hash: &str) -> bool {
    sha256_hex(text.as_bytes()) == hash
}

pub(super) fn inspect(app: &AppState, id: &str) -> Reply {
    let mut view = storage(app, Some(id), |conn| reads::inspect(conn, id))?;
    let j = view.job();
    let strict = j.strict;
    let wants_text =
        strict && j.state == State::Succeeded && j.told_at.is_none() && j.result_state == "strict";
    if wants_text {
        let runtime = &app.runner.settings.runtime;
        let text = if j.text_due {
            read_text(&runtime.join(id).join("result/result.txt"))?
        } else {
            None
        };
        if text.is_none() {
            j.result_state = "lost".into();
        }
        view.result_text = text;
    }
    if let Some(e) = view.proposed() {
        e.payload_text = read_text(&payload(app, id, strict, e.n))?
            .filter(|text| hash_matches(text, &e.payload_hash));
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
            read_text(&payload(app, id, show.strict, n))
                .map(|text| text.is_some_and(|text| hash_matches(&text, hash)))
        } else {
            Ok(false)
        };
        // A changed version needs new evidence, not an approval for a different proposal.
        // The worker must hash the bytes it actually sends, after dispatch (section 7).
        let answer = mutate(app, Some(id), |conn| {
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
                app.runner.sweep_soon(id);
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
    let a = mutate(app, Some(id), |conn| {
        let v = reads::version(conn, id)?;
        apply(conn, app, id, v, event)
    })?;
    if a.changed {
        app.wake();
        app.runner.sweep_soon(id);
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
        Action::Cancel | Action::Approve(_) | Action::Decline(_) | Action::Resolve => json(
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

#[cfg(test)]
mod guard_records {
    use super::*;

    #[test]
    fn only_regular_bounded_payloads_are_records() {
        let dir = crate::test_support::TestDir::new("queue-payload");
        let payload = dir.join("effect-1.json");
        let link = dir.join("link");
        let folder = dir.join("folder");
        let pipe = dir.join("pipe");
        let oversized = dir.join("oversized");
        let bytes = dir.join("bytes");
        crate::sys::write_file(&bytes, b"\xff").unwrap();
        crate::sys::write_file(&payload, "{}").unwrap();
        std::os::unix::fs::symlink(&payload, &link).unwrap();
        fs::create_dir(&folder).unwrap();
        let mut cmd = std::process::Command::new("mkfifo");
        assert!(crate::sys::status(cmd.arg(&pipe)).unwrap().success());
        fs::File::create(&oversized)
            .unwrap()
            .set_len((1 << 20) + 1)
            .unwrap();

        let mut wrong = Vec::new();
        for (label, path, expected) in [
            ("regular", payload, Some("{}")),
            ("link", link, None),
            ("directory", folder, None),
            ("FIFO", pipe, None),
            ("oversized", oversized, None),
            ("not UTF-8", bytes, None),
        ] {
            match read_text(&path) {
                Ok(text) if text.as_deref() == expected => {}
                Ok(text) => wrong.push(format!(
                    "{label}: unexpected record of length {:?}",
                    text.as_ref().map(String::len)
                )),
                Err(failure) => wrong.push(format!(
                    "{label}: HTTP {} {}",
                    failure.status, failure.error
                )),
            }
        }
        assert_eq!(
            wrong,
            Vec::<String>::new(),
            "unusable payloads are absent rather than errors"
        );
    }
}
