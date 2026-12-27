//! The rules several events share, on plain structs without a database (sections 1, 2,
//! 6.1, 6.4 and 7), and what only the file can show: the slot, late evidence, repeats and
//! a column that does not read back.

use serde_json::{Value, json};
use velody_queue::config::UnitPrefix;
use velody_queue::db::{self, Database};
use velody_queue::store::rules::{Facts, Ids, Job, Now, Order, Others, Reply, Rival, decide};
use velody_queue::store::table::{EffectState, JsonText};
use velody_queue::store::{self, Event, State, Submission};

const HASH: &str = "abababababababababababababababababababababababababababababababab";

fn facts(kind: &str, gpu: Option<i64>) -> Facts {
    let order = Order {
        kind: kind.into(),
        request: JsonText("{}".into()),
        title: "Garden podcast".into(),
        device: "demo-phone".into(),
        gpu,
        match_key: "podcast".into(),
        replaces: Vec::new(),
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

fn try_with(
    f: &mut Facts,
    others: &mut Others,
    name: &str,
    args: Value,
) -> Result<Reply, &'static str> {
    decide(f, others, Event::read(name, args)?, Now(1_000))
}

fn run(f: &mut Facts, name: &str, args: Value) {
    try_with(f, &mut Others::default(), name, args).unwrap_or_else(|c| panic!("{name}: {c}"));
}

fn refused(f: &mut Facts, name: &str, args: Value) -> &'static str {
    try_with(f, &mut Others::default(), name, args).expect_err(name)
}

fn effects(n: i64) -> Value {
    let row = |n| json!({"n": n, "payload_hash": HASH, "receiver": "file_task", "keyed": true});
    (1..=n).map(row).collect()
}

/// A job whose first of `n` effects is approved and dispatched as attempt 2.
fn sending(n: i64) -> Facts {
    let mut f = facts("podcast", Some(0));
    run(&mut f, "start", json!({"resource": "gpu0"}));
    run(
        &mut f,
        "exit_proposal",
        json!({"attempt": 1, "effects": effects(n)}),
    );
    run(
        &mut f,
        "approve",
        json!({"effect": 1, "payload_hash": HASH, "payload": true}),
    );
    run(&mut f, "start", json!({"resource": "cpu1"}));
    f
}

fn rival() -> Others {
    Others {
        rival: Some(Rival {
            id: "q-later".into(),
            order_no: 2,
        }),
        ..Others::default()
    }
}

#[test]
fn an_effect_that_may_have_been_sent_turns_an_end_into_uncertain() {
    let mut f = sending(1);
    run(&mut f, "exit_retryable", json!({"attempt": 2}));
    run(&mut f, "cancel", json!({}));
    assert_eq!(f.job.state, State::Uncertain);
    assert_eq!(f.effects[0].state, EffectState::Unknown);
    assert_eq!(f.job.ended_at, None);

    let mut f = sending(1);
    let receipt = json!({"n": 1, "state": "not_applied", "source": "local"});
    run(
        &mut f,
        "exit_retryable",
        json!({"attempt": 2, "receipt": receipt}),
    );
    run(&mut f, "cancel", json!({}));
    assert_eq!(f.job.state, State::Cancelled);
}

#[test]
fn only_a_job_without_effects_yields_to_a_waiting_rival() {
    let mut f = facts("podcast", Some(0));
    run(&mut f, "start", json!({"resource": "gpu0"}));
    try_with(
        &mut f,
        &mut rival(),
        "exit_retryable",
        json!({"attempt": 1}),
    )
    .unwrap();
    assert_eq!(f.job.state, State::Replaced);
    assert_eq!(f.job.replaced_by.as_deref(), Some("q-later"));

    // It may have been sent: replacing it would skip the ending rule.
    let mut f = sending(1);
    try_with(
        &mut f,
        &mut rival(),
        "exit_retryable",
        json!({"attempt": 2}),
    )
    .unwrap();
    assert_eq!(f.job.state, State::RetryWait);
}

#[test]
fn an_attempt_with_a_claim_is_never_never_ran() {
    let mut f = facts("podcast", Some(0));
    run(&mut f, "start", json!({"resource": "gpu0"}));
    run(
        &mut f,
        "launch_ok",
        json!({"attempt": 1, "claim": "inv-made-up"}),
    );
    let code = refused(&mut f, "never_ran", json!({"attempt": 1}));
    assert_eq!(code, "not_applicable");
    assert_eq!(f.attempts[0].outcome, None);
}

