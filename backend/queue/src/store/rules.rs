//! The rules of the queue on plain structs; no database here. `decide` takes the facts of
//! one job and changes them as the event demands; `rows` writes what differs.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::auth::sha256_hex;

use super::table::{
    EffectState, Event, JsonText, Next, Outcome, Proposed, Receipt, ReceiptState, Report,
    ResolveAnswer, Source, State, cell,
};

/// 6.1: the queue, the attempts of a phase, the launches in a row that never ran, and the
/// times in seconds.
pub const MAX_UNFINISHED: i64 = 32;
const MAX_ATTEMPTS: usize = 3;
const MAX_NEVER_RAN: i64 = 5;
const AGE: u64 = 3_600;
const APPROVAL: u64 = 1_200;
const UNCERTAINTY: u64 = 604_800;

/// The clock of one transaction, in unix seconds; read once and handed down.
#[derive(Clone, Copy)]
pub struct Now(pub u64);

impl Now {
    pub fn take() -> Self {
        Self(u64::try_from(crate::sys::now_secs()).unwrap_or(0))
    }

    pub fn text(self) -> String {
        self.after(0)
    }

    /// UTC text `2026-12-27T09:00:00Z`, `secs` from now (design 10).
    pub fn after(self, secs: u64) -> String {
        let unix = self.0.saturating_add(secs);
        let (secs, days) = (
            unix.checked_rem(86_400).unwrap_or(0),
            unix.checked_div(86_400).unwrap_or(0),
        );
        let z = days.saturating_add(719_468);
        let era = z.checked_div(146_097).unwrap_or(0);
        let doe = z.checked_rem(146_097).unwrap_or(0);
        let yoe = doe
            .saturating_sub(doe.checked_div(1_460).unwrap_or(0))
            .saturating_add(doe.checked_div(36_524).unwrap_or(0))
            .saturating_sub(doe.checked_div(146_096).unwrap_or(0))
            .checked_div(365)
            .unwrap_or(0);
        let doy = doe.saturating_sub(
            365u64
                .saturating_mul(yoe)
                .saturating_add(yoe.checked_div(4).unwrap_or(0))
                .saturating_sub(yoe.checked_div(100).unwrap_or(0)),
        );
        let mp = 5u64
            .saturating_mul(doy)
            .saturating_add(2)
            .checked_div(153)
            .unwrap_or(0);
        let d = doy
            .saturating_sub(
                153u64
                    .saturating_mul(mp)
                    .saturating_add(2)
                    .checked_div(5)
                    .unwrap_or(0),
            )
            .saturating_add(1);
        let m = if mp < 10 {
            mp.saturating_add(3)
        } else {
            mp.saturating_sub(9)
        };
        let y = yoe
            .saturating_add(era.saturating_mul(400))
            .saturating_add(u64::from(m <= 2));
        let (h, min, s) = (
            secs.checked_div(3_600).unwrap_or(0),
            secs.checked_rem(3_600)
                .unwrap_or(0)
                .checked_div(60)
                .unwrap_or(0),
            secs.checked_rem(60).unwrap_or(0),
        );
        format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}Z")
    }
}

/// A column of 0 or 1.
pub(super) fn flag<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    i64::deserialize(d).map(|v| v != 0)
}

/// A counter we add one to; at its end it is corrupt (4.6), so no sum overflows.
fn counter<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    let value = i64::deserialize(d)?;
    let open = (value < i64::MAX).then_some(value);
    open.ok_or_else(|| D::Error::custom("a counter at its end"))
}

/// One row of `jobs`, the columns the service reads or writes.
#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    #[serde(deserialize_with = "counter")]
    pub seq: i64,
    pub order_no: i64,
    pub kind: String,
    #[serde(deserialize_with = "flag")]
    pub strict: bool,
    pub request: JsonText,
    pub title: String,
    pub device: String,
    pub gpu: Option<i64>,
    pub match_key: String,
    pub replaces: Vec<String>,
    pub state: State,
    #[serde(deserialize_with = "counter")]
    pub version: i64,
    #[serde(deserialize_with = "counter")]
    pub revision: i64,
    #[serde(deserialize_with = "flag")]
    pub restored: bool,
    pub admitted_at: String,
    pub age_deadline: Option<String>,
    pub approval_deadline: Option<String>,
    pub uncertain_deadline: Option<String>,
    pub retry_at: Option<String>,
    #[serde(deserialize_with = "counter")]
    pub never_ran: i64,
    #[serde(deserialize_with = "counter")]
    pub current_attempt: i64,
    pub cancel_at: Option<String>,
    pub stop_sent_at: Option<String>,
    pub stop_escalated_at: Option<String>,
    pub ended_at: Option<String>,
    pub told_at: Option<String>,
    pub retry_of: Option<String>,
    pub replaced_by: Option<String>,
    #[serde(deserialize_with = "flag")]
    pub restore_question: bool,
    pub resolved: Option<ResolveAnswer>,
    pub last_code: Option<String>,
    pub result: Option<JsonText>,
    pub result_state: String,
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Attempt {
    pub n: i64,
    pub effect_n: Option<i64>,
    pub unit: String,
    pub boot_id: String,
    pub revision: i64,
    pub dispatched_at: String,
    pub claim: Option<String>,
    pub outcome: Option<Outcome>,
    pub exit_result: Option<String>,
    pub exit_code: Option<String>,
    pub exit_status: Option<String>,
    pub result: Option<JsonText>,
    pub receipt: Option<Receipt>,
    pub launched_at: Option<String>,
    pub recorded_at: Option<String>,
}

