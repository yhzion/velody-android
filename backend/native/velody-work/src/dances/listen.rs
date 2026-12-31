//! One ear and palate per lesson. Release both before starting the pose watcher.

use super::{Attempt, Halt};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;
use velody_logic::director::Object;
use velody_logic::music::lyrics::{Check, Line};
use velody_logic::py::num;
use velody_logic::{songs, taste};
use velody_out::run::{self, CommandSpec, EnvSpec, HelperAsk, HelperSpec, JsonHelper, OnTimeout, Piped, ReplyFraming, Row};

pub(super) struct Listeners {
    command: CommandSpec,
    ear: Mutex<Option<Piped>>,
    palate: Mutex<JsonHelper>,
}

impl Listeners {
    pub(super) fn new(share: &Path, scripts: &Path, native_palate: Option<&Path>) -> Self {
        let listener = |name: &str, file: &str| CommandSpec {
            argv: vec![share.join(name).join("venv/bin/python").into_os_string(), scripts.join(file).into_os_string()],
            program_label: Some("listener"),
            ..CommandSpec::default()
        };
        let mut command = listener("ear", "align.py");
        let vars = [("CUDA_VISIBLE_DEVICES".into(), "0".into()), ("TORCH_HOME".into(), share.join("ear/weights").into_os_string())];
        command.env = EnvSpec::Overlay { set: vars.into(), unset: Vec::new() };
        let palate = JsonHelper::new(HelperSpec {
            command: match native_palate {
                Some(binary) => CommandSpec {
                    argv: vec![binary.as_os_str().to_owned(), "palate".into()],
                    program_label: Some("listener"),
                    ..CommandSpec::default()
                },
                None => listener("palate", "palate.py"),
            },
            inherit_stderr: true,
            framing: ReplyFraming::ObjectUntil,
            on_timeout: OnTimeout::Kill,
            max_line_bytes: HelperSpec::DEFAULT_MAX_LINE_BYTES,
        });
        Self { command, ear: Mutex::default(), palate: Mutex::new(palate) }
    }

    pub(super) async fn stop(&self) -> Attempt<()> {
        let ear = self.ear.lock().await.take();
        let ear = async {
            if let Some(listener) = ear {
                listener.child.stop().await?;
            }
            Ok::<_, run::OutError>(())
        };
        let palate = async { self.palate.lock().await.close().await };
        let (one, two) = tokio::join!(ear, palate);
        one.and(two).map_err(|why| Halt::Broken(why.to_string()))
    }

    pub(super) async fn hear(
        &self,
        track: &Object,
        words: &[Line],
        check: Option<&Check>,
        give: &mut dyn FnMut(Object) -> Attempt<()>,
    ) -> Attempt<()> {
        let lines: Vec<_> = words.iter().map(|line| json!(line)).collect();
        let known = songs::known(&lines).map_err(|why| Halt::Broken(format!("{why:?}")))?;
        let question = json!({"id":0, "audio":track.get("path"), "lines":(!known.is_empty()).then_some(&known), "partial":false,
            "transcribe":!known.is_empty(), "agreed":check.is_some_and(|c| c.confirmed), "settle":false});
        let mut line = num::json_dumps(&question, true, false, false);
        line.push('\n');
        let request = async {
            let Ok(mut ear) = run::piped(&self.command, true) else { return Ok(false) };
            let Some(mut rows) = ear.rows.take() else { return Ok(false) };
            if self.ear.lock().await.insert(ear).stdin.write_all(line.as_bytes()).await.is_err() {
                return Ok(false);
            }
            let mut timing = false;
            let mut matched = false;
            while let Ok(Row::Line(row)) = rows.next().await {
                let Ok(Value::Object(part)) = serde_json::from_slice(&row) else { return Ok(false) };
                if part.get("id").and_then(Value::as_u64) != Some(0) {
                    continue;
                }
                if part.contains_key("error") {
                    return Ok(false);
                }
                let last = part.contains_key("lines");
                let lines_ok = part.get("lines").is_some_and(Value::is_array);
                timing |= part.contains_key("took");
                matched |= part.contains_key("match");
                give(part)?;
                if last {
                    if !timing || !matched || !lines_ok {
                        return Err(Halt::Broken("invalid listener answer".into()));
                    }
                    return Ok(true);
                }
            }
            Ok(false)
        };
        if tokio::time::timeout(Duration::from_secs(90), request).await.unwrap_or(Ok(false))? {
            return Ok(());
        }
        give(songs::unheard(track, &known).map_err(|why| Halt::Broken(format!("{why:?}")))?)
    }

    async fn style(&self, audio: &Value, part: Option<[f64; 2]>) -> Option<Object> {
        let question = HelperAsk {
            payload: json!({"audio": audio, "part": part}),
            timeout: Duration::from_secs_f64(taste::PATIENCE_S),
            until_key: Some("styles".into()),
            answer_key: None,
            item_key: None,
            done_key: None,
        };
        let Value::Array(parts) = self.palate.lock().await.ask(&question).await.ok()? else { return None };
        let Value::Object(mut row) = parts.into_iter().next()? else { return None };
        row.insert("from".into(), if part.is_some() { "part" } else { "whole" }.into());
        Some(row)
    }

    pub(super) async fn taste(&self, track: &Object, beats: &Value) -> Option<Object> {
        let audio = track.get("path")?;
        let length = track.get("duration_ms").and_then(Value::as_f64).unwrap_or_default() / 1000.0;
        let seconds = f64::from(taste::PART_S);
        let inside = (taste::INSIDE * (length - seconds)).max(0.0);
        let first = self.style(audio, Some([inside, seconds])).await?;
        let quick = taste::record(&first, track, None).ok()?;
        let full = self.style(audio, None).await.and_then(|row| taste::record(&row, track, beats.as_object()).ok());
        Some(full.unwrap_or(quick))
    }
}

#[cfg(test)]
mod tests;