#[test]
fn the_answer_of_the_launch_is_committed_with_its_claim() {
    let mut f = facts("podcast", Some(0));
    run(&mut f, "start", json!({"resource": "gpu0"}));
    let event = Event::LaunchOk {
        attempt: 1,
        claim: Some("inv-made-up".into()),
        answered: true,
    };
    decide(&mut f, &mut Others::default(), event, Now(1_000)).unwrap();
    assert_eq!(f.job.state, State::Running);
    assert_eq!(f.attempts[0].claim.as_deref(), Some("inv-made-up"));
    assert!(f.attempts[0].launched_at.is_some());
}

#[test]
fn the_fifth_never_ran_fails_and_the_third_counted_attempt_fails() {
    let mut f = facts("podcast", Some(0));
    for attempt in 1..=5 {
        run(&mut f, "start", json!({"resource": "gpu0"}));
        run(&mut f, "never_ran", json!({"attempt": attempt}));
        if attempt < 5 {
            assert_eq!(f.job.state, State::RetryWait);
            run(&mut f, "retry_due", json!({}));
        }
    }
    assert_eq!(f.job.last_code.as_deref(), Some("launch_failed"));

    let mut f = facts("podcast", Some(0));
    for attempt in 1..=3 {
        run(&mut f, "start", json!({"resource": "gpu0"}));
        // No code given: the outcome is its own.
        run(&mut f, "attempt_lost", json!({"attempt": attempt}));
        assert_eq!(f.job.last_code.as_deref(), Some("lost"));
        if attempt < 3 {
            run(&mut f, "retry_due", json!({}));
        }
    }
    assert_eq!(f.job.state, State::Failed);
}

#[test]
fn a_resource_that_is_no_slot_of_the_class_is_refused() {
    for (gpu, resource) in [(Some(0), "gpu1"), (None, "gpu0"), (None, "cpu9")] {
        let mut f = facts("podcast", gpu);
        let args = json!({"resource": resource});
        assert_eq!(
            refused(&mut f, "start", args),
            "wrong_resource",
            "{resource}"
        );
    }
    let mut f = facts("podcast", None);
    run(&mut f, "start", json!({"resource": "cpu2"}));
}

#[test]
fn the_store_refuses_a_start_at_or_past_its_age_deadline() {
    for now in [Now(3_600), Now(3_601)] {
        let mut f = facts("podcast", Some(0));
        let event = Event::Start {
            resource: "gpu0".into(),
        };
        assert_eq!(
            decide(&mut f, &mut Others::default(), event, now).unwrap_err(),
            "age_deadline"
        );
        assert_eq!(f.job.state, State::Queued);
        assert!(f.slot.is_none() && f.attempts.is_empty());
    }
}

#[test]
fn only_a_counted_attempt_ends_the_queue_age_clock() {
    let mut f = facts("podcast", Some(0));
    let deadline = f.job.age_deadline.clone();
    run(&mut f, "start", json!({"resource": "gpu0"}));
    run(&mut f, "never_ran", json!({"attempt": 1}));
    assert_eq!(f.job.age_deadline, deadline);
    run(&mut f, "retry_due", json!({}));
    run(&mut f, "start", json!({"resource": "gpu0"}));
    run(&mut f, "exit_retryable", json!({"attempt": 2}));
    assert_eq!(f.job.state, State::RetryWait);
    assert_eq!(f.job.age_deadline, None);
    assert!(
        sending(1).job.age_deadline.is_some(),
        "approval starts a new clock"
    );
}

#[test]
fn a_proposal_is_a_work_attempts_with_hashes_and_at_least_one_effect() {
    let mut f = facts("podcast", Some(0));
    run(&mut f, "start", json!({"resource": "gpu0"}));
    let mut not_hex = effects(1);
    not_hex[0]["payload_hash"] = json!("z".repeat(64));
    for proposal in [json!([]), not_hex] {
        let args = json!({"attempt": 1, "effects": proposal});
        assert_eq!(refused(&mut f, "exit_proposal", args), "bad_proposal");
    }
    let mut f = sending(1);
    let args = json!({"attempt": 2, "effects": effects(1)});
    assert_eq!(refused(&mut f, "exit_proposal", args), "bad_proposal");
}