impl Attempt {
    fn ran(&self) -> bool {
        !matches!(self.outcome, None | Some(Outcome::NeverRan))
    }
}

#[derive(Clone, PartialEq, Debug, Default, Serialize, Deserialize)]
pub struct Effect {
    pub n: i64,
    pub payload_hash: String,
    pub receiver: String,
    #[serde(deserialize_with = "flag")]
    pub keyed: bool,
    pub state: EffectState,
    pub approved_at: Option<String>,
    pub receiver_key: Option<String>,
    pub attempt_n: Option<i64>,
    pub dispatched_at: Option<String>,
    pub receipt_at: Option<String>,
    pub resolved: Option<ResolveAnswer>,
}

#[derive(Clone, PartialEq, Debug, Deserialize)]
pub struct Slot {
    pub resource: String,
    pub attempt_n: i64,
    pub since: String,
}

/// One job with its attempts and effects by number, and the slot it holds.
#[derive(Clone, Debug)]
pub struct Facts {
    pub job: Job,
    pub attempts: Vec<Attempt>,
    pub effects: Vec<Effect>,
    pub slot: Option<Slot>,
}

/// What a new job takes from the file.
#[derive(Debug, Default, Deserialize)]
pub struct Ids {
    pub id: String,
    pub seq: i64,
    pub order_no: i64,
}

/// The waiting job of the same match key with the highest order number.
#[derive(Debug, Deserialize)]
pub struct Rival {
    pub id: String,
    pub order_no: i64,
}

/// The job an earlier user retry made of this one.
#[derive(Debug, Deserialize)]
pub struct Earlier {
    pub id: String,
    pub state: State,
    pub version: i64,
}

/// What an event needs of the other jobs; only what its rule reads is filled.
#[derive(Debug, Default)]
pub struct Others {
    /// The match keys of the other jobs that are starting, running or cancelling.
    pub active_keys: Vec<String>,
    /// The resource asked for is taken.
    pub taken: bool,
    pub rival: Option<Rival>,
    pub unfinished: i64,
    pub retry: Option<Earlier>,
    pub boot_id: String,
    /// The beginning of the unit's name, of the settings (9.1).
    pub prefix: String,
    pub next: Ids,
}

fn parameters<'de, D: Deserializer<'de>>(d: D) -> Result<JsonText, D::Error> {
    Map::deserialize(d).map(|m| JsonText(Value::Object(m).to_string()))
}

fn no_parameters() -> JsonText {
    JsonText("{}".into())
}

/// Section 1's order, read strictly. The gateway validates the values.
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Order {
    pub kind: String,
    #[serde(default = "no_parameters", deserialize_with = "parameters")]
    pub request: JsonText,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub device: String,
    pub gpu: Option<i64>,
    pub match_key: String,
    #[serde(default)]
    pub replaces: Vec<String>,
}

impl Job {
    /// A new job (sections 1 and 6.4): queued, one hour of age, strict unless a podcast.
    pub fn new(ids: Ids, order: Order, retry_of: Option<String>, now: Now) -> Job {
        let strict = order.kind != "podcast";
        Job {
            id: ids.id,
            seq: ids.seq,
            order_no: ids.order_no,
            kind: order.kind,
            strict,
            request: order.request,
            title: order.title,
            device: order.device,
            gpu: order.gpu,
            match_key: order.match_key,
            replaces: order.replaces,
            version: 1,
            revision: 1,
            admitted_at: now.text(),
            age_deadline: Some(now.after(AGE)),
            retry_of,
            result_state: if strict { "strict" } else { "ordinary" }.into(),
            ..Job::default()
        }
    }

    fn enter(&mut self, state: State, now: Now) {
        self.state = state;
        if state.is_terminal() {
            self.ended_at = Some(now.text());
        }
    }

    fn clear_timers(&mut self) {
        self.retry_at = None;
        self.approval_deadline = None;
        self.uncertain_deadline = None;
    }
}

