//! The guards of the outcomes group (docs/job-queue.md 1, 2, 4.5 and 4.6): what admission
//! answers, what a match is, what late evidence keeps and what a missing table is. Each
//! test looks at everything of its kind and says all of it at once.

mod support;
use support::TestDir;

use serde_json::{Value, json};
use velody_queue::config::UnitPrefix;
use velody_queue::db::{self, Database};
use velody_queue::store::rules::{Facts, Ids, Job, Now, Order, Others, decide};
use velody_queue::store::table::JsonText;
use velody_queue::store::{self, Event, Submission};

fn opened(tag: &str) -> (TestDir, rusqlite::Connection) {
    let dir = TestDir::new(&format!("q3-guard-{tag}"));
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    match db::open_database(&dir.join("queue.db"), &dir.join("backups")).unwrap() {
        Database::Ready(conn) => (dir, conn),
        Database::Degraded { cause, .. } => panic!("degraded: {cause}"),
    }
}

fn order(match_key: &str) -> Submission {
    order_of_kind("podcast", match_key)
}

fn order_of_kind(kind: &str, match_key: &str) -> Submission {
    Submission::read(&json!({
        "kind": kind, "request": {"about": "gardening"}, "title": "Garden podcast",
        "device": "demo-phone", "gpu": 0, "match_key": match_key,
    }))
}

fn apply(
    conn: &mut rusqlite::Connection,
    id: &str,
    version: i64,
    name: &str,
    args: Value,
) -> Result<store::Answer, store::Error> {
    let prefix = UnitPrefix::parse("vqt-guard").unwrap();
    let event = Event::read(name, args).unwrap();
    store::apply(conn, &prefix, id, version, event)
}

/// 34: the job of `steps`, each applied at the version it read, as a caller in step with
/// the job does; its folder, connection, id and version.
fn driven(tag: &str, steps: &[(&str, Value)]) -> (TestDir, rusqlite::Connection, String, i64) {
    let (dir, mut conn) = opened(tag);
    let id = store::admit(&mut conn, "k1", order("m")).unwrap().id;
    let mut version = 1;
    for (name, args) in steps {
        version = apply(&mut conn, &id, version, name, args.clone())
            .unwrap()
            .version;
    }
    (dir, conn, id, version)
}

/// The job as `decide` reads it: queued, of `match_key`, replacing `replaces`.
fn job(match_key: &str, replaces: &[&str]) -> Facts {
    let order = Order {
        kind: "podcast".into(),
        request: JsonText("{}".into()),
        title: "Garden podcast".into(),
        device: "demo-phone".into(),
        gpu: Some(0),
        match_key: match_key.into(),
        replaces: replaces.iter().map(|key| (*key).to_owned()).collect(),
    };
    let ids = Ids {
        id: "q-made-up".into(),
        seq: 1,
        order_no: 1,
    };
    Facts {
        job: Job::new(ids, order, None, Now(0)),
        attempts: Vec::new(),
        effects: Vec::new(),
        slot: None,
    }
}

/// Whether `active`, the match key of another job that is starting, running or
/// cancelling, holds the start of this one.
fn held(match_key: &str, replaces: &[&str], active: &str) -> bool {
    let mut others = Others {
        active_keys: vec![active.to_owned()],
        ..Others::default()
    };
    let start = Event::Start {
        resource: "gpu0".to_owned(),
    };
    match decide(
        &mut job(match_key, replaces),
        &mut others,
        start,
        Now(1_000),
    ) {
        Ok(answer) if answer.attempt == Some(1) => false,
        Err("held") => true,
        other => panic!("fixture did not start or report held: {other:?}"),
    }
}