#[test]
fn an_effect_attempt_without_a_receipt_leaves_a_question_he_can_answer() {
    let mut f = sending(2);
    // Another effect than the attempt's is not the one in doubt.
    let args = json!({"attempt": 2, "effect": 2});
    assert_eq!(refused(&mut f, "effect_unknown", args), "bad_args");
    run(&mut f, "exit_ok", json!({"attempt": 2}));
    assert_eq!(
        (f.job.state, f.effects[0].state),
        (State::Uncertain, EffectState::Unknown)
    );
    run(&mut f, "resolve_applied", json!({"effect": 1}));
    assert_eq!(f.job.state, State::AwaitingUser);
}

#[test]
fn a_strict_result_is_never_kept() {
    let mut f = facts("later", Some(1));
    run(&mut f, "start", json!({"resource": "gpu1"}));
    run(
        &mut f,
        "exit_ok",
        json!({"attempt": 1, "result": {"text": "made up"}}),
    );
    assert_eq!(f.job.state, State::Succeeded);
    assert_eq!(
        (f.job.result.clone(), f.attempts[0].result.clone()),
        (None, None)
    );
    run(
        &mut f,
        "never_ran",
        json!({"attempt": 1, "result": {"text": "late"}}),
    );
    assert_eq!(f.attempts[0].result, None);
}