/// Section 1, step 1: a waiting match takes the new parameters and keeps its place.
pub fn merge(job: &mut Job, order: &Order, order_no: i64, now: Now) {
    job.request.clone_from(&order.request);
    job.title.clone_from(&order.title);
    job.device.clone_from(&order.device);
    job.gpu = order.gpu;
    job.replaces.clone_from(&order.replaces);
    job.order_no = order_no;
    job.revision = job.revision.saturating_add(1);
    job.never_ran = 0;
    job.age_deadline = Some(now.after(AGE));
    if job.state == State::RetryWait {
        job.retry_at = Some(now.text());
    }
}

/// Section 1: a later order took its place; unspoken, so already told.
pub fn replace(job: &mut Job, by: &str, now: Now) {
    job.enter(State::Replaced, now);
    job.replaced_by = Some(by.into());
    job.told_at = Some(now.text());
    job.retry_at = None;
}

/// What the answer says beside the job's state and version.
#[derive(Default, Debug)]
pub struct Reply {
    pub already: bool,
    pub attempt: Option<i64>,
    /// A write that counts even when it changes no text (`stop_overdue` in one second).
    pub touched: bool,
    pub retry: Option<Retried>,
}

#[derive(Debug)]
pub enum Retried {
    Earlier(Earlier),
    New(Box<Job>),
}

/// The rule of one event on the facts of one job; an error is the refusal's code.
pub fn decide(
    f: &mut Facts,
    others: &mut Others,
    event: Event,
    now: Now,
) -> Result<Reply, &'static str> {
    use {Event as E, Next as N};
    let mut reply = Reply::default();
    let next = cell(f.job.state, &event);
    // Section 7, a receipt that comes late: what would send again or deny it applies it.
    let denies = matches!(
        next,
        N::CancelEnding | N::RetryDue | N::AgeDeadline | N::Start
    );
    if denies && let Some(n) = heard_applied(f) {
        if matches!(next, Next::CancelEnding) {
            f.job.cancel_at = Some(now.text());
        }
        applied(f, n, now);
        return Ok(reply);
    }
    match (next, event) {
        (Next::Refused(code), _) => return Err(code),
        (Next::Already, _) => reply.already = true,
        (Next::CancelRunning, _) => {
            f.job.enter(State::Cancelling, now);
            f.job.cancel_at = Some(now.text());
            f.job.stop_sent_at = None;
            f.job.stop_escalated_at = None;
        }
        (Next::CancelEnding, _) => {
            f.job.cancel_at = Some(now.text());
            end(f, now, State::Cancelled, None);
        }
        (Next::Retry, _) => reply.retry = Some(user_retry(f, others, now)?),
        (Next::Start, E::Start { resource }) => {
            reply.attempt = Some(start(f, others, resource, now)?);
        }
        (
            Next::LaunchOk,
            E::LaunchOk {
                attempt,
                claim,
                answered,
            },
        ) => launch_ok(f, attempt, claim, answered, now),
        // What wakes the settlement is the scheduler.
        (Next::LaunchUnconfirmed, _) => {}
        (Next::RetryDue, _) => {
            f.job.retry_at = None;
            f.job.enter(State::Queued, now);
        }
        (Next::ApprovalDeadline, _) => {
            unanswered(f, 0);
            end(f, now, State::Unanswered, None);
        }
        (Next::AgeDeadline, _) => end(f, now, State::Expired, None),
        (Next::UncertainDeadline, _) => end(f, now, State::Unknown, None),
        (Next::StopOverdue, _) => {
            f.job.stop_escalated_at = Some(now.text());
            reply.touched = true;
        }
        (Next::StopSent, _) => {
            f.job.stop_sent_at.get_or_insert_with(|| now.text());
        }
        (
            Next::Approve,
            E::Approve {
                effect,
                payload_hash,
                payload,
            },
        ) => {
            reply.already = approve(f, effect, &payload_hash, payload, now)?;
        }
        (Next::Decline, E::Decline { effect }) => {
            reply.already = decline(f, effect, now)?;
        }
        (
            Next::Resolve(answer),
            E::ResolveApplied { effect }
            | E::ResolveNotApplied { effect }
            | E::ResolveDismiss { effect },
        ) => {
            reply.already = resolve(f, effect, answer, now)?;
        }
        (Next::Told, E::Told { state, episode }) => {
            if state != Some(f.job.state)
                || episode.is_some_and(|episode| {
                    let job = &f.job;
                    job.kind != "podcast"
                        || job.state != State::Succeeded
                        || job.strict
                        || job.order_no != episode.order_no
                        || job
                            .result
                            .as_ref()
                            .and_then(|r| serde_json::from_str::<Value>(&r.0).ok())
                            .and_then(|r| {
                                r.get("id").and_then(Value::as_str).map(|s| s == episode.id)
                            })
                            != Some(true)
                })
            {
                return Err("contradiction");
            }
            reply.already = f.job.told_at.is_some();
            f.job.told_at.get_or_insert_with(|| now.text());
        }
        (Next::Settle, event) => {
            let (outcome, report) = event.report().ok_or("internal")?;
            settle(f, others, outcome, report, now)?;
        }
        (Next::Evidence, event) => {
            if let Some((_, report)) = event.report() {
                evidence(f, &report);
            }
        }
        _ => return Err("internal"),
    }
    Ok(reply)
}