/// Section 1 step 1 and 6.2: admission matches within a kind, and a start checks exact keys,
/// including replacement keys that are escaped when stored as JSON.
#[test]
fn a_match_is_the_whole_match_key() {
    let mut wrong = Vec::new();
    for (first, second, second_kind, merged) in [
        ("garden", "garden", "podcast", true),
        ("garden", "garden", "file_task", false),
        ("garden", "garden-week", "podcast", false),
        ("garden-week", "garden", "podcast", false),
    ] {
        let (_dir, mut conn) = opened("merge");
        let one = store::admit(&mut conn, "k1", order(first)).unwrap();
        let two = store::admit(&mut conn, "k2", order_of_kind(second_kind, second)).unwrap();
        let found = (two.merged, two.id == one.id);
        if found != (merged, merged) {
            wrong.push(format!(
                "podcast {first:?} then {second_kind} {second:?}: merged, the same job: {found:?}"
            ));
        }
    }
    for (key, replaces, active, expected) in [
        ("garden", Vec::new(), "garden", true),
        ("garden", Vec::new(), "garden-week", false),
        ("garden-week", Vec::new(), "garden", false),
        ("bed", vec!["garden-week"], "garden-week", true),
        ("bed", vec!["garden-week"], "garden", false),
        ("bed", Vec::new(), "garden-week", false),
        ("bed", vec!["a\"b"], "a\"b", true),
        ("bed", vec!["x", "y"], ",", false),
    ] {
        let found = held(key, &replaces, active);
        if found != expected {
            wrong.push(format!(
                "{key:?} replacing {replaces:?} beside {active:?}: held {found}"
            ));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "admission matches within a kind and start checks each replacement key whole"
    );
}

/// Section 1: an order reads as the contract names it and nothing else; what does not
/// read is refused, never taken loosely.
#[test]
fn an_order_is_refused_for_what_the_contract_does_not_name() {
    let mut wrong = Vec::new();
    for (fault, body) in [
        (
            "an unknown field",
            json!({"kind": "podcast", "match_key": "m", "priority": 1}),
        ),
        (
            "an unknown nest",
            json!({"kind": "podcast", "match_key": "m", "extra": {"deep": [1]}}),
        ),
        (
            "gpu as text",
            json!({"kind": "podcast", "match_key": "m", "gpu": "0"}),
        ),
        ("kind as a number", json!({"kind": 7, "match_key": "m"})),
        (
            "match_key as a list",
            json!({"kind": "podcast", "match_key": ["m"]}),
        ),
        (
            "title as a number",
            json!({"kind": "podcast", "match_key": "m", "title": 7}),
        ),
        (
            "device as null",
            json!({"kind": "podcast", "match_key": "m", "device": null}),
        ),
        (
            "request as text",
            json!({"kind": "podcast", "match_key": "m", "request": "text"}),
        ),
        (
            "replaces as text",
            json!({"kind": "podcast", "match_key": "m", "replaces": "x"}),
        ),
    ] {
        let (_dir, mut conn) = opened("strict");
        let found = store::admit(&mut conn, "k1", Submission::read(&body))
            .map(|_| "accepted".to_owned())
            .unwrap_or_else(|e| e.code().to_owned());
        if found != "bad_args" {
            wrong.push(format!("{fault}: {found}"));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "an order that is not the contract's is refused"
    );
}

/// Section 4.6: an exhausted counter is corruption.
#[test]
fn an_exhausted_order_counter_is_corruption() {
    let (_dir, mut conn) = opened("counter");
    conn.execute_batch("UPDATE meta SET value = '9223372036854775807' WHERE key = 'order_no'")
        .unwrap();
    let found = store::admit(&mut conn, "k1", order("m"))
        .map(|_| "accepted".to_owned())
        .unwrap_or_else(|e| e.code().to_owned());
    assert_eq!(found, "degraded", "a counter at its end is corruption");
}

/// 4.6: the queue runs fixed SQL, so a table that is not there is a corrupt database,
/// which degrades the service; it is no error to retry.
#[test]
fn a_missing_table_is_a_corrupt_database_not_a_generic_error() {
    let mut wrong = Vec::new();
    for (sql, door) in [
        ("DROP TABLE jobs", "cancel"),
        ("DROP TABLE jobs", "read"),
        (
            "ALTER TABLE jobs RENAME COLUMN state TO former_state",
            "count",
        ),
        ("DROP TABLE attempts", "cancel"),
        ("DROP TABLE attempts", "read"),
        ("DROP TABLE effects", "cancel"),
        ("DROP TABLE slots", "cancel"),
        ("DROP TABLE news", "cancel"),
    ] {
        let (_dir, mut conn) = opened("schema");
        let id = store::admit(&mut conn, "k1", order("m")).unwrap().id;
        // Inject schema loss without SQLite enforcing the intact schema's references.
        conn.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
        conn.execute_batch(sql).unwrap();
        let answer = if door == "read" {
            store::get(&conn, &id).map(|_| "read".to_owned())
        } else if door == "count" {
            store::counters(&conn).map(|_| "counted".to_owned())
        } else {
            apply(&mut conn, &id, 1, "cancel", json!({})).map(|_| "accepted".to_owned())
        };
        let found = answer.unwrap_or_else(|e| e.code().to_owned());
        if found != "degraded" {
            wrong.push(format!("{sql}, {door}: {found}"));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "a missing table is a corrupt database, never a generic error"
    );
}

/// 34, section 2: late evidence. An event at a stale version answers `stale`, and what it
/// carries for its own attempt is kept: exit fields, the ordinary result, a receipt of its
/// effect, a claim. The job, its version, its slot, its effects and the news do not move;
/// a stale event that carries nothing for an attempt changes nothing at all.
#[test]
fn late_evidence_is_kept_on_its_own_attempt_and_nothing_else_moves() {
    const HASH: &str = "abababababababababababababababababababababababababababababababab";
    let start = |resource: &str| ("start", json!({"resource": resource}));
    let cancel = || ("cancel", json!({}));
    let stopped = |attempt: i64| ("stop_confirmed", json!({"attempt": attempt}));
    let proposal = || {
        (
            "exit_proposal",
            json!({"attempt": 1, "effects": [
                {"n": 1, "payload_hash": HASH, "receiver": "file_task", "keyed": true},
                {"n": 2, "payload_hash": HASH, "receiver": "file_task", "keyed": true}
            ]}),
        )
    };
    let approved = || {
        (
            "approve",
            json!({"effect": 1, "payload_hash": HASH, "payload": true}),
        )
    };
    let kept = || ("exit_ok", json!({"attempt": 1, "result": {"first": true}}));
    // A work attempt cancelled without a record; an effect attempt that may have been sent.
    let cancelled = || vec![start("gpu0"), cancel(), stopped(1)];
    let sent = || {
        vec![
            start("gpu0"),
            proposal(),
            approved(),
            start("cpu1"),
            cancel(),
            stopped(2),
        ]
    };
    // His answer closed effect 1; the current attempt is now sending effect 2.
    let newer_effect = || {
        vec![
            start("gpu0"),
            proposal(),
            approved(),
            start("cpu1"),
            ("effect_unknown", json!({"attempt": 2, "effect": 1})),
            ("resolve_applied", json!({"effect": 1})),
            (
                "approve",
                json!({"effect": 2, "payload_hash": HASH, "payload": true}),
            ),
            start("cpu1"),
        ]
    };
    let receipt = |n: i64| json!({"n": n, "state": "applied", "source": "receiver"});
    // The claim of an attempt, which `get` does not show.
    let claim = |conn: &rusqlite::Connection, id: &str, n: i64| -> Option<String> {
        conn.query_row(
            "SELECT claim FROM attempts WHERE job = ?1 AND n = ?2",
            rusqlite::params![id, n],
            |r| r.get(0),
        )
        .unwrap()
    };
    // What late evidence does not move: the job without its attempts, its effects among
    // them, its slot and the count of its news.
    let unmoved = |conn: &rusqlite::Connection, id: &str| -> Value {
        let mut job = store::get(conn, id).unwrap()["job"].clone();
        job.as_object_mut().unwrap().remove("attempts");
        let slots = conn
            .prepare("SELECT resource, attempt_n FROM slots WHERE job = ?1 ORDER BY resource")
            .unwrap()
            .query_map([id], |r| {
                Ok(json!({
                    "resource": r.get::<_, String>(0)?,
                    "attempt_n": r.get::<_, i64>(1)?,
                }))
            })
            .unwrap()
            .collect::<Result<Vec<Value>, _>>()
            .unwrap();
        let news: i64 = conn
            .query_row("SELECT count(*) FROM news WHERE job = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap();
        json!({"job": job, "slots": slots, "news": news})
    };
    // The whole view with the named attempt masked out.
    let beside = |view: &Value, attempt: i64| -> Value {
        let mut view = view.clone();
        for a in view["job"]["attempts"].as_array_mut().unwrap() {
            if a["n"] == json!(attempt) {
                *a = Value::Null;
            }
        }
        view
    };
    let mut wrong = Vec::new();
    // What is kept, the job as it was made, the stale event, the attempt it names, what
    // the attempt reads afterwards, and its claim.
    for (name, steps, event, attempt, expected, held) in [
        (
            "the exit of a cancelled attempt",
            cancelled(),
            (
                "exit_retryable",
                json!({
                    "attempt": 1,
                    "exit": {"result": "signal", "code": "killed", "status": "TERM"},
                }),
            ),
            1,
            json!({
                "n": 1, "kind": "work", "effect_n": null, "outcome": "lost",
                "exit_result": "signal", "exit_code": "killed", "exit_status": "TERM",
                "result": null, "receipt": null,
            }),
            None,
        ),
        (
            "the result of a cancelled attempt",
            cancelled(),
            ("exit_ok", json!({"attempt": 1, "result": {"text": "kept"}})),
            1,
            json!({
                "n": 1, "kind": "work", "effect_n": null, "outcome": "lost",
                "exit_result": null, "exit_code": null, "exit_status": null,
                "result": {"text": "kept"}, "receipt": null,
            }),
            None,
        ),
        (
            "a result that is already there",
            vec![start("gpu0"), cancel(), stopped(1), kept()],
            (
                "exit_ok",
                json!({"attempt": 1, "result": {"text": "again"}}),
            ),
            1,
            json!({
                "n": 1, "kind": "work", "effect_n": null, "outcome": "lost",
                "exit_result": null, "exit_code": null, "exit_status": null,
                "result": {"first": true}, "receipt": null,
            }),
            None,
        ),
        (
            "a receipt of the attempt's effect",
            sent(),
            ("exit_ok", json!({"attempt": 2, "receipt": receipt(1)})),
            2,
            json!({
                "n": 2, "kind": "effect", "effect_n": 1, "outcome": "lost",
                "exit_result": null, "exit_code": null, "exit_status": null,
                "result": null,
                "receipt": {"n": 1, "state": "applied", "source": "receiver"},
            }),
            None,
        ),
        (
            "a receipt for an older attempt, not the current effect",
            newer_effect(),
            ("exit_ok", json!({"attempt": 2, "receipt": receipt(1)})),
            2,
            json!({
                "n": 2, "kind": "effect", "effect_n": 1, "outcome": "unknown",
                "exit_result": null, "exit_code": null, "exit_status": null,
                "result": null, "receipt": {"n": 1, "state": "applied", "source": "receiver"},
            }),
            None,
        ),
        (
            "a claim on an open attempt",
            vec![start("gpu0")],
            ("launch_ok", json!({"attempt": 1, "claim": "inv-late"})),
            1,
            json!({
                "n": 1, "kind": "work", "effect_n": null, "outcome": null,
                "exit_result": null, "exit_code": null, "exit_status": null,
                "result": null, "receipt": null,
            }),
            Some("inv-late"),
        ),
        (
            "a claim on a cancelled attempt",
            cancelled(),
            ("launch_ok", json!({"attempt": 1, "claim": "inv-late"})),
            1,
            json!({
                "n": 1, "kind": "work", "effect_n": null, "outcome": "lost",
                "exit_result": null, "exit_code": null, "exit_status": null,
                "result": null, "receipt": null,
            }),
            Some("inv-late"),
        ),
    ] {
        let (_dir, mut conn, id, version) = driven("late", &steps);
        let was = (store::get(&conn, &id).unwrap(), unmoved(&conn, &id));
        let found = apply(&mut conn, &id, version.saturating_sub(1), event.0, event.1)
            .map(|_| "accepted".to_owned())
            .unwrap_or_else(|e| e.code().to_owned());
        let now = store::get(&conn, &id).unwrap();
        let attempt_now = now["job"]["attempts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["n"] == json!(attempt));
        if found != "stale"
            || attempt_now != Some(&expected)
            || claim(&conn, &id, attempt).as_deref() != held
            || beside(&now, attempt) != beside(&was.0, attempt)
            || unmoved(&conn, &id) != was.1
        {
            wrong.push(format!(
                "{name} at a stale version: {found}; the attempt {attempt_now:?}; {}",
                now["job"]
            ));
        }
    }
    // What carries nothing for an attempt, or what the job must not take from a stale
    // caller: nothing at all changes.
    for (name, steps, event) in [
        ("a cancel", cancelled(), ("cancel", json!({}))),
        (
            "a told",
            cancelled(),
            ("told", json!({"state": "cancelled"})),
        ),
        (
            "a start",
            cancelled(),
            ("start", json!({"resource": "gpu0"})),
        ),
        (
            "an attempt that is not",
            cancelled(),
            (
                "exit_ok",
                json!({"attempt": 99, "result": {"text": "nowhere"}}),
            ),
        ),
        (
            "a receipt for the current effect on an older attempt",
            newer_effect(),
            ("exit_ok", json!({"attempt": 2, "receipt": receipt(2)})),
        ),
        (
            "his answer",
            sent(),
            ("resolve_applied", json!({"effect": 1})),
        ),
        (
            "the success of an open attempt",
            vec![start("gpu0")],
            (
                "exit_ok",
                json!({"attempt": 1, "result": {"text": "early"}}),
            ),
        ),
        (
            "the loss of an open attempt",
            vec![start("gpu0")],
            ("attempt_lost", json!({"attempt": 1})),
        ),
    ] {
        let (_dir, mut conn, id, version) = driven("late-nothing", &steps);
        let was = (store::get(&conn, &id).unwrap(), unmoved(&conn, &id));
        let changes = conn.total_changes();
        let found = apply(&mut conn, &id, version.saturating_sub(1), event.0, event.1)
            .map(|_| "accepted".to_owned())
            .unwrap_or_else(|e| e.code().to_owned());
        if found != "stale"
            || conn.total_changes() != changes
            || (store::get(&conn, &id).unwrap(), unmoved(&conn, &id)) != was
        {
            wrong.push(format!(
                "{name} at a stale version: {found}, and the file moved"
            ));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "late evidence is kept on its own attempt, and nothing else moves"
    );
}
