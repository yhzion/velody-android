use serde_json::Value;

use super::{HelperAsk, Match, ReplyFraming};
use crate::run::OutError;

pub(super) fn protocol_error() -> OutError {
    OutError::HelperError(String::new())
}

impl ReplyFraming {
    pub(super) fn tagged(self) -> bool {
        matches!(self, Self::ArrayId | Self::ObjectUntil)
    }

    pub(super) fn request(self, id: u64, payload: &Value) -> Result<Vec<u8>, OutError> {
        let mut bytes = match self {
            Self::ArrayId => {
                let fields = payload.as_array().ok_or(OutError::InvalidArg)?;
                let request = Value::Array(std::iter::once(Value::from(id)).chain(fields.iter().cloned()).collect());
                serde_json::to_vec(&request)
            }
            Self::ObjectUntil => {
                let mut fields = payload.as_object().cloned().ok_or(OutError::InvalidArg)?;
                fields.insert("id".into(), Value::from(id));
                serde_json::to_vec(&fields)
            }
            Self::KeyMatch | Self::EmptyLine => serde_json::to_vec(payload),
        }
        .map_err(|_no_json| OutError::InvalidArg)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub(super) fn id(self, row: &Value) -> Result<Option<u64>, OutError> {
        match self {
            Self::ArrayId => row.get(0).and_then(Value::as_u64).map(Some).ok_or_else(protocol_error),
            Self::ObjectUntil => row.get("id").and_then(Value::as_u64).map(Some).ok_or_else(protocol_error),
            Self::KeyMatch | Self::EmptyLine => Ok(None),
        }
    }
}

impl Match {
    pub(super) fn new(ask: &HelperAsk) -> Self {
        Self {
            until: ask.until_key.clone(),
            answer: ask.answer_key.clone(),
            item: ask.item_key.clone(),
            done: ask.done_key.clone(),
            parts: Vec::new(),
        }
    }

    pub(super) fn receive(&mut self, framing: ReplyFraming, mut row: Value, save: bool) -> Option<Result<Value, OutError>> {
        match framing {
            ReplyFraming::ArrayId => Some(match (row.get(1).and_then(Value::as_bool), row.get_mut(2)) {
                (Some(true), Some(value)) => Ok(value.take()),
                (Some(false), Some(value)) => Err(in_band(value)),
                _ => Err(protocol_error()),
            }),
            ReplyFraming::ObjectUntil => {
                if let Some(error) = row.get("error") {
                    return Some(Err(in_band(error)));
                }
                let stop = row.get(self.until.as_deref().unwrap_or("lines")).is_some();
                if save {
                    self.parts.push(row);
                }
                stop.then(|| Ok(Value::Array(std::mem::take(&mut self.parts))))
            }
            ReplyFraming::KeyMatch => {
                if let Some(key) = &self.answer {
                    return row.get_mut(key).map(|value| Ok(value.take()));
                }
                if row.get(self.done.as_deref().unwrap_or("done")).is_some() {
                    if let Some(error) = row.get("error").filter(|v| v.as_str().is_some_and(|s| !s.is_empty())) {
                        return Some(Err(in_band(error)));
                    }
                    return Some(Ok(Value::Array(std::mem::take(&mut self.parts))));
                }
                if save && row.get(self.item.as_deref().unwrap_or("window")).is_some() {
                    self.parts.push(row);
                }
                None
            }
            ReplyFraming::EmptyLine => {
                Some(if row == Value::Bool(true) { Ok(Value::String(String::new())) } else { Err(protocol_error()) })
            }
        }
    }
}

fn in_band(value: &Value) -> OutError {
    OutError::HelperError(value.as_str().map_or_else(|| value.to_string(), str::to_owned))
}