fn effect(f: &mut Facts, n: Option<i64>) -> Option<&mut Effect> {
    f.effects.iter_mut().find(|e| Some(e.n) == n)
}

fn lowest(effects: &[Effect], state: EffectState) -> Option<i64> {
    effects.iter().find(|e| e.state == state).map(|e| e.n)
}

/// The proposals after effect `n` that he did not answer (or declined the way to).
fn unanswered(f: &mut Facts, n: i64) {
    for e in &mut f.effects {
        if e.state == EffectState::Proposed && e.n > n {
            e.state = EffectState::Unanswered;
        }
    }
}

/// 6.1: a phase's count is its attempt rows whose outcome is not `never_ran`, a row
/// without an outcome included.
fn counted(f: &Facts, effect_n: Option<i64>) -> usize {
    f.attempts
        .iter()
        .filter(|a| a.effect_n == effect_n && a.outcome != Some(Outcome::NeverRan))
        .count()
}

/// Section 7: an attempt of the effect ran, without a local no-send receipt, and no
/// receiver receipt on it or a later one settles that send; nor did he.
fn possibly_sent(attempts: &[Attempt], effect: &Effect) -> bool {
    let of = || attempts.iter().filter(|a| a.effect_n == Some(effect.n));
    let local_no_send = |r: Receipt| r.source == Source::Local && r.state != ReceiptState::Applied;
    effect.resolved.is_none()
        && of().any(|a| {
            a.ran()
                && !a.receipt.is_some_and(local_no_send)
                && !of().any(|later| {
                    later.n >= a.n && later.receipt.is_some_and(|r| r.source == Source::Receiver)
                })
        })
}

/// The effect a receiver has `applied` on some attempt (7) and the file does not yet say so.
fn heard_applied(f: &Facts) -> Option<i64> {
    let applied = |r: Receipt| r.source == Source::Receiver && r.state == ReceiptState::Applied;
    let said = f.attempts.iter().filter(|a| a.receipt.is_some_and(applied));
    let open = |n: &i64| {
        f.effects
            .iter()
            .any(|e| e.n == *n && e.state != EffectState::Applied)
    };
    said.filter_map(|a| a.effect_n).find(open)
}

/// The ending rule of section 7: an effect that may have been sent makes `uncertain` of
/// every `cancelled`, `expired` and `failed`; a `cancelled` end closes the unsent effects.
fn end(f: &mut Facts, now: Now, to: State, code: Option<&str>) {
    if let Some(code) = code {
        f.job.last_code = Some(code.into());
    }
    if matches!(to, State::Cancelled | State::Expired | State::Failed) {
        let mut open = false;
        for e in &mut f.effects {
            if possibly_sent(&f.attempts, e) {
                e.state = EffectState::Unknown;
                open = true;
            }
        }
        if open {
            return ask(f, now);
        }
    }
    f.job.clear_timers();
    f.job.enter(to, now);
    if to == State::Cancelled {
        // Nothing that may have been sent is left here: every unsent effect is closed.
        for e in &mut f.effects {
            use EffectState::{Approved, Dispatched, Proposed};
            if matches!(e.state, Proposed | Approved | Dispatched) {
                e.state = EffectState::Cancelled;
            }
        }
    }
}

/// The question of `uncertain`: 7 days.
fn ask(f: &mut Facts, now: Now) {
    f.job.clear_timers();
    f.job.enter(State::Uncertain, now);
    f.job.uncertain_deadline = Some(now.after(UNCERTAINTY));
}

/// He is asked for the lowest proposal: 20 minutes.
fn awaiting(f: &mut Facts, now: Now) {
    f.job.clear_timers();
    f.job.enter(State::AwaitingUser, now);
    f.job.approval_deadline = Some(now.after(APPROVAL));
}

/// Section 1: a job without an effect record that would wait yields to a waiting job of
/// its match key with a higher order number; otherwise the backoff of 6.1.
fn to_retry(f: &mut Facts, others: &Others, effect_n: Option<i64>, at_once: bool, now: Now) {
    if f.effects.is_empty()
        && let Some(rival) = &others.rival
        && rival.order_no > f.job.order_no
    {
        return replace(&mut f.job, &rival.id, now);
    }
    let backoff = match counted(f, effect_n) {
        _ if at_once => 0,
        0 | 1 => 30,
        _ => 120,
    };
    f.job.clear_timers();
    f.job.enter(State::RetryWait, now);
    f.job.retry_at = Some(now.after(backoff));
}

