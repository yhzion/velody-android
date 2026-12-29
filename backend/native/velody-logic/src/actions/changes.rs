//! Changes of the app as he decides them (`actions.py`): which of them wait for him, what he is still to hear of them
//! (kept in `state.json`), and what a button of theirs has come to.

use serde_json::{Map, Value, json};

/// The stages of a change that he hears of.
pub const DEV_NEWS: [&str; 3] = ["awaiting_approval", "released", "failed"];

/// What of a change these rules read.
#[derive(Clone, Copy, Debug)]
pub struct Change<'a> {
    pub id: &'a str,
    pub stage: &'a str,
    /// It may have been merged.
    pub unsure: bool,
    pub issue: Option<i64>,
    pub twins: &'a [String],
}

/// What he is to decide, the oldest first, by their place; of changes that are the same only the newest, and none that is
/// closed with one he has agreed to. One that may have been merged is always there: nothing else settles it. `applying`:
/// he has agreed to it; `closing`: it is closed with one of those.
#[must_use]
pub fn heads(changes: &[Change<'_>], applying: impl Fn(&str) -> bool, closing: impl Fn(&str) -> bool) -> Vec<usize> {
    let waits = |change: &Change<'_>| {
        matches!(change.stage, "asked" | "awaiting_approval" | "failed") && !applying(change.id) && (change.unsure || !closing(change.id))
    };
    let waiting: Vec<(usize, &Change<'_>)> = changes.iter().enumerate().filter(|(_, change)| waits(change)).collect();
    let newer =
        |older: &Change<'_>| waiting.iter().any(|(_, other)| older.twins.iter().any(|twin| twin == other.id) && other.issue > older.issue);
    waiting.iter().filter(|(_, change)| change.unsure || !newer(change)).map(|&(at, _)| at).collect()
}

/// What stands before a change that is worked on (`_WORK_STATES`); `None` for one that is not.
#[must_use]
pub fn worked_on(stage: &str) -> Option<&'static str> {
    match stage {
        "implementing" => Some("In progress"),
        "reviewing" => Some("In review"),
        "queued" => Some("Waiting"),
        "applying" => Some("Applying"),
        _ => None,
    }
}

/// How many changes of the app wait for his decision and how many are worked on. Not their words: somebody may look at the
/// screen with him.
#[must_use]
pub fn pills(decisions: usize, work: usize) -> Vec<Value> {
    let mut pills = Vec::new();
    if decisions > 0 {
        pills.push(json!({"id": "dev-inbox", "t": format!("Decisions: {decisions}"), "s": "ask", "p": false, "do": "dev_list"}));
    }
    if work > 0 {
        pills.push(json!({"id": "dev-work", "t": format!("App tasks: {work}"), "s": "run", "p": false, "do": "dev_work"}));
    }
    pills
}

/// Whether he has not heard of this stage of a change.
#[must_use]
pub fn untold(state: &Map<String, Value>, id: &str, stage: &str) -> bool {
    DEV_NEWS.contains(&stage) && state.get("dev_told").and_then(|told| told.get(id)).and_then(Value::as_str) != Some(stage)
}

fn owed(state: &Map<String, Value>) -> Vec<Value> {
    state.get("dev_owed").and_then(Value::as_array).cloned().unwrap_or_default()
}

/// He is to hear what comes of these changes. `true`: `state` has changed.
pub fn owe<'a>(state: &mut Map<String, Value>, ids: impl IntoIterator<Item = &'a str>) -> bool {
    let mut all = owed(state);
    let before = all.len();
    for id in ids {
        if all.iter().take(before).all(|owed| owed != id) {
            all.push(id.into());
        }
    }
    let more = all.len() > before;
    if more {
        state.insert("dev_owed".to_owned(), all.into());
    }
    more
}

/// The changes he is still owed news of and that are there (`known`); `true`: `state` has changed.
pub fn owed_still(state: &mut Map<String, Value>, known: impl Fn(&str) -> bool) -> (Vec<String>, bool) {
    let still: Vec<String> = owed(state).iter().filter_map(Value::as_str).filter(|id| known(id)).map(str::to_owned).collect();
    let value = Value::from(still.clone());
    let changed = state.get("dev_owed") != Some(&value);
    if changed {
        state.insert("dev_owed".to_owned(), value);
    }
    (still, changed)
}

