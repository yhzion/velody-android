//! The store's transition and history invariants at the event boundary.

use serde_json::{Value, json};
use velody_queue::store::rules::{Facts, Ids, Job, Now, Order, Others, Reply, Rival, decide};
use velody_queue::store::table::{EffectState, Outcome, ResolveAnswer};
use velody_queue::store::{Event, State};

const NOW: Now = Now(1000);
const HASH: &str = "abababababababababababababababababababababababababababababababab";

fn job(kind: &str, gpu: Option<i64>) -> Facts {
    let order = serde_json::from_value(json!({"kind": kind, "match_key": "m", "gpu": gpu}))
        .expect("valid order fixture");
    Facts {
        job: Job::new(Ids::default(), order, None, Now(0)),
        attempts: Vec::new(),
        effects: Vec::new(),
        slot: None,
    }
}

fn event(f: &mut Facts, name: &str, args: Value) -> Result<Reply, &'static str> {
    decide(
        f,
        &mut Others::default(),
        Event::read(name, args).expect("valid event fixture"),
        NOW,
    )
}

fn step(f: &mut Facts, name: &str, args: Value) {
    event(f, name, args).unwrap_or_else(|err| panic!("fixture event {name}: {err}"));
}

fn work(kind: &str) -> Facts {
    let mut f = job(kind, None);
    step(&mut f, "start", json!({"resource": "cpu1"}));
    f
}

fn proposal(n: i64) -> Value {
    (1..=n)
        .map(|n| json!({"n": n, "payload_hash": HASH, "receiver": "file_task", "keyed": true}))
        .collect()
}

fn sending(n: i64) -> Facts {
    let mut f = work("podcast");
    step(
        &mut f,
        "exit_proposal",
        json!({"attempt": 1, "effects": proposal(n)}),
    );
    step(
        &mut f,
        "approve",
        json!({"effect": 1, "payload_hash": HASH, "payload": true}),
    );
    step(&mut f, "start", json!({"resource": "cpu1"}));
    f
}

fn receipt(n: i64) -> Value {
    json!({"n": n, "state": "applied", "source": "receiver"})
}

fn phase(f: &mut Facts, state: State) {
    if state == State::Running {
        let attempt = f.job.current_attempt;
        step(f, "launch_ok", json!({"attempt": attempt}));
    } else if state == State::Cancelling {
        step(f, "cancel", json!({}));
    }
}