/// The applied rule of section 7: later proposals are asked for unless cancellation was
/// committed; with none left the job succeeded, even if he cancelled.
fn applied(f: &mut Facts, n: i64, now: Now) {
    if let Some(e) = effect(f, Some(n)) {
        e.state = EffectState::Applied;
        e.resolved = Some(ResolveAnswer::Applied);
        e.receipt_at = Some(now.text());
    }
    let later = |e: &Effect| e.state == EffectState::Proposed && e.n > n;
    if !f.effects.iter().any(later) {
        end(f, now, State::Succeeded, None);
    } else if f.job.state == State::Cancelling || f.job.cancel_at.is_some() {
        end(f, now, State::Cancelled, None);
    } else {
        awaiting(f, now);
    }
}

/// The effect was not applied, by the receiver's receipt or by his answer; either is the
/// answer on record.
fn not_applied(f: &mut Facts, n: Option<i64>, to: State, now: Now) {
    if let Some(e) = effect(f, n) {
        e.state = EffectState::NotApplied;
        e.resolved = Some(ResolveAnswer::NotApplied);
        e.receipt_at = Some(now.text());
    }
    end(f, now, to, Some("not_applied"));
}

/// An effect attempt without a decisive receipt and without a safe retry.
fn unknown(f: &mut Facts, n: Option<i64>, now: Now) {
    if let Some(e) = effect(f, n) {
        e.state = EffectState::Unknown;
    }
    ask(f, now);
}

/// Section 7, the approval response in its order; true: it was approved already.
fn approve(
    f: &mut Facts,
    n: i64,
    hash: &str,
    payload: bool,
    now: Now,
) -> Result<bool, &'static str> {
    let asked =
        f.job.state == State::AwaitingUser && lowest(&f.effects, EffectState::Proposed) == Some(n);
    let e = effect(f, Some(n)).ok_or("not_awaiting")?;
    let same = e.payload_hash == hash;
    if e.approved_at.is_some() {
        return same.then_some(true).ok_or("hash_mismatch");
    }
    if e.state == EffectState::Declined {
        return Err("contradiction");
    }
    if !asked {
        return Err("not_awaiting");
    }
    if !same {
        return Err("hash_mismatch");
    }
    if !payload {
        // Missing or changed bytes: nothing is approved.
        end(f, now, State::Failed, Some("payload_lost"));
        return Ok(false);
    }
    let (id, revision) = (&f.job.id, f.job.revision);
    let key = format!("velody-queue-effect-v1\n{id}\n{revision}\n{n}\n{hash}");
    let key = sha256_hex(key.as_bytes());
    if let Some(e) = effect(f, Some(n)) {
        e.state = EffectState::Approved;
        e.approved_at = Some(now.text());
        e.receiver_key = Some(key);
    }
    f.job.approval_deadline = None;
    f.job.age_deadline = Some(now.after(AGE));
    f.job.enter(State::Queued, now);
    Ok(false)
}

/// The decline response of 9.3; true: it was declined already.
fn decline(f: &mut Facts, n: i64, now: Now) -> Result<bool, &'static str> {
    let asked =
        f.job.state == State::AwaitingUser && lowest(&f.effects, EffectState::Proposed) == Some(n);
    let e = effect(f, Some(n)).ok_or("not_awaiting")?;
    if e.state == EffectState::Declined {
        return Ok(true);
    }
    if e.approved_at.is_some() {
        return Err("contradiction");
    }
    if !asked {
        return Err("not_awaiting");
    }
    e.state = EffectState::Declined;
    unanswered(f, n);
    end(f, now, State::Declined, None);
    Ok(false)
}

/// Section 7, resolve: his recorded answer first in every state; otherwise only the
/// current question of `uncertain`.
fn resolve(f: &mut Facts, n: i64, answer: ResolveAnswer, now: Now) -> Result<bool, &'static str> {
    if n == 0 && f.job.restore_question {
        if let Some(recorded) = f.job.resolved {
            return (recorded == answer).then_some(true).ok_or("contradiction");
        }
        if f.job.state != State::Uncertain {
            return Err("not_uncertain");
        }
        f.job.resolved = Some(answer);
        match answer {
            ResolveAnswer::Applied => {
                for e in &mut f.effects {
                    e.state = EffectState::Applied;
                }
                end(f, now, State::Succeeded, None);
            }
            ResolveAnswer::NotApplied => {
                for e in f
                    .effects
                    .iter_mut()
                    .filter(|e| e.state == EffectState::Unknown)
                {
                    e.state = EffectState::NotApplied;
                    e.resolved = Some(answer);
                }
                end(f, now, State::Failed, Some("not_applied"));
            }
            ResolveAnswer::Dismiss => end(f, now, State::Unknown, None),
        }
        return Ok(false);
    }
    let asked = f.job.state == State::Uncertain
        && !f.job.restore_question
        && lowest(&f.effects, EffectState::Unknown) == Some(n);
    let heard = heard_applied(f) == Some(n);
    let e = effect(f, Some(n)).ok_or("not_uncertain")?;
    if let Some(recorded) = e.resolved {
        return (recorded == answer).then_some(true).ok_or("contradiction");
    }
    if !asked || e.state != EffectState::Unknown {
        return Err("not_uncertain");
    }
    match answer {
        ResolveAnswer::Applied => applied(f, n, now),
        // His word cannot undo the receiver's (section 7, a receipt that comes late).
        ResolveAnswer::NotApplied if heard => return Err("contradiction"),
        ResolveAnswer::NotApplied => not_applied(f, Some(n), State::Failed, now),
        ResolveAnswer::Dismiss => {
            e.resolved = Some(answer);
            end(f, now, State::Unknown, None);
        }
    }
    Ok(false)
}