/// The last `most` entries.
fn keep_last(map: &mut Map<String, Value>, most: usize, also: &[Value]) {
    let mut before = map.len().saturating_sub(most);
    map.retain(|id, _| {
        let kept = before == 0;
        before = before.saturating_sub(1);
        kept || also.iter().any(|one| one == id)
    });
}

/// Takes `id` out, the others left in their order; whether it was there.
fn remove(map: Option<&mut Value>, id: &str) -> bool {
    let Some(map) = map.and_then(Value::as_object_mut) else { return false };
    let before = map.len();
    map.retain(|one, _| one != id);
    map.len() < before
}

/// He has been told of this stage, aloud or by night with a card (`card`): newer news of a change takes the place of the
/// older. `true`: a card of it that lies there is to be taken away.
pub fn record_told(state: &mut Map<String, Value>, id: &str, stage: &str, card: bool) -> bool {
    if stage != "implementing" {
        // that is no end: it is news again when it is done
        let owed = owed(state);
        let mut told = state.get("dev_told").and_then(Value::as_object).cloned().unwrap_or_default();
        told.insert(id.to_owned(), stage.into());
        keep_last(&mut told, 20, &owed); // a decision may wait for longer than twenty others
        state.insert("dev_told".to_owned(), told.into());
    }
    let had = remove(state.get_mut("dev_kept"), id);
    if card {
        let mut kept = state.get("dev_kept").and_then(Value::as_object).cloned().unwrap_or_default();
        kept.insert(id.to_owned(), stage.into());
        keep_last(&mut kept, 20, &[]);
        state.insert("dev_kept".to_owned(), kept.into());
    }
    if matches!(stage, "released" | "failed") {
        // nothing more comes of it, unless he has it taken up again
        let mut owed = owed(state);
        owed.retain(|one| one != id);
        state.insert("dev_owed".to_owned(), owed.into());
    }
    had && !card
}

/// A change that is worked on again is news again when it is done. `true`: `state` has changed.
pub fn forget_told(state: &mut Map<String, Value>, id: &str) -> bool {
    remove(state.get_mut("dev_told"), id)
}

/// The cards of the night that still hold: their change is at the stage they were laid for (`at`). `true`: `state` has
/// changed.
pub fn kept_still(state: &mut Map<String, Value>, at: impl Fn(&str, &str) -> bool) -> (Vec<String>, bool) {
    let Some(kept) = state.get_mut("dev_kept").and_then(Value::as_object_mut) else { return (Vec::new(), false) };
    let before = kept.len();
    kept.retain(|id, stage| stage.as_str().is_some_and(|stage| at(id, stage)));
    (kept.keys().cloned().collect(), kept.len() != before)
}

/// The title and the words of the card of a change that he has nothing to decide about; `None` for a stage that has none.
#[must_use]
pub fn own_card(stage: &str, version: &str, error: &str) -> Option<(&'static str, String)> {
    match stage {
        "failed" => Some(("끝내지 못함", error.to_owned())),
        "released" => Some(("새 버전이 나왔어요", format!("v{version}\n받으려면 설정에서 확인하거나 \"업데이트 해 줘\"라고 말해 주세요."))),
        "implementing" => {
            Some(("다시 손보는 중", "적용하려니 걸리는 것이 있어서 다시 손보고 있어요. 끝나면 적용할지 다시 여쭐게요.".to_owned()))
        }
        _ => None,
    }
}

/// What has come of a button about a change that may have been merged.
#[derive(Clone, Copy, Debug)]
pub struct Left<'a> {
    pub merged: bool,
    pub stage: &'a str,
    pub unsure: bool,
    pub error: &'a str,
}

