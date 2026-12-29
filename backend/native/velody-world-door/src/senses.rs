//! O8: the senses of `velody_out::voice`, asked as `slices/senses.py` asks `senses.py`. Sound goes in and vectors come out as the hex
//! of their bytes.

use crate::voice::{hex_of, unhex};
use serde_json::{Map, Value, json};
use velody_out::voice::{Senses, SensesError};

fn told(result: Result<Value, SensesError>) -> Value {
    match result {
        Ok(value) => json!({"got": value}),
        Err(why) => json!({"raises": if why.letters_must_do() { "letters" } else { "failed" }}),
    }
}

pub(crate) async fn call(name: &str, args: &[Value]) -> Value {
    let senses = Senses::from_env();
    let answer = async {
        Some(match name {
            "senses.sound" => {
                let bytes = unhex(args.first()?.as_str()?)?;
                let audio: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|four| f32::from_le_bytes(*four)).collect();
                let named =
                    |shares: Vec<(String, f64)>| shares.into_iter().map(|(name, share)| (name, share.into())).collect::<Map<_, _>>();
                told(senses.sound(&audio).await.map(|shares| Value::Object(named(shares))))
            }
            "senses.mean" => {
                let texts: Vec<&str> = args.first()?.as_array()?.iter().filter_map(Value::as_str).collect();
                let question = args.get(1)?.as_bool()?;
                let within = args.get(2)?.as_f64()?;
                told(
                    senses
                        .mean(&texts, question, within)
                        .await
                        .map(|rows| json!({"rows": rows.len(), "vectors": hex_of(rows.as_flattened())})),
                )
            }
            _ => return None,
        })
    }
    .await;
    senses.settle().await;
    answer.unwrap_or_else(|| json!({"not_asked": name}))
}