/// The resources an attempt fits (6.2, 6.3); effects always use CPU slots.
pub(crate) fn fits(effect: bool, gpu: Option<i64>) -> &'static [&'static str] {
    match (effect, gpu) {
        (false, Some(0)) => &["gpu0"],
        (false, Some(1)) => &["gpu1"],
        (false, Some(_)) => &[],
        _ => &["cpu1", "cpu2"],
    }
}

/// `start` (6.2, 6.1, section 1): the attempt, the effect's dispatch and the slot.
fn start(f: &mut Facts, others: &Others, resource: String, now: Now) -> Result<i64, &'static str> {
    let job = &f.job;
    if job
        .age_deadline
        .as_deref()
        .is_some_and(|at| at <= now.text().as_str())
    {
        return Err("age_deadline");
    }
    let mut active = others.active_keys.iter();
    if active.any(|key| *key == job.match_key || job.replaces.contains(key)) {
        return Err("held");
    }
    if others.taken {
        return Err("busy_resource");
    }
    // The lowest approved effect, else the dispatched one again (section 7).
    let effect_n = lowest(&f.effects, EffectState::Approved)
        .or_else(|| lowest(&f.effects, EffectState::Dispatched));
    if !fits(effect_n.is_some(), job.gpu).contains(&resource.as_str()) {
        return Err("wrong_resource");
    }
    if counted(f, effect_n) >= MAX_ATTEMPTS {
        return Err("phase_limit");
    }
    let n = f.job.current_attempt.saturating_add(1);
    f.attempts.push(Attempt {
        n,
        effect_n,
        unit: format!("{}-{}-a{n}", others.prefix, f.job.id),
        boot_id: others.boot_id.clone(),
        revision: f.job.revision,
        dispatched_at: now.text(),
        ..Attempt::default()
    });
    if let Some(e) = effect(f, effect_n) {
        e.state = EffectState::Dispatched;
        e.attempt_n = Some(n);
        e.dispatched_at = Some(now.text());
    }
    f.slot = Some(Slot {
        resource,
        attempt_n: n,
        since: now.text(),
    });
    f.job.current_attempt = n;
    f.job.enter(State::Starting, now);
    Ok(n)
}

/// `launch_ok`: the current attempt of a `starting` job runs. A late answer or an
/// observed claim is evidence on its own attempt and never sends a stop. `answered`:
/// `systemd-run` said yes, and brings the claim when that could be read.
fn launch_ok(f: &mut Facts, attempt: i64, claim: Option<String>, answered: bool, now: Now) {
    let current = f.job.state == State::Starting && attempt == f.job.current_attempt;
    let Some(a) = f.attempts.iter_mut().find(|a| a.n == attempt) else {
        return;
    };
    let moves = current && a.outcome.is_none();
    // Without a claim it can only be the answer.
    if answered || claim.is_none() {
        a.launched_at.get_or_insert_with(|| now.text());
    }
    if let Some(claim) = claim
        && (moves || a.claim.is_none())
    {
        a.claim = Some(claim);
    }
    if moves {
        f.job.enter(State::Running, now);
    }
}

/// 6.4: one linked job with the original parameters; the original never changes.
fn user_retry(f: &Facts, others: &mut Others, now: Now) -> Result<Retried, &'static str> {
    if let Some(earlier) = others.retry.take() {
        return Ok(Retried::Earlier(earlier));
    }
    let applied =
        heard_applied(f).is_some() || f.effects.iter().any(|e| e.state == EffectState::Applied);
    let restored = f.job.restored && f.job.kind != "podcast";
    if others.rival.is_some() || applied || restored {
        return Err("retry_conflict");
    }
    if others.unfinished >= MAX_UNFINISHED {
        return Err("queue_full");
    }
    let job = &f.job;
    let order = Order {
        kind: job.kind.clone(),
        request: job.request.clone(),
        title: job.title.clone(),
        device: job.device.clone(),
        gpu: job.gpu,
        match_key: job.match_key.clone(),
        replaces: job.replaces.clone(),
    };
    let ids = std::mem::take(&mut others.next);
    let retry = Job::new(ids, order, Some(job.id.clone()), now);
    Ok(Retried::New(Box::new(retry)))
}