fn open(tag: &str) -> rusqlite::Connection {
    let dir = std::env::temp_dir().join(format!("q3-test-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("backups")).unwrap();
    match db::open_database(&dir.join("queue.db"), &dir.join("backups")).unwrap() {
        Database::Ready(conn) => conn,
        Database::Degraded { cause, .. } => panic!("degraded: {cause}"),
    }
}

fn order(match_key: &str) -> Submission {
    Submission::read(&json!({
        "kind": "podcast", "request": {"about": "gardening"}, "title": "Garden podcast",
        "device": "demo-phone", "gpu": 0, "match_key": match_key,
    }))
}

fn prefix() -> UnitPrefix {
    UnitPrefix::parse("vqt-test").unwrap()
}

fn apply(
    conn: &mut rusqlite::Connection,
    id: &str,
    v: i64,
    name: &str,
    args: Value,
) -> store::Answer {
    let event = Event::read(name, args).unwrap();
    store::apply(conn, &prefix(), id, v, event).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn the_slot_stays_until_the_settle_commit_and_late_evidence_is_written_once() {
    let mut conn = open("slot");
    let a = store::admit(&mut conn, "k1", order("m1")).unwrap().id;
    let b = store::admit(&mut conn, "k2", order("m2")).unwrap().id;
    apply(&mut conn, &a, 1, "start", json!({"resource": "gpu0"}));
    apply(&mut conn, &a, 2, "cancel", json!({}));
    let start = Event::Start {
        resource: "gpu0".into(),
    };
    let taken = store::apply(&mut conn, &prefix(), &b, 1, start).unwrap_err();
    assert_eq!(taken.code(), "busy_resource");
    apply(&mut conn, &a, 3, "stop_confirmed", json!({"attempt": 1}));
    apply(&mut conn, &b, 1, "start", json!({"resource": "gpu0"}));

    let exit = json!({"result": "success", "code": "exited", "status": "0"});
    let args = json!({"attempt": 1, "exit": exit});
    let first = apply(&mut conn, &a, 4, "never_ran", args.clone());
    let again = apply(&mut conn, &a, 4, "never_ran", args);
    assert_eq!((first.changed, again.changed), (true, false));
    assert_eq!((again.state, again.version), (State::Cancelled, 4));
}

#[test]
fn repeats_answer_without_writing() {
    let mut conn = open("repeat");
    let first = store::admit(&mut conn, "k1", order("m1")).unwrap();
    let repeat = store::admit(&mut conn, "k1", order("m1")).unwrap();
    assert_eq!(
        (&repeat.id, repeat.again, repeat.changed),
        (&first.id, true, false)
    );
    let id = first.id;
    apply(&mut conn, &id, 1, "start", json!({"resource": "gpu0"}));
    apply(&mut conn, &id, 2, "exit_fatal", json!({"attempt": 1}));
    let retry = apply(&mut conn, &id, 3, "user_retry", json!({}));
    let again = apply(&mut conn, &id, 3, "user_retry", json!({}));
    assert_eq!(
        (again.id, again.already, again.changed),
        (retry.id, true, false)
    );
    apply(&mut conn, &id, 3, "told", json!({"state": "failed"}));
    let before = store::counters(&conn).unwrap();
    let told = apply(&mut conn, &id, 4, "told", json!({"state": "failed"}));
    assert_eq!((told.already, told.changed), (true, false));
    assert_eq!(before, store::counters(&conn).unwrap());
}

#[test]
fn a_column_we_wrote_that_does_not_read_back_is_a_corrupt_database() {
    let mut conn = open("corrupt");
    let id = store::admit(&mut conn, "k1", order("m1")).unwrap().id;
    conn.execute_batch("UPDATE jobs SET request = 'not json'")
        .unwrap();
    assert_eq!(store::get(&conn, &id).unwrap_err().code(), "degraded");
    let cancel = store::apply(&mut conn, &prefix(), &id, 1, Event::Cancel {}).unwrap_err();
    assert_eq!(cancel.code(), "degraded");
    conn.execute_batch("DELETE FROM meta WHERE key = 'gap_seq'")
        .unwrap();
    assert_eq!(store::counters(&conn).unwrap_err().code(), "degraded");
}

#[test]
fn a_receivers_receipt_answers_whatever_the_event_is_called() {
    let applied = json!({"n": 1, "state": "applied", "source": "receiver"});
    let not_applied = json!({"n": 1, "state": "not_applied", "source": "receiver"});
    for name in ["never_ran", "exit_retryable", "exit_fatal", "attempt_lost"] {
        for (receipt, state, effect) in [
            (&applied, State::Succeeded, EffectState::Applied),
            (&not_applied, State::Failed, EffectState::NotApplied),
        ] {
            let mut f = sending(1);
            run(&mut f, name, json!({"attempt": 2, "receipt": receipt}));
            assert_eq!((f.job.state, f.effects[0].state), (state, effect), "{name}");
        }
    }
    let mut f = sending(1);
    let args = json!({"attempt": 2, "effect": 1, "receipt": applied});
    run(&mut f, "effect_unknown", args);
    assert_eq!(f.job.state, State::Succeeded);

    let mut f = sending(1);
    run(&mut f, "cancel", json!({}));
    let args = json!({"attempt": 2, "receipt": not_applied});
    run(&mut f, "stop_confirmed", args);
    assert_eq!(
        (f.job.state, f.effects[0].state),
        (State::Cancelled, EffectState::NotApplied)
    );
}

/// The first attempt of the effect settled as retryable; its `applied` arrived afterwards.
fn heard_late(n: i64) -> Facts {
    let mut f = sending(n);
    run(&mut f, "exit_retryable", json!({"attempt": 2}));
    let receipt = json!({"n": 1, "state": "applied", "source": "receiver"});
    run(&mut f, "exit_ok", json!({"attempt": 2, "receipt": receipt}));
    assert_eq!(f.job.state, State::RetryWait);
    f
}

#[test]
fn a_late_applied_receipt_is_followed_by_the_next_event_and_never_sent_again() {
    for name in ["retry_due", "age_deadline", "cancel"] {
        let mut f = heard_late(1);
        run(&mut f, name, json!({}));
        assert_eq!(f.job.state, State::Succeeded, "{name}");
        assert_eq!(f.effects[0].state, EffectState::Applied, "{name}");
    }
    let mut f = heard_late(2);
    run(&mut f, "cancel", json!({}));
    assert_eq!(
        (f.job.state, f.effects[1].state),
        (State::Cancelled, EffectState::Cancelled)
    );

    // The receipt came when the job was already queued again: nothing is launched.
    let mut f = sending(1);
    run(&mut f, "exit_retryable", json!({"attempt": 2}));
    run(&mut f, "retry_due", json!({}));
    let receipt = json!({"n": 1, "state": "applied", "source": "receiver"});
    run(&mut f, "exit_ok", json!({"attempt": 2, "receipt": receipt}));
    run(&mut f, "start", json!({"resource": "cpu1"}));
    assert_eq!((f.job.state, f.attempts.len()), (State::Succeeded, 2));
}

#[test]
fn after_a_late_applied_receipt_he_can_neither_deny_it_nor_retry() {
    let mut f = sending(1);
    for attempt in [2, 3, 4] {
        run(&mut f, "exit_retryable", json!({"attempt": attempt}));
        if attempt < 4 {
            run(&mut f, "retry_due", json!({}));
            run(&mut f, "start", json!({"resource": "cpu1"}));
        }
    }
    assert_eq!(f.job.state, State::Uncertain);
    let receipt = json!({"n": 1, "state": "applied", "source": "receiver"});
    run(&mut f, "exit_ok", json!({"attempt": 2, "receipt": receipt}));
    let args = json!({"effect": 1});
    assert_eq!(
        refused(&mut f, "resolve_not_applied", args),
        "contradiction"
    );

    let mut f = sending(1);
    run(&mut f, "exit_fatal", json!({"attempt": 2}));
    run(&mut f, "resolve_dismiss", json!({"effect": 1}));
    f.job.state = State::Failed;
    run(&mut f, "exit_ok", json!({"attempt": 2, "receipt": receipt}));
    assert_eq!(refused(&mut f, "user_retry", json!({})), "retry_conflict");
}

#[test]
fn a_cancelled_job_closes_a_dispatched_effect_that_was_never_sent() {
    let mut f = sending(1);
    run(&mut f, "cancel", json!({}));
    let receipt = json!({"n": 1, "state": "not_applied", "source": "local"});
    run(
        &mut f,
        "exit_fatal",
        json!({"attempt": 2, "receipt": receipt}),
    );
    assert_eq!(
        (f.job.state, f.effects[0].state),
        (State::Cancelled, EffectState::Cancelled)
    );
}

#[test]
fn a_failed_job_has_the_outcomes_word_where_recovery_names_no_code() {
    for (name, code) in [("exit_fatal", "fatal"), ("exit_retryable", "retryable")] {
        let mut f = facts("podcast", Some(0));
        for attempt in 1..=3 {
            run(&mut f, "start", json!({"resource": "gpu0"}));
            run(&mut f, name, json!({"attempt": attempt, "code": ""}));
            if f.job.state == State::Failed {
                break;
            }
            run(&mut f, "retry_due", json!({}));
        }
        assert_eq!(f.job.last_code.as_deref(), Some(code));
    }
}

#[test]
fn a_match_is_of_the_same_kind_and_takes_the_later_gpu_and_replaces() {
    let mut conn = open("match");
    let order = |kind: &str, gpu: i64, replaces: &[&str]| {
        Submission::read(&json!({
            "kind": kind, "gpu": gpu, "match_key": "m", "replaces": replaces,
        }))
    };
    let first = store::admit(&mut conn, "k1", order("podcast", 0, &[])).unwrap();
    let other = store::admit(&mut conn, "k2", order("file_task", 0, &[])).unwrap();
    assert!(!other.merged);
    let merged = store::admit(&mut conn, "k3", order("podcast", 1, &["x"])).unwrap();
    assert_eq!((merged.merged, &merged.id), (true, &first.id));
    let job = store::get(&conn, &first.id).unwrap();
    assert_eq!(job["job"]["gpu"], 1);
    let replaces: String = conn
        .query_row(
            "SELECT replaces FROM jobs WHERE id = ?1",
            [&first.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(replaces, r#"["x"]"#);
    // The waiting job of the other kind is no rival: the retried one stays.
    apply(
        &mut conn,
        &first.id,
        2,
        "start",
        json!({"resource": "gpu1"}),
    );
    let args = json!({"attempt": 1});
    let answer = apply(&mut conn, &first.id, 3, "exit_retryable", args);
    assert_eq!(answer.state, State::RetryWait);
}

#[test]
fn an_order_is_read_strictly_and_a_receiver_has_a_name() {
    let mut conn = open("strict");
    for (field, value) in [
        ("gpu", json!("0")),
        ("title", json!(7)),
        ("device", Value::Null),
        ("request", json!("text")),
        ("priority", json!(1)),
    ] {
        let mut body = json!({"kind": "podcast", "match_key": "m"});
        body[field] = value;
        let err = store::admit(&mut conn, "k1", Submission::read(&body)).unwrap_err();
        assert_eq!(err.code(), "bad_args", "{field}");
    }

    let mut f = facts("podcast", Some(0));
    run(&mut f, "start", json!({"resource": "gpu0"}));
    for receiver in [json!({"receiver": " "}), json!({})] {
        let mut proposal = effects(1);
        let row = proposal[0].as_object_mut().unwrap();
        row.remove("receiver");
        row.extend(receiver.as_object().unwrap().clone());
        let args = json!({"attempt": 1, "effects": proposal});
        assert_eq!(refused(&mut f, "exit_proposal", args), "bad_proposal");
    }
}

#[test]
fn a_name_that_is_no_event_is_told_from_bad_arguments() {
    for args in [Value::Null, json!({}), json!("text"), json!({"attempt": 1})] {
        assert_eq!(Event::read("explode", args).unwrap_err(), "bad_event");
    }
    for (name, args) in [
        ("cancel", json!([])),
        ("cancel", json!({"attempt": 1})),
        ("approve", Value::Null),
        (
            "exit_ok",
            json!({"attempt": 1, "receipt": {"n": 1, "state": "maybe", "source": "local"}}),
        ),
    ] {
        assert_eq!(Event::read(name, args).unwrap_err(), "bad_args", "{name}");
    }
}

/// Opens a version 2 file again after `damage`; the cause, when it is given up.
fn reopened(tag: &str, damage: &str) -> Option<String> {
    let mut conn = open(tag);
    store::admit(&mut conn, "k1", order("m1")).unwrap();
    conn.execute_batch(damage).unwrap();
    drop(conn);
    let dir = std::env::temp_dir().join(format!("q3-test-{}-{tag}", std::process::id()));
    match db::open_database(&dir.join("queue.db"), &dir.join("backups")).unwrap() {
        Database::Ready(_) => None,
        Database::Degraded { cause, .. } => Some(cause),
    }
}

#[test]
fn what_cannot_be_read_degrades_the_start() {
    assert_eq!(reopened("sound", "SELECT 1"), None);
    for (tag, damage) in [
        ("table", "DROP TABLE stray_limits"),
        (
            "state",
            "PRAGMA ignore_check_constraints = ON; UPDATE jobs SET state = 'later'",
        ),
        ("news", "UPDATE news SET applied = '['"),
        ("answer", "UPDATE order_keys SET answer = '{}'"),
        (
            "number",
            "UPDATE meta SET value = 'x' WHERE key = 'gap_seq'",
        ),
        (
            "order-end",
            "UPDATE meta SET value = '9223372036854775807' WHERE key = 'order_no'",
        ),
        (
            "version-end",
            "UPDATE jobs SET version = 9223372036854775807",
        ),
        (
            "news-end",
            "UPDATE sqlite_sequence SET seq = 9223372036854775807",
        ),
    ] {
        assert!(reopened(tag, damage).is_some(), "{tag}");
    }
}

#[test]
fn a_bad_snapshot_read_rolls_back_counters_and_episode() {
    let mut conn = open("snapshot-rollback");
    store::admit(&mut conn, "k1", order("m1")).unwrap();
    conn.execute_batch("UPDATE jobs SET title = x'CAFE'")
        .unwrap();
    let before = store::counters(&conn).unwrap();
    let episode = "velody-pod-00000000000000000000000000000000";
    assert!(store::reads::snapshot(&mut conn, 10, 15, Some(episode)).is_err());
    assert_eq!(store::counters(&conn).unwrap(), before);
    let episodes: i64 = conn
        .query_row(
            "SELECT count(*) FROM meta WHERE key LIKE 'episode_%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(episodes, 0);
}

#[test]
fn a_whole_job_resolution_is_durable_and_does_not_dispatch() {
    let mut conn = open("whole-job");
    let id = store::admit(&mut conn, "k1", order("m1")).unwrap().id;
    conn.execute_batch("UPDATE jobs SET state = 'uncertain', restore_question = 1")
        .unwrap();
    let args = json!({"effect": 0});
    let a = apply(&mut conn, &id, 1, "resolve_applied", args.clone());
    assert_eq!((a.state, a.version), (State::Succeeded, 2));
    let repeat = apply(&mut conn, &id, 2, "resolve_applied", args.clone());
    assert!(repeat.already && !repeat.changed);
    let other = Event::read("resolve_dismiss", args).unwrap();
    assert_eq!(
        store::apply(&mut conn, &prefix(), &id, 2, other)
            .unwrap_err()
            .code(),
        "contradiction"
    );
    assert_eq!(store::counters(&conn).unwrap().unfinished, 0);
}
