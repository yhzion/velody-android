use super::*;

const LEFT: (f64, f64) = (300e9, 20e9);

fn model(files: &[(&str, u64)]) -> Value {
    let files: Vec<_> = files.iter().map(|(name, size)| json!({"rfilename":name, "size":size})).collect();
    json!({"id":"a/b", "sha":"c0ffee", "cardData":{"license":"apache-2.0"}, "lastModified":"2026-11-01T00:00:00.000Z",
           "downloads":1000, "likes":50, "siblings":files})
}

fn ordinary() -> Value {
    model(&[("model.safetensors", 2_000_000_000), ("config.json", 1000)])
}

fn score(model: &Value) -> Result<Judged, Wrong> {
    let now = DateTime::fromisoformat("2026-12-25T00:00:00+00:00").map_err(Raised::from)?;
    let fields = model.as_object().ok_or_else(|| Wrong::Other("no model".to_owned()))?;
    Ok(rules::judged(fields, LEFT.0, LEFT.1, now)?)
}

#[test]
fn reports_unsafe_weights_terms_code_and_card_limits() -> Result<(), Wrong> {
    assert!(score(&ordinary())?.against.is_empty());
    let mut gated = ordinary();
    gated["gated"] = json!("manual");
    let mut restricted = ordinary();
    restricted["cardData"]["license"] = json!("cc-by-nc-4.0");
    let mut unknown = ordinary();
    unknown["cardData"]["license"] = Value::Null;
    for (sample, reason) in [
        (model(&[("pytorch_model.bin", 2_000_000_000)]), "no weights that can be opened safely"),
        (gated, "gated"),
        (restricted, "read it first"),
        (unknown, "licence unknown"),
        (model(&[("model.safetensors", 1_000_000_000), ("modeling_x.py", 10)]), "code of its own"),
        (model(&[("model.safetensors", 18_000_000_000)]), "do not fit on a card"),
    ] {
        let judged = score(&sample)?;
        assert!(judged.against.iter().any(|said| said.contains(reason)), "{reason}: {judged:?}");
    }
    Ok(())
}

#[test]
fn recent_models_rank_above_equally_popular_older_ones() -> Result<(), Wrong> {
    let mut old = ordinary();
    old["lastModified"] = json!("2022-11-01T00:00:00.000Z");
    assert!(score(&ordinary())?.worth > score(&old)?.worth);
    Ok(())
}

#[tokio::test]
async fn searches_every_word_and_skips_broken_and_duplicate_models() -> Result<(), Wrong> {
    let mut searches = Vec::new();
    let mut fetched = Vec::new();
    let found = find("korean singing voice", "text-to-audio", 8, LEFT, async |path, args| {
        if path == "/api/models" {
            assert!(args.contains(&("pipeline_tag", "text-to-audio")));
            searches.push(args.iter().find(|(key, _)| *key == "search").map(|(_, word)| (*word).to_owned()));
            return Ok(json!([{"id":"a/b"}, {"id":"c/broken"}]));
        }
        fetched.push(path.to_owned());
        if path == "/api/models/c/broken" { Err(Wrong::Os("404".to_owned())) } else { Ok(ordinary()) }
    })
    .await?;
    let expected = [Some("korean singing voice"), Some("korean"), Some("singing"), Some("voice"), None];
    assert!(searches.iter().map(Option::as_deref).eq(expected.into_iter().flat_map(|word| [word, word])));
    assert_eq!(fetched, ["/api/models/a/b", "/api/models/c/broken"]);
    let [only] = found.as_array().map(Vec::as_slice).unwrap_or_default() else { return Err(Wrong::Other(found.to_string())) };
    assert_eq!(only.get("id"), Some(&json!("a/b")));
    Ok(())
}

#[test]
fn unsafe_gated_and_oversize_models_are_refused_before_downloading() -> Result<(), Wrong> {
    let mut gated = ordinary();
    gated["gated"] = json!("auto");
    for (sample, why) in [
        (model(&[("model.pt", 1_000_000_000)]), "no weights"),
        (gated, "gated"),
        (model(&[("model.safetensors", 80_000_000_000)]), "80 GB are too much"),
    ] {
        assert!(matches!(download("a/b", &sample, LEFT), Err(Wrong::Value(words)) if words.contains(why)), "{why}");
    }
    let good = ordinary();
    assert_eq!(download("a/b", &good, LEFT)?.wanted, ["model.safetensors", "config.json"]);
    Ok(())
}