/// The receivers an effect may name (section 7): a proposal for any other is refused before he is asked.
const RECEIVERS: [&str; 1] = ["file_task"];

/// A proposal is numbered from 1, with a SHA-256 and a configured receiver for each (7).
pub(crate) fn valid_proposal(rows: &[Proposed]) -> bool {
    let hash = |h: &str| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit());
    !rows.is_empty()
        && (1..).zip(rows).all(|(n, e)| {
            e.n == n && hash(&e.payload_hash) && RECEIVERS.contains(&e.receiver.as_str())
        })
}

/// The settle commit of 4.5 step 4(e): the guards, the attempt's outcome and records, the
/// freed slot, the count of 6.1, then the rule of the outcome.
fn settle(
    f: &mut Facts,
    others: &Others,
    outcome: Outcome,
    report: Report,
    now: Now,
) -> Result<(), &'static str> {
    let current = f.job.current_attempt;
    let open = |a: &Attempt| a.n == report.attempt && a.n == current && a.outcome.is_none();
    let Some(i) = f.attempts.iter().position(open) else {
        evidence(f, &report);
        return Ok(());
    };
    let Some(attempt) = f.attempts.get(i) else {
        return Err("bad_args");
    };
    let (effect_n, claimed) = (attempt.effect_n, attempt.claim.is_some());
    let cancelling = f.job.state == State::Cancelling;
    // What the move needs of the arguments the plan names.
    let missing = match outcome {
        Outcome::Success => effect_n.is_none() && report.result.is_none(),
        Outcome::Proposal => report.effects.is_none(),
        Outcome::Unknown => report.effect.is_none(),
        Outcome::NeverRan | Outcome::Retryable | Outcome::Fatal | Outcome::Lost => false,
    };
    if missing {
        return Err("bad_args");
    }
    let proposed = report.effects.unwrap_or_default();
    if outcome == Outcome::Proposal
        && !cancelling
        && (effect_n.is_some() || !f.effects.is_empty() || !valid_proposal(&proposed))
    {
        return Err("bad_proposal");
    }
    if outcome == Outcome::Unknown && report.effect != effect_n {
        let exists = f.effects.iter().any(|e| Some(e.n) == report.effect);
        return Err(if exists { "bad_args" } else { "not_found" });
    }
    // 4.5 step 4: a claim in the database says the attempt has run.
    if outcome == Outcome::NeverRan && claimed {
        return Err("not_applicable");
    }
    let strict = f.job.strict;
    let Some(a) = f.attempts.get_mut(i) else {
        return Err("bad_args");
    };
    a.outcome = Some(outcome);
    let exit = report.exit.unwrap_or_default();
    (a.exit_result, a.exit_code, a.exit_status) = (exit.result, exit.code, exit.status);
    // 8.1: a strict result is never kept in the file.
    a.result = report.result.filter(|_| !strict);
    a.receipt = report.receipt.filter(|r| Some(r.n) == effect_n);
    a.recorded_at = Some(now.text());
    let answered = a.receipt.is_some_and(|r| r.source == Source::Receiver);
    f.slot = None;
    let never = outcome == Outcome::NeverRan;
    f.job.never_ran = if never {
        f.job.never_ran.saturating_add(1)
    } else {
        0
    };
    if !never {
        f.job.age_deadline = None;
    }
    let failed = if cancelling {
        State::Cancelled
    } else {
        State::Failed
    };
    // Section 7: a receiver's receipt answers for the effect, whatever the event is called.
    if let Some(n) = heard_applied(f) {
        applied(f, n, now);
        return Ok(());
    }
    // Section 3: `failed` always has a code; where recovery names none, the outcome's word.
    let code = report.code.as_deref().filter(|c| !c.is_empty());
    match outcome {
        // A receiver's receipt still unheard here says `not_applied`.
        _ if answered => not_applied(f, effect_n, failed, now),
        Outcome::NeverRan => never_ran(f, others, effect_n, now),
        // 4.3: cancellation settlement without a record.
        Outcome::Lost if cancelling => end(f, now, State::Cancelled, None),
        Outcome::Lost => retryable(f, others, effect_n, code.unwrap_or("lost"), now),
        Outcome::Retryable => retryable(f, others, effect_n, code.unwrap_or("retryable"), now),
        Outcome::Fatal => end(f, now, failed, Some(code.unwrap_or("fatal"))),
        Outcome::Success => match effect_n {
            Some(_) => unknown(f, effect_n, now),
            None if cancelling => end(f, now, State::Cancelled, None),
            None => {
                end(f, now, State::Succeeded, None);
                if let Some(a) = f.attempts.get(i) {
                    f.job.result.clone_from(&a.result);
                }
            }
        },
        Outcome::Proposal if cancelling => end(f, now, State::Cancelled, None),
        Outcome::Proposal => {
            f.effects.extend(proposed.into_iter().map(|p| Effect {
                n: p.n,
                payload_hash: p.payload_hash,
                receiver: p.receiver,
                keyed: p.keyed,
                ..Effect::default()
            }));
            awaiting(f, now);
        }
        Outcome::Unknown => unknown(f, effect_n, now),
    }
    Ok(())
}