#[test]
fn a_retry_yields_only_before_the_job_has_effects() {
    let mut wrong = Vec::new();
    for state in [State::Starting, State::Running] {
        for name in ["never_ran", "exit_retryable", "attempt_lost"] {
            for has_effect in [false, true] {
                let mut f = if has_effect {
                    sending(1)
                } else {
                    work("podcast")
                };
                phase(&mut f, state);
                let mut others = Others {
                    rival: Some(Rival {
                        id: "later".into(),
                        order_no: 1,
                    }),
                    ..Others::default()
                };
                let args = json!({"attempt": f.job.current_attempt});
                let report = Event::read(name, args).expect("valid report fixture");
                let result = decide(&mut f, &mut others, report, NOW);
                let expected = if has_effect {
                    State::RetryWait
                } else {
                    State::Replaced
                };
                if result.is_err() || f.job.state != expected {
                    wrong.push(format!(
                        "{state:?}/{name}/effect={has_effect}: {result:?}, {:?}",
                        f.job.state
                    ));
                }
            }
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "a newer match may replace only work without effects"
    );
}

#[test]
fn only_ordinary_results_reach_attempt_history() {
    let mut wrong = Vec::new();
    for kind in ["podcast", "file_task"] {
        for late in [false, true] {
            let mut f = work(kind);
            if late {
                step(&mut f, "exit_fatal", json!({"attempt": 1}));
            }
            let result = json!({"text": "fixture"});
            let report = event(&mut f, "exit_ok", json!({"attempt": 1, "result": result}));
            let actual = f.attempts[0].result.as_ref().map(|r| r.0.as_str());
            let expected = (kind == "podcast").then_some(r#"{"text":"fixture"}"#);
            if report.is_err() || actual != expected {
                wrong.push(format!("{kind}/late={late}: {report:?}, {actual:?}"));
            }
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "strict results must not persist even as late evidence"
    );
}

#[test]
fn only_the_attempts_effect_can_become_unknown() {
    let mut wrong = Vec::new();
    for state in [State::Starting, State::Running, State::Cancelling] {
        for (n, expected) in [(2, "bad_args"), (3, "bad_args"), (4, "not_found")] {
            let mut f = sending(3);
            phase(&mut f, state);
            let before = f.clone();
            let code = event(&mut f, "effect_unknown", json!({"attempt": 2, "effect": n})).err();
            if code != Some(expected)
                || f.job != before.job
                || f.attempts != before.attempts
                || f.effects != before.effects
                || f.slot != before.slot
            {
                wrong.push(format!("{state:?}/effect={n}: {code:?}, {:?}", f.job.state));
            }
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "a report about another effect cannot settle this attempt"
    );
}

#[test]
fn an_applied_receipt_never_allows_another_send() {
    let mut wrong = Vec::new();
    for (during_settle, next, args) in [
        (true, "start", json!({"resource": "cpu1"})),
        (false, "retry_due", json!({})),
        (false, "age_deadline", json!({})),
        (false, "cancel", json!({})),
        (false, "start", json!({"resource": "cpu1"})),
    ] {
        let mut f = sending(1);
        let with_receipt = json!({"attempt": 2, "receipt": receipt(1)});
        if during_settle {
            step(&mut f, "exit_retryable", with_receipt);
            if (f.job.state, f.effects[0].state) != (State::Succeeded, EffectState::Applied) {
                wrong.push(format!(
                    "receipt at settlement: {:?}, {:?}",
                    f.job, f.effects
                ));
            }
            if f.job.state == State::RetryWait {
                step(&mut f, "retry_due", json!({}));
            }
        } else {
            step(&mut f, "exit_retryable", json!({"attempt": 2}));
            if next == "start" {
                step(&mut f, "retry_due", json!({}));
            }
            step(&mut f, "exit_ok", with_receipt);
        }
        let result = event(&mut f, next, args);
        if (f.job.state, f.effects[0].state, f.attempts.len())
            != (State::Succeeded, EffectState::Applied, 2)
            || f.slot.is_some()
            || (during_settle && !matches!(result, Err("not_applicable")))
            || (!during_settle && result.is_err())
        {
            wrong.push(format!(
                "during_settle={during_settle}/{next}: {result:?}, {:?}, {:?}",
                f.job, f.effects
            ));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "an applied receipt settles the effect before any retry"
    );
}

#[test]
fn an_effect_exit_can_report_just_its_receipt() {
    let mut wrong = Vec::new();
    for state in [State::Starting, State::Running, State::Cancelling] {
        for (applied, work_result) in [(true, false), (false, false), (false, true)] {
            let mut f = sending(1);
            phase(&mut f, state);
            let mut args = json!({"attempt": 2});
            if applied {
                args["receipt"] = receipt(1);
            }
            // A supplied result lets this row reach the unanswered-effect rule even
            // when the separate missing-result fault is replanted.
            if work_result {
                args["result"] = json!({});
            }
            let result = event(&mut f, "exit_ok", args);
            let (job_state, effect_state, expected_receipt) = if applied {
                (State::Succeeded, EffectState::Applied, Some(1))
            } else {
                (State::Uncertain, EffectState::Unknown, None)
            };
            let a = &f.attempts[1];
            if result.is_err()
                || a.outcome != Some(Outcome::Success)
                || a.receipt.map(|r| r.n) != expected_receipt
                || f.slot.is_some()
                || (f.job.state, f.effects[0].state) != (job_state, effect_state)
            {
                wrong.push(format!(
                    "{state:?}/receipt={applied}/result={work_result}: {result:?}, {a:?}, {:?}/{:?}",
                    f.job.state, f.effects[0].state
                ));
            }
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "an effect exit records its receipt or leaves an unknown effect to resolve"
    );
}

#[test]
fn an_unconfigured_receiver_is_refused_before_recording_effects() {
    let mut f = work("file_task");
    let before = f.clone();
    let mut effects = proposal(2);
    effects[1]["receiver"] = json!("other");
    let result = event(
        &mut f,
        "exit_proposal",
        json!({"attempt": 1, "effects": effects}),
    );
    assert!(
        matches!(result, Err("bad_proposal"))
            && f.job == before.job
            && f.attempts == before.attempts
            && f.effects == before.effects
            && f.slot == before.slot,
        "each proposed effect needs its number, a configured receiver and a hex payload hash"
    );
}

#[test]
fn only_work_on_a_defined_slot_can_make_a_proposal() {
    let mut wrong = Vec::new();
    for (gpu, resource) in [
        (Some(2), "gpu0"),
        (Some(2), "gpu1"),
        (Some(2), "gpu2"),
        (Some(2), "cpu1"),
        (Some(2), "cpu2"),
        (None, "cpu99"),
    ] {
        let mut f = job("podcast", gpu);
        let code = event(&mut f, "start", json!({"resource": resource})).err();
        if code != Some("wrong_resource") || f.slot.is_some() || !f.attempts.is_empty() {
            wrong.push(format!("gpu={gpu:?}/{resource}: {code:?}"));
        }
    }
    for state in [State::Starting, State::Running, State::Cancelling] {
        for is_effect in [false, true] {
            let mut f = if is_effect {
                sending(1)
            } else {
                work("podcast")
            };
            phase(&mut f, state);
            let args = json!({"attempt": f.job.current_attempt, "effects": proposal(2)});
            let code = event(&mut f, "exit_proposal", args).err();
            let expected = if state == State::Cancelling {
                if is_effect {
                    (None, State::Uncertain, 1)
                } else {
                    (None, State::Cancelled, 0)
                }
            } else if is_effect {
                (Some("bad_proposal"), state, 1)
            } else {
                (None, State::AwaitingUser, 2)
            };
            let actual = (code, f.job.state, f.effects.len());
            if actual != expected {
                wrong.push(format!(
                    "{state:?}/effect={is_effect}: {actual:?}, wanted {expected:?}"
                ));
            }
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "only a work attempt on a defined slot can introduce effects"
    );
}

#[test]
fn settlement_keeps_exit_evidence_and_retires_the_age_clock_on_counted_work() {
    let mut wrong = Vec::new();
    for (state, name, outcome, effect) in [
        (State::Starting, "never_ran", Outcome::NeverRan, false),
        (State::Running, "exit_ok", Outcome::Success, false),
        (State::Running, "exit_proposal", Outcome::Proposal, false),
        (State::Running, "exit_retryable", Outcome::Retryable, false),
        (State::Running, "exit_fatal", Outcome::Fatal, false),
        (State::Starting, "attempt_lost", Outcome::Lost, false),
        (State::Cancelling, "stop_confirmed", Outcome::Lost, false),
        (State::Running, "effect_unknown", Outcome::Unknown, true),
    ] {
        let mut f = if effect { sending(1) } else { work("podcast") };
        phase(&mut f, state);
        let deadline = f.job.age_deadline.clone();
        let args = json!({
            "attempt": f.job.current_attempt, "effect": 1, "effects": proposal(1), "result": {},
            "exit": {"result": "exit-code", "code": "exited", "status": "7"},
        });
        let report = event(&mut f, name, args);
        let a = f.attempts.last().unwrap();
        let expected_deadline = if outcome == Outcome::NeverRan {
            deadline
        } else {
            None
        };
        if report.is_err()
            || a.outcome != Some(outcome)
            || f.job.age_deadline != expected_deadline
            || (name == "attempt_lost" && f.job.last_code.as_deref() != Some("lost"))
            || (
                a.exit_result.as_deref(),
                a.exit_code.as_deref(),
                a.exit_status.as_deref(),
            ) != (Some("exit-code"), Some("exited"), Some("7"))
        {
            wrong.push(format!(
                "{name}: {report:?}, deadline={:?}, last_code={:?}, {a:?}",
                f.job.age_deadline, f.job.last_code
            ));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "settlement keeps exit evidence and the lost code, and clears age after counted work"
    );
}

#[test]
fn late_evidence_is_fenced_to_its_attempt_and_effect() {
    let mut f = sending(2);
    step(&mut f, "exit_retryable", json!({"attempt": 2}));
    step(&mut f, "retry_due", json!({}));
    step(&mut f, "start", json!({"resource": "cpu1"}));
    let mut wrong = Vec::new();
    // Attempt 2 can gain its receipt, but the still-open attempt 3 cannot be settled by it.
    let mut found = f.clone();
    let report = event(
        &mut found,
        "exit_ok",
        json!({"attempt": 2, "receipt": receipt(1)}),
    );
    let mut previous = f.attempts[1].clone();
    previous.receipt = Some(serde_json::from_value(receipt(1)).unwrap());
    if report.is_err()
        || found.job != f.job
        || found.effects != f.effects
        || found.slot != f.slot
        || found.attempts != [f.attempts[0].clone(), previous, f.attempts[2].clone()]
    {
        wrong.push(format!(
            "attempt 2 report while attempt 3 is open: {report:?}, {found:?}"
        ));
    }
    step(&mut f, "exit_retryable", json!({"attempt": 3}));
    for (attempt, effect, expected) in [(99, 1, None), (3, 2, None), (3, 1, Some(1))] {
        let mut found = f.clone();
        let args = json!({"attempt": attempt, "receipt": receipt(effect)});
        let result = event(&mut found, "exit_ok", args);
        let actual: Vec<_> = found
            .attempts
            .iter()
            .map(|a| a.receipt.map(|r| r.n))
            .collect();
        if result.is_err()
            || actual != [None, None, expected]
            || found.job != f.job
            || found.effects != f.effects
            || found.slot != f.slot
        {
            wrong.push(format!(
                "attempt={attempt}/effect={effect}: {result:?}, {actual:?}"
            ));
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "late evidence belongs only to its numbered attempt and effect"
    );
}

#[test]
fn start_checks_the_age_deadline_before_taking_a_slot() {
    let mut wrong = Vec::new();
    for (second, expected) in [
        (3599, Ok(Some(1))),
        (3600, Err("age_deadline")),
        (3601, Err("age_deadline")),
    ] {
        for (gpu, slot) in [(None, "cpu1"), (Some(0), "gpu0"), (Some(1), "gpu1")] {
            let mut f = job("podcast", gpu);
            let start = Event::Start {
                resource: slot.into(),
            };
            let actual =
                decide(&mut f, &mut Others::default(), start, Now(second)).map(|r| r.attempt);
            if actual != expected
                || (expected.is_err() && (f.slot.is_some() || !f.attempts.is_empty()))
            {
                wrong.push(format!("{slot}/{second}: {actual:?}, wanted {expected:?}"));
            }
        }
    }
    assert_eq!(
        wrong,
        Vec::<String>::new(),
        "a job cannot dispatch at or after its queue-age deadline"
    );
}

#[test]
fn only_the_user_can_record_a_whole_job_answer() {
    let mut f = sending(1);
    step(&mut f, "exit_retryable", json!({"attempt": 2}));
    step(
        &mut f,
        "exit_ok",
        json!({"attempt": 2, "receipt": receipt(1)}),
    );
    step(&mut f, "retry_due", json!({}));
    assert_eq!(
        (f.job.state, f.effects[0].state, f.job.resolved),
        (State::Succeeded, EffectState::Applied, None),
        "a receiver receipt is not a whole-job resolution by the user"
    );

    let mut restored = job("file_task", None);
    restored.job.state = State::Uncertain;
    restored.job.restore_question = true;
    step(&mut restored, "resolve_applied", json!({"effect": 0}));
    assert_eq!(restored.job.resolved, Some(ResolveAnswer::Applied));
}

#[test]
fn an_order_does_not_ignore_unknown_fields() {
    let mut wrong = Vec::new();
    for field in ["priority", "titlle", "matchKey"] {
        let mut body = json!({"kind": "podcast", "match_key": "m"});
        body[field] = json!("unexpected");
        if serde_json::from_value::<Order>(body).is_ok() {
            wrong.push(field);
        }
    }
    assert_eq!(
        wrong,
        Vec::<&str>::new(),
        "unknown order fields must be refused"
    );
}