/// What the mind is told of it, and what she says when no model does. `left`: `None` when nothing was done; `again`: he
/// wanted it tried again, not given up.
#[must_use]
pub fn settled_unsure(left: Option<Left<'_>>, again: bool) -> (&str, &str) {
    let Some(left) = left else {
        // settled, revised, or another phone's press is being carried out
        return (
            "그사이 상태가 바뀌어서 이 버튼으로는 아무것도 하지 않았다. 지금 상태를 확인해야 한다",
            "그사이 상태가 바뀌어서 그대로 뒀어요. 지금 상태를 다시 확인해 주세요.",
        );
    };
    if left.merged {
        ("이미 병합돼 있었다. 새 버전으로 나온다", "이미 적용돼 있었어요. 새 버전으로 나와요.")
    } else if left.stage == "applying" {
        ("다시 적용하고 있다. 끝나면 새 버전이 나온다", "다시 적용해 볼게요.")
    } else if left.unsure && again {
        (
            "GitHub에서 아직 확인하지 못해서 다시 시도하지 않았다. 결정할 것에 남아 있다",
            "아직 확인하지 못해서 다시 시도하지 않았어요. 결정할 것에 남겨 둘게요.",
        )
    } else if left.unsure {
        ("취소됐는지 확인하지 못했다. 결정할 것에 남아 있다", "취소됐는지 확인하지 못했어요. 결정할 것에 남겨 둘게요.")
    } else if !left.error.is_empty() {
        (left.error, left.error)
    } else if again {
        ("PR이 이미 닫혀 있어서 적용하지 않는다", "PR이 이미 닫혀 있어서 적용하지 않아요.")
    } else {
        ("적용을 취소했다", "적용을 취소했어요.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change<'a>(id: &'a str, stage: &'a str, issue: i64, twins: &'a [String]) -> Change<'a> {
        Change { id, stage, unsure: false, issue: Some(issue), twins }
    }

    /// A change that may have been merged stays before him, whatever else would hide it.
    #[test]
    fn twins_and_what_is_closing_are_not_asked_about() {
        let (a, b) = (vec!["b".to_owned()], vec!["a".to_owned()]);
        let mut all = vec![change("a", "awaiting_approval", 1, &a), change("b", "failed", 2, &b), change("c", "implementing", 3, &[])];
        all.push(change("d", "asked", 4, &[]));
        assert_eq!(heads(&all, |_| false, |_| false), [1, 3]);
        assert_eq!(heads(&all, |id| id == "b", |id| id == "a"), [3]);
        if let Some(first) = all.first_mut() {
            first.unsure = true;
        }
        assert_eq!(heads(&all, |_| false, |_| false), [0, 1, 3]); // though its twin is newer
        assert_eq!(heads(&all, |id| id == "b", |id| id == "a"), [0, 3]);
    }

    #[test]
    fn news_is_owed_until_it_has_an_end() {
        let mut state = Map::new();
        assert!(owe(&mut state, ["x", "y"]));
        assert!(!owe(&mut state, ["x"]));
        assert!(untold(&state, "x", "awaiting_approval"));
        assert!(!record_told(&mut state, "x", "awaiting_approval", false));
        assert!(!untold(&state, "x", "awaiting_approval"));
        assert_eq!(state.get("dev_owed"), Some(&json!(["x", "y"]))); // a decision still waits
        assert!(!record_told(&mut state, "x", "released", true)); // by night: the card stays
        assert_eq!(state.get("dev_owed"), Some(&json!(["y"])));
        assert!(!record_told(&mut state, "x", "released", true)); // laid again, not taken away
        assert!(record_told(&mut state, "x", "failed", false)); // told aloud: the card goes
        assert_eq!(state.get("dev_kept"), Some(&json!({})));
    }

    #[test]
    fn only_twenty_told_are_kept_besides_those_still_owed() {
        let mut state = Map::new();
        owe(&mut state, ["00"]);
        record_told(&mut state, "00", "awaiting_approval", false);
        // the ids sort as they are told: the order holds in every build of the map
        for n in 10..35 {
            record_told(&mut state, &n.to_string(), "awaiting_approval", false);
        }
        let told = state.get("dev_told").and_then(Value::as_object).expect("told");
        assert_eq!(told.len(), 21);
        assert!(told.contains_key("00") && !told.contains_key("14") && told.contains_key("15"));
    }
}