/// 6.4: `never_ran` is due at once unless it is the fifth in a row or cancellation is
/// committed; an effect whose every attempt never ran is `approved` again.
fn never_ran(f: &mut Facts, others: &Others, effect_n: Option<i64>, now: Now) {
    let ran = f.attempts.iter().any(|a| a.effect_n == effect_n && a.ran());
    if let Some(e) = effect(f, effect_n) {
        e.state = if ran {
            EffectState::Dispatched
        } else {
            EffectState::Approved
        };
    }
    if f.job.state == State::Cancelling {
        end(f, now, State::Cancelled, None);
    } else if f.job.never_ran >= MAX_NEVER_RAN {
        end(f, now, State::Failed, Some("launch_failed"));
    } else {
        to_retry(f, others, effect_n, true, now);
    }
}

/// 6.4 and 7: retried below three counted attempts, an effect only with a keyed receiver.
fn retryable(f: &mut Facts, others: &Others, effect_n: Option<i64>, code: &str, now: Now) {
    let keyed = effect(f, effect_n).is_some_and(|e| e.keyed);
    if f.job.state == State::Cancelling {
        end(f, now, State::Cancelled, Some(code));
    } else if counted(f, effect_n) < MAX_ATTEMPTS && (effect_n.is_none() || keyed) {
        f.job.last_code = Some(code.into());
        to_retry(f, others, effect_n, false, now);
    } else {
        end(f, now, State::Failed, Some(code));
    }
}

fn fill<T: Clone>(column: &mut Option<T>, value: &Option<T>) {
    if column.is_none() {
        column.clone_from(value);
    }
}

/// Section 2: late evidence fills only what its own settled attempt lacks, a receipt only
/// of its effect. The job, its slot and its news do not move.
fn evidence(f: &mut Facts, report: &Report) {
    let strict = f.job.strict;
    let settled = |a: &&mut Attempt| a.n == report.attempt && a.outcome.is_some();
    let Some(a) = f.attempts.iter_mut().find(settled) else {
        return;
    };
    if let Some(exit) = &report.exit {
        fill(&mut a.exit_result, &exit.result);
        fill(&mut a.exit_code, &exit.code);
        fill(&mut a.exit_status, &exit.status);
    }
    if a.result.is_none() && !strict {
        a.result.clone_from(&report.result);
    }
    a.receipt = a
        .receipt
        .or(report.receipt.filter(|r| a.effect_n == Some(r.n)));
}

#[cfg(test)]
mod guard_proposals {
    use super::{Proposed, valid_proposal};

    #[test]
    fn a_proposal_has_numbered_effects_with_a_receiver_and_payload_hash() {
        let hash = "ab".repeat(32);
        let malformed = "z".repeat(64);
        let short = "ab".repeat(31);
        let row = |n, receiver: &str, payload_hash: &str| Proposed {
            n,
            receiver: receiver.into(),
            payload_hash: payload_hash.into(),
            keyed: true,
        };
        let mut wrong = Vec::new();
        for (case, rows, expected) in [
            ("empty", vec![], false),
            (
                "valid",
                vec![row(1, "file_task", &hash), row(2, "file_task", &hash)],
                true,
            ),
            (
                "gap",
                vec![row(1, "file_task", &hash), row(3, "file_task", &hash)],
                false,
            ),
            (
                "duplicate",
                vec![row(1, "file_task", &hash), row(1, "file_task", &hash)],
                false,
            ),
            ("no receiver", vec![row(1, "", &hash)], false),
            ("blank receiver", vec![row(1, " \t", &hash)], false),
            ("unconfigured receiver", vec![row(1, "other", &hash)], false),
            ("short hash", vec![row(1, "file_task", &short)], false),
            ("non-hex hash", vec![row(1, "file_task", &malformed)], false),
        ] {
            if valid_proposal(&rows) != expected {
                wrong.push(case);
            }
        }
        assert_eq!(
            wrong,
            Vec::<&str>::new(),
            "each proposed effect needs its number, a configured receiver and a hex payload hash"
        );
    }
}
