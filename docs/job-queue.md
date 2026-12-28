# The job queue: states, promises and interface

**Status: proposed. Nothing in this document is shipped.** The only change of this leaf is this file. Every statement about today's code names file, line and symbol as read in the worktree at `621622e6c6ec45aabd33fef166a2cb5d6f1856fb`. Everything else is a rule for the service to be built. Where a number, name or decision of the plan could not hold as written, the smallest change was made and is listed in the leaf's report.

Outside this design: the agent’s own jobs (`backend/agent_jobs.py:192`, `load()`) and requests to change the app. The queue stands beside them on the screen.

## 0 What the queue is, and the words used here

The queue is one service, `velody-queue`, written in Rust. It takes orders for background work, keeps them in a database of its own, runs each as a worker process of its own under the user's systemd, and tells the voice gateway how each one goes. The first kind of work is a podcast (`backend/workers/podcast.py`, 8.3). Work that is Python today stays Python and is run by the queue.

| Word | Meaning here |
|---|---|
| order | what the gateway sends with `POST /v1/jobs`: a kind, parameters, a title, a device |
| job | one row of the database: an order and everything that became of it |
| attempt | one try of a worker, with a number that is never reused; counts and limits are per phase (6.1) |
| work attempt | an attempt that does the job's work (for a podcast: write, speak, publish) |
| effect | something a job wants done outside itself, which needs his button first |
| effect attempt | the attempt that sends one effect to its receiver and brings back a receipt |
| receiver | the program that performs an effect; keyed when it applies a key once only |
| receipt | the receiver's answer `applied` or `not_applied`, written by the effect attempt |
| slot | the right to run one attempt on a resource: GPU 0, GPU 1, or one of two without GPU |
| waiting | a job in `queued` or `retry_wait` without an effect record |
| held | a `queued` job that may not start while a job of its match key or of a key in its `replaces` is `starting`, `running` or `cancelling` |
| news | durable state notices (9.4) |
| told | his gateway's acknowledgement that it told of a job's outcome, which it names; the only thing that marks an outcome as told |
| settle | the one procedure that ends an attempt: fence, confirm stopped, read the records, commit (4.5) |
| pill | one entry of the row of background work on the phone: `{id, t, s, p}` |
| strict, ordinary | the two archive rules of `backend/actions.py:2271-2283` (`file_task`): strict keeps the request and never the result |
| he, him, his | the user; the gateway speaks for him |
| the gateway | `backend/voice_gateway.py` with `backend/actions.py`, the only caller of the interface |

How the parts fit:

```mermaid
flowchart LR
  G[gateway] -->|orders, cancel, approve, resolve, told| Q[velody-queue :8123]
  Q -->|news stream, snapshot| G
  Q -->|systemd-run, systemctl| U[user systemd units velody-q-*]
  U -->|claim, result, receipt, exit.json| W[attempt folders]
  Q --> R[(queue.db)]
  Q -->|order.json| W
```

## 1 Admission

**Only work worth having when its turn comes enters the queue.** The list of kinds is fixed by the service; an order of any other kind is refused with 422 `invalid` (`kind`). Play and stop never enter: the gateway handles them at once, as it does today for `do == "again"` (`backend/actions.py:1370-1375`, in `check_archive`, which plays at once through `air`).

| Kind | Effect | Rule | GPUs | Worker |
|---|---|---|---|---|
| `podcast` | none | ordinary | `0` | Python, `backend/workers/podcast.py` |
| any later kind | as its definition says | strict when its definition says so or it reports `holds_his`; a kind not in this table is strict | from `0`, `1` | its own |

The gateway refuses before the queue is called what must not be written: an order or an `about` that holds a secret (the rule of `backend/memory.py:708`, `keep_task`, which keeps nothing when `is_secret(order)` is true). The queue refuses it too, with 422 `invalid` (`secret`), by applying the same patterns (`backend/memory.py:95-103`, `_SECRET_PATTERNS`) to the whole request text.

**The order.** `POST /v1/jobs` with header `Idempotency-Key` (1 to 128 characters from `A-Z a-z 0-9 . _ -`). Before sending, the gateway durably records the key and body for this spoken order; retries use that pair. Example:

```json
{"kind":"podcast","request":{"since":"2026-12-21","until":"2026-12-27","about":"gardening","label":"this week","asked":1798340400},
 "title":"Garden podcast","device":"demo-phone","gpu":0,"match_key":"podcast:demo-phone","replaces":[]}
```

`request` holds parameters only, never archive material (section 8). `title` is at most 16 characters, made by the gateway from the order alone (`backend/actions.py:327-350`, `_pill`). `device` only says where to tell; it is no permission. `gpu` must be one of the kind's GPUs, else 422 `invalid` (`gpu`). `match_key` names "the same thing": `podcast` has one per phone, `podcast:<device>`, so each phone gets its own episode. `replaces` lists the match keys whose waiting jobs this order makes pointless, and whose running jobs hold the new one back.

**Idempotency.** Store the key, SHA-256 of the canonical body and the accepted answer in `order_keys`. A missing or malformed key is 422 `invalid` (`key`). Same key and body: stored answer, 200, no write. Same key and different body: 409 `idempotency_conflict`, no job data. After the job and its keys are pruned (9.4), the key can make a new job.

**Match and replacement, in one `BEGIN IMMEDIATE` transaction.** Waiting means a job in `queued` or `retry_wait` without an effect record. A match has the same `kind` and the same `match_key`: an order of a strict kind never goes into a job of an ordinary one.

1. If a waiting match exists, **merge** into it: take over request, title, device, `gpu` and `replaces` of the later order, keep id and `seq`, increment `revision`, delete the old revision’s attempt rows (not the attempt high-water mark), reset `never_ran` and `age_deadline`, and make a `retry_wait` job due now. Commit news; sweep the old intermediates (9.4).
2. Otherwise create a new `queued` job, id `q-` plus 32 hex characters of 16 random bytes (SQLite’s `randomblob`), next admission `seq` (one above the highest stored), `revision=1`, age deadline in one hour, and news. Refuse a new job at the limit below.
3. Replacements affect every other waiting job with a listed key: set `replaced`, `replaced_by`, `ended_at=told_at=now`, clear `retry_at`, commit unspoken news and sweep its files. In the same transaction renew the accepted job’s `order_no` (6.2) and insert `order_keys` with the final answer. No new order or user retry is admitted before the first snapshot of this service start (9.4).

The answer is `{"id":"q-…","merged":false,"replaced":[]}`, with `merged` true when the order went into an existing job.

**What never changes.** A job that is past waiting, or that has an effect record, is not touched by a later order: that order is a new job. The new job is held while a job of one of its keys is `starting`, `running` or `cancelling`; a held job keeps its place and is started as soon as the other one is no longer in those states.

**One waiting job per match key.** A transaction that would put a job without an effect record into `retry_wait` (at restore: `queued`), while a waiting job with the same `match_key` has a higher `order_no`, ends it as `replaced` instead: `replaced_by` that job, `ended_at=told_at=now`, and outside restore unspoken news and files swept. Every matrix cell that gives `retry_wait` includes this rule.

**A full queue.** With 32 unfinished jobs (any of the seven active states) a new job is refused with 429 `queue_full`; a merge into a waiting job is still taken. The gateway says a refusal aloud (section 9).

## 2 Writers and fences

**Only the service writes the database.** Workers leave files in their attempt folder and never open `queue.db`. The gateway changes a job only through the calls of section 9.

**Every change of state is one transaction**, in this order:

1. `BEGIN IMMEDIATE`. Read the job row.
2. `UPDATE jobs SET …, version = version + 1 WHERE id = ? AND version = ? AND state = ?`, naming the state the event expects. Write the attempt, effect, slot and news rows in the same transaction.
3. If no row changed, roll back. Keep valid stale evidence as described below; it does not change the job, its slot or the current decision of an effect.
4. Commit before acting outside the database (launch, stop, kill, delete). The fence link of 4.2 precedes settlement; it only prevents a run.

Fence by job `version` and expected state, by current attempt number for attempt events, and by effect number for effect events. A current receipt must match both the attempt’s `effect_n` and the effect’s current `attempt_n`.

**Terminal states never change.** Besides the state named in every `UPDATE`, a trigger refuses any change of a terminal row's state: `CREATE TRIGGER jobs_terminal BEFORE UPDATE ON jobs WHEN OLD.state IN ('succeeded','failed','cancelled','declined','unanswered','expired','replaced','unknown') AND NEW.state <> OLD.state BEGIN SELECT RAISE(ABORT, 'terminal'); END`.

**Late evidence stays on its own attempt or effect.** In a separate transaction, fill missing exit fields, ordinary result and receipt evidence on the named attempt; never overwrite a committed outcome or his decision. Receipts must match the attempt’s recorded `effect_n`, even when a newer attempt is current. Inspect exposes this evidence (9.2). No job transition follows from stale evidence.

**Workers never approve, decline or resolve.** The service reads the fixed attempt records of section 4; a valid proposal creates proposed effect rows, never approval. Only the gateway acts for him.

The races, both orders:

| Race | First commit | Then | Result |
|---|---|---|---|
| cancel against completion | settle commits the ordinary work’s success | cancel returns 409 `terminal` | nothing is stopped |
| | cancel commits `cancelling` | settle reads the records (4.5) and uses M3; effects follow 7 | a late work result is kept on its attempt, not announced as success |
| approve against deadline | approval commits `queued` | the deadline no longer matches | only `queued × start` dispatches |
| | deadline commits `unanswered` | approval gets 409 `not_awaiting` | no approval or launch |
| stale exit or launch reply | the job already moved on | keep only the evidence for that attempt | no slot or job change; no stop |

A slot is freed only by the settle commit that ends the attempt holding it (4.5), never by a stop that was sent or a launch that was not confirmed. A news row is written in the same transaction as the state it tells of, so the stream never shows a state that was rolled back.

## 3 States and events: the matrix

**The fifteen states.** Active: `queued`, `starting`, `running`, `awaiting_user`, `retry_wait`, `cancelling`, `uncertain`. Terminal: `succeeded`, `failed`, `cancelled`, `declined`, `unanswered`, `expired`, `replaced`, `unknown`. Terminal states never change.

| State | What is true | Pill |
|---|---|---|
| `queued` | admitted, waiting for its turn; no process, no slot | `wait` |
| `starting` | the attempt row and its slot are committed; the unit is being launched or has just begun | `run` |
| `running` | the unit is launched; a worker runs or ran | `run` |
| `awaiting_user` | a proposal is on record and its lowest effect not yet decided is `proposed`; no process, no slot, no attempt clock; waits for his button or 20 minutes | `ask` |
| `retry_wait` | waiting for `retry_at` (6.1); no process or slot | `wait` |
| `cancelling` | cancellation committed; holds slot until settlement | `run` |
| `uncertain` | an effect or restore question is unresolved (7, 10); no attempt or slot | `ask` |
| `succeeded` | completed work; no effect remains open (7) | hidden |
| `failed` | ended by a fatal exit, the third attempt, a lost payload, or receipt or his `not_applied`; has a code | hidden |
| `cancelled` | ended by his cancel, with nothing left running and no effect unknown | hidden |
| `declined` | he pressed no; nothing was done from that effect on, an earlier one may be `applied`; **not a failure** | hidden |
| `unanswered` | 20 minutes passed and he pressed nothing; nothing was done from that effect on; **not a failure** | hidden |
| `expired` | an hour in the queue went by | hidden |
| `replaced` | a later order took its place; unspoken | hidden |
| `unknown` | `uncertain`, and he dismissed it or 7 days passed | hidden |

**The twenty-eight events, by who raises them.** The gateway raises, for him: `enqueue`, `merge`, `replace`, `user_retry`, `cancel`, `approve`, `decline`, `resolve_applied`, `resolve_not_applied`, `resolve_dismiss`, `told`. The scheduler raises: `start`, `retry_due`, `launch_ok`, `launch_unconfirmed`, `approval_deadline`, `age_deadline`, `uncertain_deadline`, `stop_overdue`, `stop_sent`. Recovery raises, from what the unit left: `never_ran`, `exit_ok`, `exit_proposal`, `exit_retryable`, `exit_fatal`, `attempt_lost`, `effect_unknown`, `stop_confirmed`. Workers raise nothing.

| Event | What happened |
|---|---|
| `enqueue` | an order whose `Idempotency-Key` names this job |
| `merge` | an order with a new key whose `match_key` is this job's |
| `replace` | an order whose `replaces` lists this job's match key |
| `user_retry` | `POST /v1/jobs/{id}/retry` |
| `cancel` | `POST /v1/jobs/{id}/cancel` |
| `approve` | `POST …/effects/{n}/approve` (7) |
| `decline` | `POST …/effects/{n}/decline` |
| `resolve_applied`, `resolve_not_applied`, `resolve_dismiss` | `POST …/resolve` with that answer |
| `told` | `POST …/told`: he was told of the job's terminal state, which the body names |
| `start` | the scheduler takes the first startable `queued` job |
| `retry_due` | `retry_at` has passed |
| `launch_ok` | `systemd-run` returned 0 within 20 s, or settlement observed a run `claim` (4.5) |
| `launch_unconfirmed` | `systemd-run` failed, gave no answer, or hit the 20 s limit; or its call was made by a process that is gone |
| `approval_deadline` | 20 minutes in `awaiting_user` |
| `age_deadline` | an hour since admission, merge or approval, while `queued` or `retry_wait`, before an attempt of the phase has counted (6.1) |
| `uncertain_deadline` | 7 days in `uncertain` |
| `stop_overdue` | committed cancellation still unconfirmed at the escalation time (6.1) |
| `stop_sent` | `systemctl --user stop` accepted for the owned unit of a `cancelling` job (4.5 step 5) |
| `never_ran` | the attempt's `claim` says `revoked` (4.2) and the unit is stopped: nothing ran |
| `exit_ok` | exit record `success`, `exited`, 0 and a valid result; for an effect attempt: receipt `applied` |
| `exit_proposal` | a work attempt of a kind with an effect exited 0 with a valid `proposal.json` |
| `exit_retryable` | exit 75, `oom-kill`, signal, timeout, unasked stop |
| `exit_fatal` | any other exit; for an effect attempt: receipt `not_applied` |
| `attempt_lost` | settlement fallback without an exit record or decisive receipt (4.3) |
| `effect_unknown` | effect settlement without decisive receipt and without another safe retry (7) |
| `stop_confirmed` | cancellation settlement fallback without an exit record or decisive receipt (4.3) |

**Reading the cells.** J, A, E, S and N denote job, attempt, effect, slot and news. Section 2 applies to every write. **Settle commit** means 4.5 step 4(e); use it for M3 outcomes in `starting`, `running` or `cancelling`, with the current-attempt and stopped guards of 4.5. A proposed end always uses section 7’s ending rule; set `ended_at` only for a terminal result, clear obsolete timers (retry, approval, uncertainty; `age_deadline` is cleared by the settle of an attempt that counts (6.1) and stays as it is after one that never ran; only `queued` and `retry_wait` read it), and commit news for the actual state. Record stale evidence only by section 2. “Sweep” means section 9.4.
For `merge` and `replace`, the cell describes this job only: regardless of this job’s state, the order still runs section 1’s admission transaction (merging into any waiting match, or creating a new job) with its writes and any sweep.

`exit_proposal` opens `awaiting_user`; `decline` ends `declined`, and silence ends `unanswered`. Neither is a failure or eligible for user retry.

**M1: raised by the gateway for him**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `queued` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `queued` | `merge` | no change | gateway | Admission (1). | If eligible: admission transaction (1). | Sweep if changed. |
| `queued` | `replace` | `replaced` if eligible; otherwise no change | gateway | Admission (1). | If eligible: admission transaction (1). | Sweep if changed. |
| `queued` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `queued` | `cancel` | `cancelled` or `uncertain` (7) | gateway | Current state and version. | J cancel_at, ending rule (7), N; on cancellation close unsent effects as cancelled. | Sweep. |
| `queued` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `queued` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `queued` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `queued` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `queued` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `queued` | `told` | rejected 409 `not_terminal` | gateway | Told (9.4). | none | none |
| `starting` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `starting` | `merge` | no change | gateway | Admission (1). | none | none |
| `starting` | `replace` | no change | gateway | Admission (1). | none | none |
| `starting` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `starting` | `cancel` | `cancelling` | gateway | Current state and version. | J state=cancelling, cancel_at, clear stop timestamps, N. | Cancellation handling (4.5 step 5). |
| `starting` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `starting` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `starting` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `starting` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `starting` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `starting` | `told` | rejected 409 `not_terminal` | gateway | Told (9.4). | none | none |
| `running` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `running` | `merge` | no change | gateway | Admission (1). | none | none |
| `running` | `replace` | no change | gateway | Admission (1). | none | none |
| `running` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `running` | `cancel` | `cancelling` | gateway | Current state and version. | J state=cancelling, cancel_at, clear stop timestamps, N. | Cancellation handling (4.5 step 5). |
| `running` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `running` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `running` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `running` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `running` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `running` | `told` | rejected 409 `not_terminal` | gateway | Told (9.4). | none | none |
| `awaiting_user` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `awaiting_user` | `merge` | no change | gateway | Admission (1). | none | none |
| `awaiting_user` | `replace` | no change | gateway | Admission (1). | none | none |
| `awaiting_user` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `awaiting_user` | `cancel` | `cancelled` or `uncertain` (7) | gateway | Current state and version. | J cancel_at, ending rule (7), N; on cancellation close unsent effects as cancelled. | Sweep. |
| `awaiting_user` | `approve` | `queued`; `failed` or `uncertain` on payload loss (7); otherwise no change or rejected | gateway | Approval response (7). | E approved_at, state=approved and receiver_key; J queued, fresh age, clear approval timer, N. On payload loss: ending rule (7), code payload_lost, N. | On approval wake scheduler; sweep on an ending. |
| `awaiting_user` | `decline` | `declined`; otherwise no change or rejected (9.3) | gateway | Decline response (9.3). | On acceptance: J declined, E declined for n, later proposals unanswered, N. | Sweep. |
| `awaiting_user` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `awaiting_user` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `awaiting_user` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `awaiting_user` | `told` | rejected 409 `not_terminal` | gateway | Told (9.4). | none | none |
| `retry_wait` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `retry_wait` | `merge` | no change | gateway | Admission (1). | If eligible: admission transaction (1). | Sweep if changed. |
| `retry_wait` | `replace` | `replaced` if eligible; otherwise no change | gateway | Admission (1). | If eligible: admission transaction (1). | Sweep if changed. |
| `retry_wait` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `retry_wait` | `cancel` | `cancelled` or `uncertain` (7) | gateway | Current state and version. | J cancel_at, ending rule (7), N; on cancellation close unsent effects as cancelled. | Sweep. |
| `retry_wait` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `retry_wait` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `retry_wait` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `retry_wait` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `retry_wait` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `retry_wait` | `told` | rejected 409 `not_terminal` | gateway | Told (9.4). | none | none |

**M1, part 2: raised by the gateway for him**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `cancelling` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `cancelling` | `merge` | no change | gateway | Admission (1). | none | none |
| `cancelling` | `replace` | no change | gateway | Admission (1). | none | none |
| `cancelling` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `cancelling` | `cancel` | no change | gateway | Cancel response (3, 9.3). | none | none |
| `cancelling` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `cancelling` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `cancelling` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `cancelling` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `cancelling` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `cancelling` | `told` | rejected 409 `not_terminal` | gateway | Told (9.4). | none | none |
| `uncertain` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `uncertain` | `merge` | no change | gateway | Admission (1). | none | none |
| `uncertain` | `replace` | no change | gateway | Admission (1). | none | none |
| `uncertain` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `uncertain` | `cancel` | rejected 409 `uncertain` | gateway | Cancel response (3, 9.3). | none | none |
| `uncertain` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `uncertain` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `uncertain` | `resolve_applied` | `succeeded`, `awaiting_user` or `cancelled` (7, 10); otherwise no change or rejected (7) | gateway | Resolve (7). | On acceptance: E applied and resolved (or restore answer on J), J next and deadline per 7 and 10, N. | Sweep. |
| `uncertain` | `resolve_not_applied` | `failed` under 7; otherwise no change or rejected (7) | gateway | Resolve (7). | On acceptance: E not_applied and resolved (or restore answer on J), J next and code per 7 and 10, N. | Sweep. |
| `uncertain` | `resolve_dismiss` | `unknown`; otherwise no change or rejected (7) | gateway | Resolve (7). | On acceptance: E resolved answer (or J for effect 0), J next per 7 and 10, N. | Sweep. |
| `uncertain` | `told` | rejected 409 `not_terminal` | gateway | Told (9.4). | none | none |
| `succeeded` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `succeeded` | `merge` | no change | gateway | Admission (1). | none | none |
| `succeeded` | `replace` | no change | gateway | Admission (1). | none | none |
| `succeeded` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `succeeded` | `cancel` | rejected 409 `terminal` | gateway | Cancel response (3, 9.3). | none | none |
| `succeeded` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `succeeded` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `succeeded` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `succeeded` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `succeeded` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `succeeded` | `told` | no state change or rejected (9.4) | gateway | Told (9.4). | On first acknowledgement: J told_at, N told, optional meta episode (9.4). | Sweep. |
| `failed` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `failed` | `merge` | no change | gateway | Admission (1). | none | none |
| `failed` | `replace` | no change | gateway | Admission (1). | none | none |
| `failed` | `user_retry` | no change to old job; new `queued` job or rejection (6.4) | gateway | User retry (6.4). | On acceptance: new J with unique retry_of, counters, N. | Wake scheduler. |
| `failed` | `cancel` | rejected 409 `terminal` | gateway | Cancel response (3, 9.3). | none | none |
| `failed` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `failed` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `failed` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `failed` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `failed` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `failed` | `told` | no state change or rejected (9.4) | gateway | Told (9.4). | On first acknowledgement: J told_at, N told, optional meta episode (9.4). | Sweep. |
| `cancelled` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `cancelled` | `merge` | no change | gateway | Admission (1). | none | none |
| `cancelled` | `replace` | no change | gateway | Admission (1). | none | none |
| `cancelled` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `cancelled` | `cancel` | rejected 409 `terminal` | gateway | Cancel response (3, 9.3). | none | none |
| `cancelled` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `cancelled` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `cancelled` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `cancelled` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `cancelled` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `cancelled` | `told` | no state change or rejected (9.4) | gateway | Told (9.4). | On first acknowledgement: J told_at, N told, optional meta episode (9.4). | Sweep. |

**M1, part 3: raised by the gateway for him**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `declined` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `declined` | `merge` | no change | gateway | Admission (1). | none | none |
| `declined` | `replace` | no change | gateway | Admission (1). | none | none |
| `declined` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `declined` | `cancel` | rejected 409 `terminal` | gateway | Cancel response (3, 9.3). | none | none |
| `declined` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `declined` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `declined` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `declined` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `declined` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `declined` | `told` | no state change or rejected (9.4) | gateway | Told (9.4). | On first acknowledgement: J told_at, N told, optional meta episode (9.4). | Sweep. |
| `unanswered` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `unanswered` | `merge` | no change | gateway | Admission (1). | none | none |
| `unanswered` | `replace` | no change | gateway | Admission (1). | none | none |
| `unanswered` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `unanswered` | `cancel` | rejected 409 `terminal` | gateway | Cancel response (3, 9.3). | none | none |
| `unanswered` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `unanswered` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `unanswered` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `unanswered` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `unanswered` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `unanswered` | `told` | no state change or rejected (9.4) | gateway | Told (9.4). | On first acknowledgement: J told_at, N told, optional meta episode (9.4). | Sweep. |
| `expired` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `expired` | `merge` | no change | gateway | Admission (1). | none | none |
| `expired` | `replace` | no change | gateway | Admission (1). | none | none |
| `expired` | `user_retry` | no change to old job; new `queued` job or rejection (6.4) | gateway | User retry (6.4). | On acceptance: new J with unique retry_of, counters, N. | Wake scheduler. |
| `expired` | `cancel` | rejected 409 `terminal` | gateway | Cancel response (3, 9.3). | none | none |
| `expired` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `expired` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `expired` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `expired` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `expired` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `expired` | `told` | no state change or rejected (9.4) | gateway | Told (9.4). | On first acknowledgement: J told_at, N told, optional meta episode (9.4). | Sweep. |
| `replaced` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `replaced` | `merge` | no change | gateway | Admission (1). | none | none |
| `replaced` | `replace` | no change | gateway | Admission (1). | none | none |
| `replaced` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `replaced` | `cancel` | rejected 409 `terminal` | gateway | Cancel response (3, 9.3). | none | none |
| `replaced` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `replaced` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `replaced` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `replaced` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `replaced` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `replaced` | `told` | no state change or rejected (9.4) | gateway | Told (9.4). | On first acknowledgement: J told_at, N told, optional meta episode (9.4). | Sweep. |
| `unknown` | `enqueue` | no change | gateway | Idempotency (1). | none | none |
| `unknown` | `merge` | no change | gateway | Admission (1). | none | none |
| `unknown` | `replace` | no change | gateway | Admission (1). | none | none |
| `unknown` | `user_retry` | rejected 409 `not_retryable` | gateway | User retry (6.4). | none | none |
| `unknown` | `cancel` | rejected 409 `terminal` | gateway | Cancel response (3, 9.3). | none | none |
| `unknown` | `approve` | no change or rejected (7) | gateway | Approval response (7). | none | none |
| `unknown` | `decline` | no change or rejected (9.3) | gateway | Decline response (9.3). | none | none |
| `unknown` | `resolve_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `unknown` | `resolve_not_applied` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `unknown` | `resolve_dismiss` | no change or rejected (7) | gateway | Resolve (7). | none | none |
| `unknown` | `told` | no state change or rejected (9.4) | gateway | Told (9.4). | On first acknowledgement: J told_at, N told, optional meta episode (9.4). | Sweep. |

**M2: raised by the scheduler**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `queued` | `start` | `starting` | scheduler | First eligible by 6.2; free resource (CPU for effects), not held, healthy, before age deadline, below phase limit, fresh stray check (4.4). | J starting and next current_attempt, A (4.1), S; dispatch the lowest approved effect or retry the current dispatched effect (7), recording E state, attempt_n and dispatched_at; N. | Finish dispatch (4.5 step 3). |
| `queued` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `queued` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `queued` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `queued` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `queued` | `age_deadline` | `expired` or `uncertain` (7) | scheduler | Age deadline reached. | J ending rule (7), N. | Sweep. |
| `queued` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `queued` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `queued` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `starting` | `start` | no change | scheduler | Event not applicable. | none | none |
| `starting` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `starting` | `launch_ok` | `running` | scheduler | Current unsettled attempt; accepted launch reply or observed run claim (4.5); otherwise section 2 evidence only. | J running, A launched_at (on reply) or A claim (on observation), N. | none |
| `starting` | `launch_unconfirmed` | no change | scheduler | Current unsettled attempt; otherwise no change. | none | Wake settlement (4.5). |
| `starting` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `starting` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `starting` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `starting` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `starting` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `running` | `start` | no change | scheduler | Event not applicable. | none | none |
| `running` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `running` | `launch_ok` | no change | scheduler | Current unsettled attempt; accepted launch reply; otherwise section 2 evidence only. | A launched_at if missing. | none |
| `running` | `launch_unconfirmed` | no change | scheduler | Current unsettled attempt; otherwise no change. | none | Wake settlement (4.5). |
| `running` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `running` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `running` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `running` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `running` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `awaiting_user` | `start` | no change | scheduler | Event not applicable. | none | none |
| `awaiting_user` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `awaiting_user` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `awaiting_user` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `awaiting_user` | `approval_deadline` | `unanswered` | scheduler | Approval deadline reached. | J unanswered, E proposed rows unanswered, N. | Sweep. |
| `awaiting_user` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `awaiting_user` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `awaiting_user` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `awaiting_user` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `retry_wait` | `start` | no change | scheduler | Event not applicable. | none | none |
| `retry_wait` | `retry_due` | `queued` | scheduler | Retry due and age has not elapsed. | J queued, clear retry_at, N. | Wake scheduler. |
| `retry_wait` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `retry_wait` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `retry_wait` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `retry_wait` | `age_deadline` | `expired` or `uncertain` (7) | scheduler | Age deadline reached. | J ending rule (7), N. | Sweep. |
| `retry_wait` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `retry_wait` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `retry_wait` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |

**M2, part 2: raised by the scheduler**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `cancelling` | `start` | no change | scheduler | Event not applicable. | none | none |
| `cancelling` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `cancelling` | `launch_ok` | no change | scheduler | Current unsettled attempt; accepted launch reply; otherwise section 2 evidence only. | A launched_at if missing. | none |
| `cancelling` | `launch_unconfirmed` | no change | scheduler | Current unsettled attempt; otherwise no change. | none | Wake settlement (4.5). |
| `cancelling` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `cancelling` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `cancelling` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `cancelling` | `stop_overdue` | no change | scheduler | Escalation due (6.1); owned unit still unconfirmed. | J stop_escalated_at. | Escalate by 6.1 and 4.5. |
| `cancelling` | `stop_sent` | no change | scheduler | A stop was accepted for the owned unit (4.5 step 5). | J stop_sent_at if missing; a repeat writes nothing. | none |
| `uncertain` | `start` | no change | scheduler | Event not applicable. | none | none |
| `uncertain` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `uncertain` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `uncertain` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `uncertain` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `uncertain` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `uncertain` | `uncertain_deadline` | `unknown` | scheduler | Uncertainty deadline reached. | J unknown, N. | Sweep. |
| `uncertain` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `uncertain` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `succeeded` | `start` | no change | scheduler | Event not applicable. | none | none |
| `succeeded` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `succeeded` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `succeeded` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `succeeded` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `succeeded` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `succeeded` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `succeeded` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `succeeded` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `failed` | `start` | no change | scheduler | Event not applicable. | none | none |
| `failed` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `failed` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `failed` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `failed` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `failed` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `failed` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `failed` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `failed` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `cancelled` | `start` | no change | scheduler | Event not applicable. | none | none |
| `cancelled` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `cancelled` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `cancelled` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `cancelled` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `cancelled` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `cancelled` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `cancelled` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `cancelled` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |

**M2, part 3: raised by the scheduler**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `declined` | `start` | no change | scheduler | Event not applicable. | none | none |
| `declined` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `declined` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `declined` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `declined` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `declined` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `declined` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `declined` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `declined` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `unanswered` | `start` | no change | scheduler | Event not applicable. | none | none |
| `unanswered` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `unanswered` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `unanswered` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `unanswered` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `unanswered` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `unanswered` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `unanswered` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `unanswered` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `expired` | `start` | no change | scheduler | Event not applicable. | none | none |
| `expired` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `expired` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `expired` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `expired` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `expired` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `expired` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `expired` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `expired` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `replaced` | `start` | no change | scheduler | Event not applicable. | none | none |
| `replaced` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `replaced` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `replaced` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `replaced` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `replaced` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `replaced` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `replaced` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `replaced` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |
| `unknown` | `start` | no change | scheduler | Event not applicable. | none | none |
| `unknown` | `retry_due` | no change | scheduler | Event not applicable. | none | none |
| `unknown` | `launch_ok` | no change | scheduler | Late answer. | Section 2 evidence only. | none |
| `unknown` | `launch_unconfirmed` | no change | scheduler | Event not applicable. | none | none |
| `unknown` | `approval_deadline` | no change | scheduler | Event not applicable. | none | none |
| `unknown` | `age_deadline` | no change | scheduler | Event not applicable. | none | none |
| `unknown` | `uncertain_deadline` | no change | scheduler | Event not applicable. | none | none |
| `unknown` | `stop_overdue` | no change | scheduler | Event not applicable. | none | none |
| `unknown` | `stop_sent` | no change | scheduler | Event not applicable. | none | none |

**M3: raised by recovery from the unit's records**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `queued` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `queued` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `queued` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `queued` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `queued` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `queued` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `queued` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `queued` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `starting` | `never_ran` | `retry_wait`, `failed` or `uncertain` (6.4, 7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; update never_ran and E by 6.1 and 7. | Sweep and wake scheduler. |
| `starting` | `exit_ok` | `succeeded` for work; effect: `awaiting_user` or `succeeded` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; ordinary work result on A (also J if succeeded); effect by applied rule (7). | Sweep and wake scheduler. |
| `starting` | `exit_proposal` | `awaiting_user` | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; proposed E rows (7), new approval deadline. | Sweep and wake scheduler. |
| `starting` | `exit_retryable` | `retry_wait`, `failed` or `uncertain` (6.4, 7) | recovery | Settlement guard (4.5); effects retry only by 7; otherwise section 2 evidence only. | Settle commit; code and any retry_at by 6.1, 6.4 and 7. | Sweep and wake scheduler. |
| `starting` | `exit_fatal` | `failed` or `uncertain` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; code and receipt by 4.3 and 7. | Sweep and wake scheduler. |
| `starting` | `attempt_lost` | `retry_wait`, `failed` or `uncertain` (6.4, 7) | recovery | Settlement guard (4.5); effects retry only by 7; otherwise section 2 evidence only. | Settle commit; code and any retry_at by 6.1, 6.4 and 7. | Sweep and wake scheduler. |
| `starting` | `effect_unknown` | `uncertain` | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; question and deadline (7). | Sweep and wake scheduler. |
| `starting` | `stop_confirmed` | no change | recovery | Event not applicable. | none | none |
| `running` | `never_ran` | `retry_wait`, `failed` or `uncertain` (6.4, 7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; update never_ran and E by 6.1 and 7. | Sweep and wake scheduler. |
| `running` | `exit_ok` | `succeeded` for work; effect: `awaiting_user` or `succeeded` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; ordinary work result on A (also J if succeeded); effect by applied rule (7). | Sweep and wake scheduler. |
| `running` | `exit_proposal` | `awaiting_user` | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; proposed E rows (7), new approval deadline. | Sweep and wake scheduler. |
| `running` | `exit_retryable` | `retry_wait`, `failed` or `uncertain` (6.4, 7) | recovery | Settlement guard (4.5); effects retry only by 7; otherwise section 2 evidence only. | Settle commit; code and any retry_at by 6.1, 6.4 and 7. | Sweep and wake scheduler. |
| `running` | `exit_fatal` | `failed` or `uncertain` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; code and receipt by 4.3 and 7. | Sweep and wake scheduler. |
| `running` | `attempt_lost` | `retry_wait`, `failed` or `uncertain` (6.4, 7) | recovery | Settlement guard (4.5); effects retry only by 7; otherwise section 2 evidence only. | Settle commit; code and any retry_at by 6.1, 6.4 and 7. | Sweep and wake scheduler. |
| `running` | `effect_unknown` | `uncertain` | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; question and deadline (7). | Sweep and wake scheduler. |
| `running` | `stop_confirmed` | no change | recovery | Event not applicable. | none | none |
| `awaiting_user` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `awaiting_user` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `awaiting_user` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `awaiting_user` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `awaiting_user` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `awaiting_user` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |

**M3, part 2: raised by recovery from the unit's records**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `awaiting_user` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `awaiting_user` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `retry_wait` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `retry_wait` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `retry_wait` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `retry_wait` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `retry_wait` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `retry_wait` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `retry_wait` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `retry_wait` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `cancelling` | `never_ran` | `cancelled` or `uncertain` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; update never_ran and E by 6.1 and 7. | Sweep and wake scheduler. |
| `cancelling` | `exit_ok` | `cancelled` for work; effect: `cancelled` or `succeeded` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; ordinary work result on A (also J if succeeded); effect by applied rule (7). | Sweep and wake scheduler. |
| `cancelling` | `exit_proposal` | `cancelled` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; do not open proposals. | Sweep and wake scheduler. |
| `cancelling` | `exit_retryable` | `cancelled` or `uncertain` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; code and ending rule (7). | Sweep and wake scheduler. |
| `cancelling` | `exit_fatal` | `cancelled` or `uncertain` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; code and receipt by 4.3 and 7. | Sweep and wake scheduler. |
| `cancelling` | `attempt_lost` | no change | recovery | Event not applicable; 4.5 uses stop_confirmed. | none | none |
| `cancelling` | `effect_unknown` | `uncertain` | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; question and deadline (7). | Sweep and wake scheduler. |
| `cancelling` | `stop_confirmed` | `cancelled` or `uncertain` (7) | recovery | Settlement guard (4.5); otherwise section 2 evidence only. | Settle commit; outcome lost. | Sweep and wake scheduler. |
| `uncertain` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `uncertain` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `uncertain` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `uncertain` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `uncertain` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `uncertain` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `uncertain` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `uncertain` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `succeeded` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `succeeded` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `succeeded` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `succeeded` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |

**M3, part 3: raised by recovery from the unit's records**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `succeeded` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `succeeded` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `succeeded` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `succeeded` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `failed` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `failed` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `failed` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `failed` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `failed` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `failed` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `failed` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `failed` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `cancelled` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `cancelled` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `cancelled` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `cancelled` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `cancelled` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `cancelled` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `cancelled` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `cancelled` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `declined` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `declined` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `declined` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `declined` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `declined` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `declined` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `declined` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `declined` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unanswered` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unanswered` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |

**M3, part 4: raised by recovery from the unit's records**

| State | Event | Next | Raised by | Guard | First durable write (one transaction, `BEGIN IMMEDIATE`) | Outside action, after that commit |
|---|---|---|---|---|---|---|
| `unanswered` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unanswered` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unanswered` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unanswered` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unanswered` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unanswered` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `expired` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `expired` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `expired` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `expired` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `expired` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `expired` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `expired` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `expired` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `replaced` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `replaced` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `replaced` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `replaced` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `replaced` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `replaced` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `replaced` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `replaced` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unknown` | `never_ran` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unknown` | `exit_ok` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unknown` | `exit_proposal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unknown` | `exit_retryable` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unknown` | `exit_fatal` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unknown` | `attempt_lost` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unknown` | `effect_unknown` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |
| `unknown` | `stop_confirmed` | no change | recovery | Not a current unsettled attempt. | Section 2 evidence only. | none |


## 4 Dispatch, exit record and recovery

### 4.1 One attempt, step by step

1. Only `queued × start` commits an attempt and slot. Use `n=current_attempt+1` and store this boot on the attempt. Neither merge nor settlement lowers that high-water mark. The attempt keeps its unit’s name, `<prefix>-<job>-a<n>`; the prefix is `velody-q` (9.1).
2. Prepare `work/<job>/a<n>/` (0700), `order.json` (0600: job, attempt, kind, strict, request, title, revision, GPU, the folders for payload, result and episodes, and for an effect its number, stored key, payload path and hash), and the job folder’s `revoked` marker. Fsync files and directories including newly linked parent entries. Prepare strict `TMPDIR` as in 8.1.
3. Durably create `launching` (fsync file and directory), then call once: `systemd-run --user --collect --quiet --unit velody-q-<job>-a<n> --working-directory <attempt folder> -p UMask=0077 -p RuntimeMaxSec=1800 -p TimeoutStopSec=10 -p KillMode=control-group -p StandardOutput=null -p StandardError=null -p MemoryMax=12G -p MemorySwapMax=0 -p LimitCORE=0 -p "ExecStartPre=<queue binary> claim <attempt folder>" -p "ExecStopPost=<queue binary> exit-record <attempt folder>" --setenv=TMPDIR=<attempt tmp> --setenv=PATH=<user path> --setenv=XDG_RUNTIME_DIR=<runtime dir> <python> <worker> <attempt folder>`. Add both GPU variables of 6.3 for GPU work. Use the 20 s limit of 6.1.
4. Report `launch_ok` or wake settlement (`launch_unconfirmed`). A late answer never sends a stop.

**A number is launched at most once.** A durable mark means the call may have been made; never call again for that number. Without the mark, only recovery step 3 finishes a committed dispatch. Serialize mark creation and fencing per attempt; do not hold that lock while waiting for systemd.

`velody-job-*` is the agent's (`backend/agent_jobs.py:95`, `Job.unit`; `backend/agent_jobs.py:146-156`, `_find_strays`, which stops every `velody-job-*` unit it does not know). The queue's units are `velody-q-*`; neither pattern matches the other's units.

### 4.2 Claim and exit record

- `ExecStartPre` writes and fsyncs a candidate holding `$INVOCATION_ID`, then hard-links it to `claim` and fsyncs the directory before allowing the command to run. An existing claim makes it fail closed.
- `ExecStopPost` writes `exit.json` (`result`, `code`, `status` from `SERVICE_RESULT`, `EXIT_CODE`, `EXIT_STATUS`) only if its own `$INVOCATION_ID` matches `claim` and the record does not exist. Write `.part`, fsync, publish without replacement, fsync directory. Use the same publication discipline for result, proposal and receipt records. After it the helper sends the datagram `exit` to the socket of 4.6, which only wakes the service: without the socket the next pass finds the record. A record not written within `TimeoutStopSec` is a missing record; before an attempt that ran is settled without one, both filesystems are probed (4.6).
- **Fence:** link the job folder’s `revoked` to `claim`, without replacement, and fsync the directory. `revoked` proves `never_ran`; a late run cannot execute or write an exit record. Other link errors are not a claim or stop confirmation.

Prior throwaway probes (systemd 259, `qqprobe-*`, 2026-12-27): one invocation id across all three commands, another on the next invocation, no command or new exit record on a revoked or duplicate claim, and exit 1 on reusing an in-use unit name.

### 4.3 What the exit record means

| `result` | `code` | `status` | Meaning | Event |
|---|---|---|---|---|
| `success` | `exited` | `0` | done, when the result is valid | `exit_ok`, or `exit_proposal` for a kind with an effect; without a valid result `exit_fatal` (`no_result`) |
| any | `exited` | `75` | the worker says: try later | `exit_retryable` |
| `oom-kill` | any | any | the unit's memory limit was hit | `exit_retryable` |
| `signal` | `killed` | name | killed by a signal nobody here sent | `exit_retryable` |
| `core-dump` | any | any | crashed; no file is left (`LimitCORE=0`); `dumped` and the signal’s name, or nothing when `ExecStartPre` crashed | `exit_retryable` |
| `timeout` | `killed` | `TERM` or `KILL` | `RuntimeMaxSec` passed | `exit_retryable` |
| `success` | `killed` | `TERM`, `HUP`, `INT`, `PIPE` or `KILL` | ended by a stop or one of systemd’s clean signals that this service did not send | `exit_retryable` (unasked stop) |
| `exit-code` | `exited` | any other number | the worker failed | `exit_fatal` |
| no usable exit record | none | none | after settlement reads all records, and no valid receipt | `attempt_lost` (retryable) or `stop_confirmed` if cancelling |

Measured 2026-12-27 on this machine (systemd 259), with transient user units under a throwaway prefix: exit 7 gave `exit-code`/`exited`/`7`; `systemctl stop` gave `success`/`killed`/`TERM`; `RuntimeMaxSec=2` gave `timeout`/`killed`/`TERM`; a unit whose command ignored `TERM` gave `timeout`/`killed`/`KILL` after `TimeoutStopSec`; a unit under `MemoryMax` gave `oom-kill`. `status` is the signal's name, not its number. The plan's measurement of 2026-12-26 stands beside these: a child killed for memory under a parent that exits 0 gives `oom-kill`/`exited`/0, which is why exit 0 alone is never success.

Work success requires `success`, `exited`, 0 and a valid result or proposal. A result alone stays on the attempt, not as proof of work success. An effect receipt answers whether the effect applied: use section 7 even if the exit is missing or reports a stop. Preserve both records.

### 4.4 Stopped, gone, lost

- **Ours** is a unit with the attempt’s full name and its folder as `WorkingDirectory`. A loaded unit of that name with another folder is somebody else’s: it is never stopped or killed, it counts as absent for the attempt, and the log says so.
- **Stopped:** a successful query reports inactive, failed or not found, with no living children in the unit’s cgroup. Absence requires a closed claim. No answer is neither stopped nor absent. Prior probe: an absent unit gave `inactive`, exit 4 from `is-active`, and `LoadState=not-found` from `show`.
- **Reboot:** compare the attempt’s stored `boot_id` with `/proc/sys/kernel/random/boot_id`. A change proves that unit and its children stopped, not what they left. `meta.boot_id` records the current boot; do not rewrite the attempt’s id.
- **Strays:** before `queued × start` and every 5 min, list units. Ownership requires the exact queue unit name and `WorkingDirectory` matching its `work/<job>/a<n>` under this queue’s root. A unit without a matching current unsettled attempt is a stray. Commit an immediate cleanup time limit keyed by unit and invocation before stopping it. Ask for that identity again right before every stop and every kill, and send nothing when folder or invocation is another. The limit is one stop period (6.1): stop at once, kill when it has passed and again every period, a stop before every kill, also after a restart. The late unit of an attempt that was fenced before it ran is only waited for until the limit has passed: its claim is closed, it runs nothing and ends by itself. Until confirmed stopped a stray blocks the GPU of its attempt, both CPU slots when that was an effect or work without a GPU, and every resource when it has no attempt row; a failed listing blocks starts. Leave other units alone, including agents and test queues (9.1).

### 4.5 Recovery: one settle procedure

Run on start, on launch/exit/cancel notifications, and every 5 s. Use section 2’s fences.

1. On start take the lock, set pragmas and check schema and `quick_check` (10, 4.6).
2. Read the boot id (4.4).
3. **Finish committed dispatch:** only a `starting` attempt with no claim and no launch mark, from this boot and not already being prepared, is eligible for 4.1 steps 2–4. Recheck state before creating the mark. Do not resume cancelled dispatch or dispatch from an earlier boot.
4. **Settle** every attempt without an outcome in `starting`, `running` or `cancelling`, on restart and reboot alike:
   a. With no `claim`, leave it alone while this process’s launch call is less than 20 s old or step 3 owns it. Otherwise create the attempt folder and `revoked` if missing, then fence (4.2).
   An attempt whose claim stands in the database has run: it is never fenced and never `never_ran`, also when its folder is gone (then it is `lost`).
   b. If the run won the claim, raise `launch_ok` (M2: commit `running`, `A.claim`, and `N`) if still `starting`, or retain `cancelling`. This observation never sends a stop. An existing run claim is equivalent evidence.
   c. Confirm the unit and its children stopped (4.4), always after a: a unit found absent before the fence may still begin. Without confirmation, retain the slot and return.
   d. Read `exit.json`, `result.json`, `receipt.json`, plus any `failure.json` code or `proposal.json`. A revoked claim gives `never_ran`; otherwise classify by 4.3 and 7. `attempt_lost` and `stop_confirmed` are fallbacks when no decisive record is found. A read error is not a missing file.
   e. Commit A outcome, claim, exit fields, receipt and ordinary result, E changes, next J state and N, freeing its S in one transaction (M3). Update the consecutive `never_ran` count (6.1). Delete settled strict `tmp/` and wake the scheduler after commit.
5. **Stop:** only a committed cancellation or time limit authorizes a stop. For `cancelling`, prefer settlement when stopped; otherwise send `systemctl --user --no-block stop` to the owned loaded unit, by its full name, and record `stop_sent_at` when it returns 0: that says the stop is queued, no more (a plain `stop` returns only when the unit has stopped, so no escalation could follow). Retry if the unit appears later; escalate by `stop_overdue` (6.1). No send proves death. Runtime timeout is systemd’s.
6. Run deadlines and `retry_due` before selecting startable jobs. Sweep at the stated intervals. After restore, wait for snapshot reconciliation before advancing jobs or publishing news.

### 4.6 Full disk or a corrupt database: up, degraded, advancing nothing

| Failure | How it is seen | What the service does | Health | Operator step |
|---|---|---|---|---|
| disk full | `SQLITE_FULL`, write `SQLITE_IOERR` or `ENOSPC` on claim, exit, artifact or other queue file | freeze admissions, scheduling, stops and deletion; existing units continue. Helpers and workers report ENOSPC by a fixed `disk_full` datagram to a service-owned socket under its runtime folder; also probe persistent and runtime filesystems on recovery, including after a missing exit record. Recheck writes every 60 s, then recover by 4.5 | 503 `degraded`, reason `disk_full` | free space on the affected filesystem; oldest backups may go |
| corrupt database | `quick_check` not `ok`, `SQLITE_CORRUPT`, a table of section 10 missing, or a value of our own that cannot be read (a state, a number of `meta`, JSON): never guessed | freeze without modifying the database; no automatic resume | 503 `degraded`, reason `database_corrupt` | section 10, Restore and going back |

It never exits for these reasons, also not at the start, when the files beside the database cannot be made for want of space or the socket cannot be laid: there is no exit and restart loop. A database it may not open at all (rights, a folder in its place) is a fault of the installation: exit 2. The reason is logged once a minute. While degraded every other call answers 503 `degraded`, and every news stream is closed with a last `: bye` line and none is opened (9.4). The gateway, getting no good answer for 10 s, clears the queue pills and keeps the others (section 9).

## 5 The crash table

Recover from committed state and surviving records. Each row names the evidence, the actor and what keeps a second recovery safe.

| # | Point | Found afterwards | Who recovers | Action | Recovery run again |
|---|---|---|---|---|---|
| 1 | before the admission commit | no job row, no `order_keys` row; the gateway has no answer | the gateway | sends the order again with the same `Idempotency-Key` | the order is admitted once, as at entry 2 |
| 2 | after the admission commit, before the reply | job row `queued`, `order_keys` row with the answer | the gateway | sends again with the same key and body; the service answers the stored answer | the same answer, nothing written |
| 3 | after the reply (of an admission or of a merge) | nothing left to do | nobody | none | none |
| 4 | before the merge commit | the old job as it was; the new order is nowhere | the gateway | sends the order again | merged then, once |
| 5 | after merge commit, before old intermediates go | new revision and prior attempt high-water | service | sweep by revision (9.4) | removed files stay removed; new revision ignores them |
| 6 | before the dispatch commit (`starting`) | job still `queued`; no attempt row, no slot | the service | picks the job again in sequence | one attempt row, one slot |
| 7 | after dispatch commit, before folder write | `starting`, slot held, no folder or mark | service | recovery steps 3–4 (4.5) | no second call; cancelled or older boot goes to settlement |
| 8 | after folder write, before launch mark | folder present, no claim or mark | service | recovery steps 3–4 (4.5) | only the committed dispatch can get a mark |
| 9 | after launch mark, during launch call | mark stands, unit may arrive late | service | settle (4.5); a run claim alone sends no stop | never call again for this number |
| 10 | after launch returned 0, before running commit | mark, possibly claim or exit record | service | `launch_ok` if current reply survives; otherwise settle (4.5) | version and attempt fences |
| 11 | before unit claim | no claim; launch may still be in flight | service | settle step 4(a) (4.5) | waits for own launch grace; fence closes the race |
| 12 | after unit claim | invocation id in claim | service | settle steps 4(b–e) (4.5) | no stop from claim observation |
| 13 | before an intermediate (`script-<revision>.json`, the audio parts) is written | nothing reusable | the service | the attempt ends by its own exit record; a retry recomputes | recomputes once |
| 14 | after the intermediate is written and `fsync`ed | the file, with the revision it belongs to | the worker of a retry | skips the step when the file of its revision is there | the same file is reused, not made twice |
| 15 | before the artifact's `fsync` (`.part.m4a` written) | a partial file | the worker of a retry | encodes again over `.part.m4a`; it never renames a `.part.m4a` it finds | one `.m4a` in the end |
| 16 | after the artifact's `fsync`, before the rename | a complete `.part.m4a`, indistinguishable from entry 15's | the worker of a retry | encodes again over it, under the same episode name `velody-pod-<32 hex of SHA-256(job id, revision)>` (`backend/podcast_media.py:15`, `_ID`, fixes the shape) | only a finished `.m4a` is trusted, so never a second episode and never a corrupt one |
| 17 | after the rename, before the folder's `fsync` | after a process crash the `.m4a` is there; after a power loss it may not be | the worker of a retry | finds it and skips speaking, or makes it again under the same name | one file of that name |
| 18 | after the folder's `fsync` | the `.m4a` is durable | the worker of a retry | skips speaking | the same |
| 19 | before `result.json` is written | no result; the worker still runs or ended without one | the service | an exit 0 without a result is `exit_fatal` (`no_result`); any other exit by its class | fenced |
| 20 | after `result.json`, before the exit record | result there, no `exit.json`, unit `running` or `deactivating` | nobody | waits for the exit record | nothing to repeat |
| 21 | before the receiver’s receipt | no receipt; unit may still run | service | settle by 4.5 and 7 | retries use only the stored key |
| 22 | after the receipt | attempt has `receipt.json` | service | settle by 4.5 and 7, even without an exit record | outcome commits once |
| 23 | before the exit record | unit may still be deactivating | service | settle (4.5) | no slot released before stop proof |
| 24 | after the exit record | record survives; no attempt outcome | service | settle (4.5) | outcome commits once |
| 25 | before terminal commit with news | stopped attempt, records intact or absent | service | settle (4.5) | no outcome or news until commit |
| 26 | after the terminal commit with news | job terminal, `N` row there | nobody | none | none |
| 27 | before news is sent on the stream | committed news, cursor behind | gateway | reconnect by 9.4 | snapshot retains untold outcomes |
| 28 | after send, before gateway receipt | its durable cursor is behind | gateway | reconnect by 9.4 | duplicate delivery is allowed |
| 29 | after gateway receipt, before speech | `told_at` null | gateway | recover from snapshot (9.4) | cursor never acknowledges speech |
| 30 | after speech, before told | `told_at` null | the gateway | the snapshot holds it; it is spoken again | a repeat is accepted (at least once); no second episode, the same id is played |
| 31 | before gateway `state.json` write | episode published, job untold | gateway | recover via snapshot (9.4), then save and tell by 8.3 | one saved episode, no re-encode |

**The crash table, continued**

| # | Point | Found afterwards | Who recovers | Action | Recovery run again |
|---|---|---|---|---|---|
| 32 | after `state.json`, before playing | saved episode, job untold | gateway | reconcile saved id (9.4) and finish by 8.3 | expiry and newness still apply |
| 33 | before the gateway's archive write (a kind filed later; a podcast is never filed: `file_task` is called from `follow` only, `backend/actions.py:2252,2267`) | no task row in `memory.db` | the gateway | writes it when it files the job; nothing is filed for a podcast | the queue never opens `memory.db` |
| 34 | after the gateway's archive write | the task row in `memory.db` | the gateway | nothing: `keep_task` upserts (`backend/memory.py:712-714`, `ON CONFLICT(job) DO UPDATE`) | the same; the gateway's write is its own |
| 35 | before told reaches the service | `told_at` null | the gateway | the snapshot holds the job; it sends told again | told is idempotent |
| 36 | after told commit, before strict cleanup | `told_at` and any episode name committed; files may remain | service | sweep (9.4) | no write on repeated told |
| 37 | before cancel commit | job unchanged | gateway | retry cancel | section 9.3 |
| 38 | after cancel commit, before `systemctl stop` | `cancelling`; send not recorded | service | stop handling (4.5 step 5) | same owned attempt only |
| 39 | after stop was sent, before confirmation | `cancelling`; slot held | service | settle and stop handling (4.5), also after reboot | no stop proof from send; records not skipped |
| 40 | before settle commit (`cancelling`) | stopped; evidence not yet committed | service | settle (4.5, M3, 7) | late result stays on its attempt |
| 41 | after confirm commit | outcome and next state committed; slot free | service | sweep (9.4) | no second settlement |
| 42 | before the `retry_wait` commit | exit record there; job `running` or `starting` | the service | classifies again: `retry_wait` | the attempt row was committed at the attempt's start, so a restart never resets the count |
| 43 | after the `retry_wait` commit, before the timer fires | `retry_at` stored in UTC | the service | fires `retry_due` when due, after any restart or reboot | the stored time decides, not memory |
| 44 | after timer fired, before next dispatch | due `retry_wait` or committed `queued`; no new attempt | service | M2 `retry_due` if due, then `queued × start` | one dispatch commit per number |
| 45 | before the user retry's commit | job `failed` or `expired`; no new job | the gateway | sends `retry` again | once, through the unique `retry_of` |
| 46 | after the user retry's commit, before the reply | new job with `retry_of` | the gateway | sends `retry` again; the service answers the job that has `retry_of` | never two jobs |
| 47 | before the approval commit | job `awaiting_user`; effect `proposed` | the gateway | sends the press again | once |
| 48 | after approval commit, before effect dispatch | `approved`, hash and key stored, `queued`, no attempt or slot | service | wake or recover in scheduler; M2 `queued × start` when eligible | approval repeat writes nothing (7); entries 6–12 cover start |
| 49 | before receiver gets request | committed dispatch and possibly a claim | service | recovery and settle (4.5) | no second call for the number |
| 50 | after receiver gets request, before receipt | send may have happened; no receipt | service | settle by 4.5 and 7 | only safe keyed retries use the stored key |
| 51 | after receipt | `receipt.json` | service | settle (4.5, 7) | durable receipt and fenced outcome |
| 52 | before cleanup | expired result, closed payload, ended work or settled strict tmp still present | service | sweep (9.4) | idempotent deletion from durable evidence |
| 53 | after cleanup | due files gone | service | sweep (9.4) | no recreation |
| 54 | before pruning | rows still present | service | prune (9.4) | gap and deletes commit together |
| 55 | after pruning | rows gone | nobody | none | none |
| 56 | before backup publication | only a `.part` file for the new copy | service | discard it and retry (10) | earlier backup still usable |
| 57 | after backup publication | `.db` file under its final name | service | count it when pruning (10) | no re-copy of a committed backup |
| 58 | before migration commit | old `user_version`, no committed schema changes | service | run migration by 10 | transactional version and schema |
| 59 | after the migration commit | `user_version` new | nobody | none | none |
| 60 | after fence, before confirmation | revoked claim; unit not yet confirmed stopped | service | settle step 4(c–e) (4.5) | link stands; no slot freed on silence |
| 61 | after stopped check, before `never_ran` commit | revoked claim and stopped evidence; slot held | service | settle (4.5, M3, 7) | one outcome and one release |
| 62 | before the job folder of an ended job is deleted | job terminal; `work/<job>/` still there | the service | the sweep deletes it | repeated at every sweep until it is gone |
| 63 | after the job folder was deleted | job terminal; no folder; the attempt rows keep their outcomes | nobody | none | none |
| 64 | before restore moves files aside | original files or restore marker | operator | resume restore (10) | lock and stop proof required |
| 65 | after move aside, before marked part is published | marker; absent database or `queue.db.part` | operator | resume marking and publication (10) | never open an unmarked backup as `queue.db` |
| 66 | after restore rename, before first snapshot | marked DB, no old news; pending reconciliation | operator, gateway | finish startup (10) and handshake (9.4) | persisted floors and snapshot protect cursor and episode |
| 67 | before episode unlink | file and retention evidence (8.3) | service | recheck 8.3 in sweep | always recheck protected name and grace |
| 68 | after episode unlink | file absent | service | sweep (8.3) | nothing to unlink twice |
| 69 | before snapshot handshake commit | durable gateway cursor, order high-water and episode; no new service floors committed | gateway | reconnect and present saved state (9.4) | no admission before first committed handshake |
| 70 | after snapshot commit, before reply | counters and episode protection committed; gateway still has prior cursor | gateway | reconnect by 9.4 | counters cannot fall; equal name does not reset grace |
| 71 | after attempt settle commit, before strict tmp unlink | settled attempt; tmpfs `tmp/` remains | service | sweep (9.4) | per-attempt cleanup cannot delete the next attempt’s `tmp/` |
| 72 | before stray stop | owned invocation and committed time limit | service | recheck ownership and act by 4.4 | never stop a different invocation |
| 73 | after stray stop request | prior limit, unit active or gone | service | recheck by 4.4 | block resource until stopped, not merely requested |

Entries 1–18 cover admission through artifact publication; 19–36 results, receipts, news and gateway writes; 37–51 cancellation, retries and effects; 52–63 cleanup, maintenance and fencing; 64–73 restore, reconciliation and cleanup.

## 6 Limits, times and order

### 6.1 The numbers

| Limit | Value | Where it lives | Rule across restart, reboot and clock jump |
|---|---|---|---|
| Slots | one on GPU 0, one on GPU 1, two without GPU | `slots` rows in `queue.db` | in the database: a restart frees nothing by itself |
| Unfinished jobs | 32; then 429 `queue_full` | counted at admission | nothing to keep |
| Automatic attempts | 3 per phase: the work, and each effect of a job, have three of their own | the rows of `attempts`: a phase's count is its rows whose outcome is not `never_ran`, a row without an outcome included | the row is committed at the attempt's start, so a restart never resets the count |
| Launches that never ran | five consecutive give `launch_failed` under 6.4 and 7; none count toward three | `jobs.never_ran` | increment on `never_ran`; reset otherwise |
| Backoff | 30 s after the first attempt, 120 s after the second | `jobs.retry_at`, UTC | a forward clock jump makes it due early, a backward one later; never before the stored time |
| Queue age | 1 h from admission, merge or approval, until an attempt of the phase has counted: what has run once waits for its next attempt and ends with an outcome he is told, never as `expired` | `jobs.age_deadline`, UTC | the same; after a reboot the job expires at once when the time has passed |
| Attempt time | `RuntimeMaxSec=1800` | unit property | systemd monotonic time; the podcast’s speech step alone can take 600 s (`backend/podcast.py`, `SPEAK_S`) |
| Memory | `MemoryMax=12G`, `MemorySwapMax=0`, the agent's number (`backend/agent_jobs.py:187`) | unit property | kept by systemd |
| Approval | 20 min (`backend/actions.py:73`, `JOB_ASKS_S`, the same number today) | `jobs.approval_deadline`, UTC | the stored deadline decides |
| Uncertainty | 7 days | `jobs.uncertain_deadline`, UTC | the stored deadline decides |
| Stop | `TimeoutStopSec=10`; escalate at 30 s, then every 30 s: `systemctl --user kill -s KILL --kill-who=all`; stay `cancelling` | unit property and UTC `cancel_at`, `stop_sent_at`, `stop_escalated_at` | unit timeout monotonic; a stop is asked before any kill, also when the loop first sees an old cancellation; escalation from the accepted stop (from the cancel while none is accepted), then from the last committed escalation |
| Launch call | 20 s, then `launch_unconfirmed` | process-local monotonic clock | no grace for a former process’s call; use 4.5 |
| Queue age of `awaiting_user` | none: it leaves by `approval_deadline` | `jobs.approval_deadline`, UTC | the stored deadline decides |
| `awaiting_user` | no process, no slot, no attempt clock | nothing stored | the attempt that made the proposal has ended and its slot was freed in the same commit; `RuntimeMaxSec` belongs to a unit, and there is none |

UTC deadlines use the stored time after restart or reboot; a forward clock jump can fire them early, a backward one delays them. `cancelling` ends on stop proof, not elapsed time (4.4).

### 6.2 Order of starting

Start in `jobs.seq` order, skipping held jobs and busy resources. Retries and merges keep their place. With A and B on GPU 0 and C on GPU 1, A and C start; B waits. No priorities. Each admission (including user retry) and merge takes `order_no=meta.order_no+1` and saves it in the same transaction. Snapshot reconciliation (9.4), not wall time, protects order across restore.

### 6.3 The GPU reaches the model

A kind lists the GPUs it may use, from `0` and `1`; `podcast` lists `0` only. An order naming another GPU is refused with 422 `invalid` (`gpu`). The service sets two environment variables for the worker of a work attempt: `CUDA_VISIBLE_DEVICES=<gpu>` and `VELODY_PODCAST_GPU=<gpu>`. An attempt without a GPU, an effect among them, gets `CUDA_VISIBLE_DEVICES` empty. The second is needed because `backend/podcast.py` (`GPU`) reads `VELODY_PODCAST_GPU` (default `0`) and `speak` passes `CUDA_VISIBLE_DEVICES: GPU` from it to the voices process, which overwrites whatever the service set in `CUDA_VISIBLE_DEVICES` alone. Setting only `CUDA_VISIBLE_DEVICES` would put every podcast on GPU 0.

The GPUs are shared with services the queue does not control: images (`tools/systemd/velody-images.service:2,6`, `CUDA_VISIBLE_DEVICES=0`), vectors (`tools/systemd/velody-vectors.service:2,10`), songs (`tools/systemd/velody-songs.service:2,11`), all on GPU 0; speech-to-text (`deploy/systemd/velody-stt.service:2,13`) and senses (`tools/systemd/velody-senses.service:2,11`) on GPU 1. Their memory use is outside the queue; a worker whose voices process fails for want of it ends with exit 75 (`voices_failed`), which is retryable, and one that exceeds its own unit's limit ends `oom-kill`, also retryable. The queue promises one attempt of its own per GPU at a time, nothing about memory.

### 6.4 Trying again

For work, a retryable outcome (4.3) gives `retry_wait` with 6.1 backoff below three counted attempts, else `failed` with its code. Fatal work stops at once. Where the worker left no code in `failure.json` the service names one: `oom_kill`, `timeout`, `stopped`, `killed_<signal>`, `coredump`, `exit_<n>`, `retry_later` (75), `no_result`, `bad_proposal`, `lost`. In any phase `never_ran` is due at once unless it is the fifth in a row (`launch_failed`) or cancellation is committed. Apply 7 to all effect outcomes and proposed job endings.

User retry: look up unique `retry_of` first; return that job on repeat. Only `failed` or `expired` qualify (409 `not_retryable` otherwise). Refuse a waiting match, prior applied effects, or a restored effect-kind source whose post-backup retry history is unknown (409 `retry_conflict`); refuse a full queue (429 `queue_full`). Apply the snapshot gate in 1. Create one linked job with the original parameters, new id, new age, new order number and the last place in line; do not mutate the original.

## 7 Effects

**Proposal.** A work attempt publishes `proposal.json`: `{"effects":[{"n":1,"payload_hash":"<64 hex>","receiver":"file_task","keyed":true}]}`. Validate contiguous effect numbers, receiver configuration and hashes before recording proposed rows. Each payload is a 0600 file `payload/effect-<n>.json` in the job’s tmpfs root (strict) or job work folder (ordinary). Inspect reads its text at request time; approval covers SHA-256 of those exact bytes.

**Approval response** (all states, in this order): effect n carries his approval and the hash is the same: 200 `already:true`, nothing written; another hash on that approval: 409 `hash_mismatch`; he declined it: 409 `contradiction`; otherwise 409 `not_awaiting`, except for the lowest `proposed` in `awaiting_user`. Record approval independently of effect state. In the exception, compare the submitted hash (409 `hash_mismatch` on mismatch) and verify the file. Missing or changed bytes at approval end with `payload_lost` under the ending rule below, without approving. Accepted approval commits `queued` and wakes the scheduler (M1). Compute the key once: hex SHA-256 of the newline-separated `velody-queue-effect-v1`, job id, revision, effect n and payload hash. Every dispatch uses the stored key.

**Send and receipt.** Hash the actual bytes to send. If changed or missing, send nothing, publish `{"n":n,"state":"not_applied","source":"local"}` and exit fatal `payload_changed` or `payload_lost`, respectively. Otherwise publish the receiver’s `applied` or `not_applied` for the effect and key. A receiver receipt answers for that effect (including earlier attempts of the same key); a local receipt proves only this attempt did not send. Keep both kinds on their attempt. A decisive receipt takes precedence over exit classification: `applied` uses `exit_ok` and the applied rule; `not_applied` uses `exit_fatal` and its code (`not_applied` for a receiver refusal).

**Ending rule.** An effect may have been sent if any attempt ended other than `never_ran` and no receipt settles that possible send. His resolution settles it too. A local no-send receipt cannot settle an earlier possible send. Substitute `uncertain` for any proposed `cancelled`, `expired` or `failed` while such an effect remains, including on the third keyed attempt and fifth `never_ran`. Set its state `unknown`, clear waiting timers and open a 7-day question with news. When a job ends `cancelled`, close every unsent effect as `cancelled`. After `never_ran` without cancellation, return to `approved` only if all its attempts ended `never_ran`; otherwise retain `dispatched` unless settling it. After a run without decisive receipt, retry only a retryable outcome with a keyed receiver, attempts left and no cancellation (6.1); otherwise raise `effect_unknown`.

**A receipt that comes late.** Evidence on an attempt already settled moves no job (2). But an effect whose receiver has said `applied` is never sent again and never ends `expired`, `cancelled` or `failed` as if it had not happened: the next event that would do so (`retry_due`, `age_deadline`, `cancel`) follows the applied rule instead. **Applied rule.** Commit the effect as `applied`. With later `proposed` effects, enter `awaiting_user` with a new deadline unless cancellation was committed; then close the proposals as `cancelled` and end `cancelled`. If every effect applied and none is open, end `succeeded`, even if he cancelled the only effect. Never treat a work result as completing an open effect. News names the numbers already applied, including after decline, timeout or cancellation; never the payloads.

**Resolve.** `uncertain` never retries. `applied` follows the applied rule; `not_applied` records his decision and uses `failed` (`not_applied`) under the ending rule. Dismissal or the 7-day deadline gives `unknown`. Require effect number (0 for the whole-job restore question); look up his recorded answer first in every state. Same answer: 200 `already:true`; different: 409 `contradiction`. Otherwise only the current question is eligible (409 `not_uncertain`). Show no payload in the question or inspect while uncertain.

Podcast has no effect.

## 8 Privacy: strict and ordinary, and the podcast

### 8.1 The two rules

| Rule | Kinds | Request | Result |
|---|---|---|---|
| strict | `file_task`; a kind whose definition says so; a kind that reports `holds_his`; any kind the service does not know | may be kept | never kept beyond tmpfs: not in `queue.db`, not in a backup, not in a log, not on disk |
| ordinary | `podcast` | may be kept | kept in `queue.db` |

This is the rule of the archive as `backend/actions.py:2271-2283` (`file_task`) applies it: of a private job the order is kept and the result is not (`backend/actions.py:2278`, "if not job.private and not self.holds_his(job)"), and `holds_his` (`backend/actions.py:473-475`) says whether a job's words may hold something of his.

**Strict files.** Use `$XDG_RUNTIME_DIR/velody-queue/<job>/` on tmpfs (0700; files 0600), with separate `payload/`, `result/` and per-attempt `a<n>/tmp/`. The last is `TMPDIR` (ordinary attempts use their work folder). A successful strict attempt without effects writes text to `result/result.txt`; persistent `result.json` contains only `{"location":"tmpfs"}`. Validate the marker and fixed destination; after reboot intact success records prove completion but the result is `lost`. Neither J nor A holds strict text. Inspect reads it until told or 12 h after end (9.4); if lost before telling, expose `result_text:null`, `result_state:"lost"`. Require tmpfs without disk-backed swap for strict work.

Only ordinary results reach the database: the worker's `result.json` is copied into `jobs.result` in the terminal commit.

**A stored request holds parameters only.** For `podcast`: `since` and `until` (the first and last day, `until` never later than the day he asked), `about` (at most 80 characters), `label` (the period's name) and `asked`, an optional unsigned integer: the second he asked. The worker reads the archive itself, and nothing said after `asked`; the rows it finds are never written by the queue. A request that holds a secret is refused before it is written: by the gateway, and by the service with 422 `invalid` (`secret`), by the rule of `backend/memory.py` (`keep_task`, which keeps nothing when `is_secret(order)`). An empty period is refused when he asks; the worker says the same with the code `nothing_to_tell`, a fatal exit.

### 8.2 What never reaches a log, argv, a unit property or an open address

| Where it could leak | Rule | Today's code it changes |
|---|---|---|
| the journal | the worker unit runs with `StandardOutput=null` and `StandardError=null` | `backend/podcast.py` (`speak`) raises with the last 600 characters of the voices' stderr; the queue's worker catches every exception and writes a code, nothing else |
| worker output | no stdout or stderr. Write only fixed failure codes to a separate `failure.json`: `no_lines`, `writer_failed`, `voices_failed`, `ffmpeg_failed`, `nothing_to_tell`, `payload_changed`, `payload_lost`, `disk_full`. Voice, ffmpeg and disk-full failures exit 75; the others are fatal | `backend/podcast.py` (`speak`) raises on voice process failure; do not pass that message through |
| the service's log | ids, attempt numbers, states, codes; never a title, a line of the script, a topic | new code |
| `argv` | the worker's arguments are paths: the attempt folder | new code |
| unit properties (`systemctl show`) | `--setenv` carries `TMPDIR`, `CUDA_VISIBLE_DEVICES`, `VELODY_PODCAST_GPU`, `PATH`, `XDG_RUNTIME_DIR`: paths and a GPU number | new code |
| temp files | use `TMPDIR` of 8.1; sweep by 9.4 | `backend/workers/podcast.py`, `tempfile.TemporaryDirectory()` |
| a core dump | every unit of the queue runs with `LimitCORE=0`: a crash is seen as `coredump` in the exit record and leaves no file | new code |
| playback | require a signed expiring URL, with no title, script or audio bytes in the URL | `backend/podcast_media.py:34-39,42-60` |
| the database | `podcast` is ordinary: `jobs.result` holds the episode's `id`, `title`, `artist`, `duration_ms` and `topics`, the keys `backend/workers/podcast.py` (`make`) returns | new code |

**Marker trace.** A made-up script line goes into `script-<revision>.json` (0600) and to voices on stdin (`backend/podcast.py`, `speak`). On voice failure only `voices_failed` goes into `failure.json` and `exit-code`/`exited`/`75` into `exit.json`. The journal gets no worker output. The line never reaches the database, backup, service log or URL.

### 8.3 The podcast, from order to replay

**The order.** The gateway reads the playback signing key before it hands the order in: without it nothing is made, and he is told that it failed. An order the queue cannot be reached with waits, and he is told that it waits.

**The worker** (`backend/workers/podcast.py <attempt folder>`, Python; it imports `backend/podcast.py`, `memory` and `roles` and nothing else of the gateway, writes nothing to stdout or stderr, and leaves `TERM` to its default action, so `RuntimeMaxSec` ends it with `timeout`/`killed`/`TERM`):

1. Reads `order.json`.
2. Takes the episode id: `velody-pod-` and 32 hex characters of SHA-256 of `job "\n" revision`. The shape is the one `backend/podcast_media.py` (`episode_file`) accepts.
3. Uses a whole `work/<job>/script-<revision>.json`; without one it reads the archive of the days and the subject, up to `asked` (the service never opens `memory.db`), and asks the writer once. A period with nothing in it is `nothing_to_tell`, a script without lines `no_lines`, no model `writer_failed`, all fatal.
4. Has each line spoken into `work/<job>/voice/`, named by the model, style, pace, seed, voice and text, so that a line that is there whole is not spoken again. The lines are joined in `TMPDIR`.
5. Writes `work/<job>/made-<revision>.json` (`duration_ms`), encodes to `<id>.part.m4a` in `episode_dir`, `fsync`s it, renames it and `fsync`s the folder. When the episode and `made-<revision>.json` are both there nothing is encoded again; a `.part.m4a` is never renamed by a retry.
6. Writes `result.json`, `{"id":"velody-pod-…","title":"…","artist":"벨로디","duration_ms":12345,"topics":["…"]}`, and exits 0.

Every kept file is written under a temporary name, `fsync`ed, renamed, and its folder `fsync`ed. `voices_failed`, `ffmpeg_failed` and `disk_full` exit 75 and are tried again; for a full disk the worker also sends the datagram of 4.6. A merge keeps the job id but changes the revision, the script name and the episode id; old files follow the sweep rules.

**While it is made, the gateway:**

- refuses another podcast for the same phone, from the order's hand-in until its end is heard or he takes it back. It keeps the jobs on their way in its queue file, so this holds through an outage and a restart.
- keeps `podcasts_asked` per phone in `state.json`: whether the episode may still begin by itself. It turns false when something else is asked of that phone's sound (another song, stop, goodbye, cancel, `set_mode`) and when he takes the job back (#79). A write that fails is tried again until it takes.
- takes the job back on "그만해" whether or not the queue can be reached. That it is taken back stands with the order or job in the queue file (`"back": true`): what is taken back is in no view, does not count as being made and never begins, also when it ended before the queue heard of it. An order never sent is deleted. One sent without an answer is sent again until an answer names its job. A job is cancelled at once, else as soon as the queue answers, also after a restart. Cancels go before orders, and an order with the match key of a job not yet answered for waits. While an order sent without an answer is taken back and has not named its job, no end of a podcast for that phone is dealt with. A job that a restore of the queue makes active again is cancelled again by a gateway that still remembers it; after a restart of the gateway it may be made and told again (10), but it does not begin.
- says that it stops only once that is written; when the file cannot be written he hears that it could not be noted, and the next write takes it along.
- says "연결되면 만들게요" only if the order is still waiting when she comes to say it.

**The gateway, on the end of the job:**

1. `GET /v1/jobs/{id}` for the result and `order_no`.
2. On `succeeded`, save `episode`, `episode_order` and `episode_orders[device]` to `state.json` and sync it before anything is said, played or acknowledged. Order numbers are compared per phone: a job below `episode_orders[device]` is only acknowledged. A save that fails leaves the job untold, and it is looked at again. When the saved episode is of an older order than another phone's, `told` cannot name it, so the gateway reads the job list anew, which does.
3. Say a fixed sentence, without a model: it is made (after 30 min, that it is ready), or it failed; a cancelled job is silent. The episode begins by itself only when the news is not older than 30 min, `podcasts_asked` is true, he has not taken it back, nothing else was asked of the phone's sound while she spoke and no newer episode of this phone was saved. News is still told for 12 h (`JOB_NEWS_S`), and he can ask to hear it.
4. Acknowledge with `told` (9.4).

**Replay** stays as it is: `do == "again"` (`backend/actions.py:1370-1375`) takes the episode `state.json` names and refuses when its file is gone; `air` signs a new address at that moment. So every replay has a fresh expiring plain address, as player and stage take today.

**Episode retention.** `meta` holds the last saved episode id named at snapshot or `told`, and since when that name stood. A repeat does not reset it. Delete a `velody-pod-*.m4a` only if it is not that id, no unfinished or untold job names it, its mtime is more than 7 days old, the gateway named an episode this service start, and the name has stood for 3 h (URLs last 2 h, `backend/podcast_media.py:14,38,56`). Unknown and restored files use this same rule. Use the deterministic id for in-flight artifacts. Serialize check and unlink with snapshot and `told`. Measure grace monotonically while up; if elapsed time or clock history is in doubt, defer deletion until the 3 h grace is known to cover outstanding URLs.

## 9 The interface

### 9.1 Address, proof and limits

- Bind only `127.0.0.1:8123`. If taken, exit 4. The unit uses `RestartPreventExitStatus=2 3 4 5`.
- Derive the queue key as HMAC-SHA-256(trimmed token-file bytes, `velody-queue-key-v1`); all queue signatures use that key, never the token itself. Use the shared token file of `backend/podcast_media.py:12,23-27`. This separates the queue from the stage’s pass signer (`backend/stage/director.py:1083-1087`).
- Each request, health included, carries `X-Velody-Time` (Unix seconds in decimal, without a sign or a leading zero), `X-Velody-Nonce` (exactly 32 hex characters, in either case), and `Authorization: Velody-Queue <64 lowercase hex characters>`. Sign newline-separated `velody-queue-request-v1`, method, path with query, time, nonce and hex SHA-256 of the exact body. Accept ±30 s; reject reused decoded nonces, retaining each through its validity window in memory unless the cache is full and a clock step has put the request outside the window. A request refused with 503 `stopping` spends no nonce. Missing or malformed values, stale time, repeat or wrong signature: 401 `bad_token`.
- Only a request whose signature was accepted gets `X-Velody-Proof`, hex HMAC-SHA-256 of `velody-queue-answer-v1`, newline and nonce as received, including for stream headers. Compare tags in constant time. Without valid proof trust neither status nor content. Check health proof first on a new connection, then follow 9.4.
- `Host` must be `127.0.0.1:8123` or `localhost:8123` (403 `bad_host` otherwise); reject any `Origin` (403 `bad_origin`). Same-user programs can read local files and act as the gateway. A squatter receives the signed health request, not the token; proof does not protect against an active relay. Restart loses the nonce cache, so operations must remain safe to repeat. `device` says where to tell, never who is allowed.
- Limits on every request: body at most 16 KiB (413 `body_too_large`), the head, request line included, at most 8 KiB (413 `headers_too_large`), JSON only where there is a body (400 `bad_json`), `about` at most 80 characters and `title` at most 16 (422 `invalid`, fields `about_long`, `title_long`).
- Calls stay off the speech path: 1 s to connect, 2 s for a non-stream call or stream headers. Say a refusal or unavailability aloud.
- The worker of a kind stands in the service’s table of kinds (1); a queue for tests names a folder of its own workers with `VELODY_QUEUE_WORKER_DIR`. The prefix of units has only `a-z`, `0-9` and `-`, and is none that begins with `velody-job`; one of a test does not begin with `velody-q` either. `VELODY_QUEUE_HOME` and an own prefix come together or not at all, and the path of the socket (4.6) stays below 108 bytes: else exit 2. The helpers of a unit are always `velody-queue`, the program beside the running one. A queue for tests runs with `VELODY_QUEUE_HOME`, `VELODY_QUEUE_PORT` and `VELODY_QUEUE_UNIT_PREFIX`, so that it touches neither this service's database nor its units. With `VELODY_QUEUE_HOME` set, the episode folder of its workers and sweep is `$VELODY_QUEUE_HOME/podcasts`, not `podcast_media.FOLDER` (the path goes into `order.json`), and its runtime folder (4.6, 8.1) is `$XDG_RUNTIME_DIR/velody-queue-test-<unit prefix>/`. It never writes or deletes in his folders. Tests of the sweep run only this way.
- The installed unit sets `VELODY_QUEUE_WORKER_DIR` to `backend/workers`. The podcast worker imports repository code at startup: the checkout can move while it runs.

### 9.2 The eleven operations

The signature is looked at before anything else: without a valid one the answer is 401 (or 403, 413), whatever the path, method, body or state of the service, and a refused signature uses up no nonce. Every error is `{"error":"<code>","message":"<one line>"}`; the message of a 422 begins with the field, and no error quotes what was sent; a 409 about a job also carries `state` and `last_code`, so that a caller whose answer was lost knows how it ended. 400 `bad_json` is a whole body that is no JSON, 400 `bad_request` one that could not be read, 408 `body_timeout` one that did not come within 5 s; 404 `not_found` also for an unknown path, 405 `method_not_allowed`; 401, 403, 413, 503 `degraded` and 503 `stopping` can meet any call and are not repeated below, and 503 `snapshot_required` meets every mutating call (`POST /v1/jobs*`) and `GET /v1/news` before this service start’s first committed snapshot.

| # | Method and path | Body | Success | Errors |
|---|---|---|---|---|
| 1 | `POST /v1/jobs` | section 1; header `Idempotency-Key` | 201 `{"id":"q-…","merged":false,"replaced":[]}`; 200 for repeat or merge | 409 `idempotency_conflict`; 422 `invalid` (`kind`, `gpu`, `period`, `about_long`, `title_long`, `secret`, `key`); 429 `queue_full`; 503 `snapshot_required` |
| 2 | `GET /v1/jobs?order_no=N&after=N&episode=ID` | none; query per 9.4 | 200 `{"latest_seq":N,"jobs":[summary…]}` | 422 `invalid` (`snapshot`) |
| 3 | `GET /v1/jobs/{id}` | none | 200 `{id, seq, order_no, kind, state, title, device, strict, revision, gpu, request, attempts:[{n, kind, effect_n, outcome, exit_result, exit_code, exit_status, result, receipt}], effects:[{n, state, receiver, keyed, payload_hash, payload_text, resolved}], resolve_effect, result, result_text, result_state, last_code, never_ran, admitted_at, ended_at, told_at, retry_of, replaced_by}` | 404 `not_found` |
| 4 | `POST /v1/jobs/{id}/cancel` | none | 200 `{id,state}` | 404; 409 `terminal`, `uncertain`; 503 `snapshot_required` |
| 5 | `POST /v1/jobs/{id}/retry` | none | 201 `{id,retry_of}`; 200 with that job on repeat | 404; 409 `not_retryable`, `retry_conflict`; 429 `queue_full`; 503 `snapshot_required` |
| 6 | `POST /v1/jobs/{id}/effects/{n}/approve` | `{"payload_hash":"<64 hex>"}` | 200 `{id,state,effect,already}` (7) | 404 job; 409 `not_awaiting`, `hash_mismatch`, `contradiction`; 503 `snapshot_required` |
| 7 | `POST /v1/jobs/{id}/effects/{n}/decline` | none | 200 `{id,state,already}` | 404 job; 409 `not_awaiting`, `contradiction`; 503 `snapshot_required` |
| 8 | `POST /v1/jobs/{id}/resolve` | `{effect:n, answer:"applied"}`, `not_applied` or `dismiss` (7, 10) | 200 `{id,state,already}` | 404 job; 409 `not_uncertain`, `contradiction`; 503 `snapshot_required` |
| 9 | `GET /v1/news?after=<seq>` | none | 200 `text/event-stream` | 410 `gone` (snapshot); 503 `too_many_streams`, `snapshot_required` |
| 10 | `POST /v1/jobs/{id}/told` | `{state}`; optionally `{state,episode,order_no}` for its saved podcast (9.4) | 200 `{id,told:true,already}` | 404; 409 `not_terminal`, `contradiction`; 503 `snapshot_required` |
| 11 | `GET /v1/health` | none | 200 `{status:"ok",schema:1,latest_seq,unfinished}` (`schema` is the version of the answer) | 503 `{"error":"degraded","reason":"database_corrupt"\|"disk_full","message":"<one line>"}` (4.6), or 503 `{"error":"stopping","message":"<one line>"}` |

`result` and attempt result are null for strict jobs. See 8.1 for `result_text` and `result_state` (`ordinary`, `strict`, `lost`). `effects` is `[]` when absent; show `payload_text` only for the lowest proposed effect in `awaiting_user`, if its file still matches. `resolve_effect` identifies the question in `uncertain`.

### 9.3 Repeats and contradictions

Enqueue: section 1. Retry: 6.4. Approve and resolve: 7. Told: 9.4. Repeat cancel in `cancelling`: 200, no write; after a terminal commit: 409 `terminal`. Repeat decline of the same effect: 200 `already:true`, no write; decline of one already approved: 409 `contradiction`. Otherwise only the lowest proposed effect in `awaiting_user` can be declined (409 `not_awaiting`).

### 9.4 News and cleanup

- **Snapshot handshake.** At every gateway start and reconnect, before anything but health, send `GET /v1/jobs` with the highest `order_no` durably saved (0 if none), durable news cursor `after` (0 if none), and current `state.json` episode id (empty if none). Serialize these calls with saves and acknowledgements; discard replies from superseded connections. Persist order high-water and cursor before acting on the corresponding summary or news. Reject malformed or out-of-range counters, or invalid episode id, with 422 `invalid` (`snapshot`): `order_no` and `after` are required, decimal, from 0 to 2^53 − 1, `episode` may be left out or empty, another key is refused.
- **One transaction.** Raise `meta.order_no` to `max(local, reported+1)` and `latest_seq` to `max(local, after+1)` (news `sqlite_sequence`, 0 initially; insert its row if absent). Adopt the named episode (8.3). On pending restore reconciliation, advance `gap_seq` to `latest_seq` and clear pending. Read the watermark and all unfinished and untold terminal jobs in that transaction, then commit and reply. Summaries: `{id,seq,order_no,kind,state,title,device,strict,s}` (`s` pill class or null). No mutating call (`POST /v1/jobs*`) or stream (`GET /v1/news`) is accepted before this service start’s first committed snapshot (503 `snapshot_required`). Install the snapshot, then stream from its `latest_seq`.
- **Stream.** Send rows with `seq>after` in order, e.g. `data: {"seq":12,"id":"q-…","state":"running","at":"2026-12-27T09:00:00Z","applied":[]}\n\n`; `: beat\n\n` every 3 s. Max 4 streams and 256 queued events per reader; close laggards or readers overtaken by pruning; `: bye` is the last frame where it can still be written. Degraded or stopping closes streams. Gaps do not imply lost events.
- **Cursors.** `gap_seq` is the highest sequence pruned (0 initially, including the range discarded by restore). 410 `gone` if `after` is missing, above `latest_seq` or below `gap_seq`; equal to `latest_seq` or to `gap_seq` is valid even with no rows; one that is no number is 422 `invalid` (`snapshot`). A 410 carries `{error,message,latest_seq,jobs}` from one read transaction. Reconnect still uses the handshake. Delivery is at least once: crash after speech but before `told` can repeat speech; news receipt never marks it told.
- **Told.** Require a terminal job (409 `not_terminal`), the matching state and, if supplied, that job’s completed episode and order number (409 `contradiction` on mismatch). An episode id or order number of another shape is 422 `invalid`. If already told, 200 `already:true`, no write, also when an episode is named only now; an older job’s `told` never replaces a newer adopted episode. Otherwise set `told_at`, flag its news and adopt the optional episode in one transaction. The gateway names an episode only if it is still its durable saved one; serialize until acknowledgement or close and reconcile before continuing. `replaced` is the unspoken exception in 1. Untold outcomes survive cursor expiry.
- **Prune.** News goes after 24 h. Prune a job after 7 days ended, only if told and no other `retry_of` names it; delete news, effects, attempts and order keys before the job, with foreign keys on. `replaced_by` may name a pruned job. In each deletion transaction advance `gap_seq` to the max of its prior value and deleted sequences.

Right after a commit that a call of the door or a stored time makes, the service applies the rules below to the folders of that job alone, in its upkeep thread: no answer and no scheduler pass waits for it. The five-minute sweep repeats every due file deletion, regardless of which post-commit action ran. Its first pass is made at the start, not one interval later, so that a removal a crash cut off is made then (not while a restore waits for its first snapshot). Where a job took the right to write (or read) from a folder, the sweep gives it back to the owner before removing it, following no link. At its start the service stores `result_state=lost` for an untold strict result whose text is gone (a reboot).

| What | Goes |
|---|---|
| attempt folders and `script-<revision>.json` of a revision below `J.revision` | after the merge commit (entry 5) |
| the payload of an effect he declined or did not answer | at that commit; the sweep repeats it |
| `work/<job>/`, with its scripts, request, payloads and records | first sweep after end; retain attempt evidence in DB, and never recreate a deleted old attempt folder to launch it |
| strict `payload/` or `result/` | at `told` or 12 h after end; commit `result_state=lost` before deleting unread text, or when reboot removed it |
| strict per-attempt `tmp/` | on settlement; sweep by attempt outcome, including obsolete directories after merge or restore, never one still in use |
| `.part.m4a` | a day after its last change, unless an active attempt is writing it |
| finished `.m4a` | section 8.3 |
| `news` rows; job rows with their children | 24 h; 7 days after `ended_at`, told |
| backups | the 7 daily and the 3 before-migration ones stay |

### 9.5 Pills
- Each pill is `{"id":"q-<32 hex>","t":"…","s":"ask|run|wait","p":false}`, the shape of `backend/actions.py:357` (`queue_of`: `id`, `t`, `s`, `p`). `t` is at most 16 characters, made by the gateway from the order alone (`backend/actions.py:327-350`, `_pill`, cut at `QUEUE_CHARS`, `backend/actions.py:315`); never from a result or a podcast script. A title can never come from a request that holds a secret, because such a request is refused before the job exists (section 1). `p` is true for a strict job.
- The classes are those of the table in section 3: `awaiting_user` and `uncertain` are `ask`; `starting`, `running` and `cancelling` are `run`; `queued` and `retry_wait` are `wait`; the eight terminal states are not shown.
- The gateway's `_queue` (`backend/actions.py:2285-2292`) sends today, per device, `changes + queue_of(agent jobs)` (`backend/stage/cards.py:269-275`, `queue`, to that phone's page alone). It sends `changes + queue_of(agent jobs, queue pills of that device)`: one round of ask, run and wait, with asking pills that have a button first among the asking pills. The ids of agent pills (`backend/agent_jobs.py:237`, `MMDD-HHMMSS-hex`) and of change pills (`dev-inbox`, `dev-work`, `backend/actions.py:3251`) do not change; `q-` is a prefix none of them uses. The queue's pills are sent also when there is no agent (`backend/actions.py:2287-2288` returns early today when `self.agent is None`), and again when the stage is back (`backend/actions.py:2995-3004`, `stage_is_back`). The page draws them as it does now (`backend/stage/web/queue.js:9`, the words; `backend/stage/web/queue.js:27-33`, `pill`, with the lock for `p`).
- **A press while the queue cannot be asked** (restarting, degraded, not yet reconnected) is answered with that, never with "there is no question": the question stands, and a later press opens it.
- **10 s without the queue clears them.** When no stream frame and no `GET /v1/jobs` answer came for 10 s, the gateway sends `changes + agent pills` without queue pills; the others stay. The beat comes every 3 s (9.4), and a degraded service closes its streams, so a queue that is gone or degraded loses its pills within 10 s. When the stage's own control line drops, the stage clears the row itself (`backend/stage/director.py:1029-1032`). An old queue pill never stays for good.

### 9.6 `SIGTERM`

On `SIGTERM`, stop all new writes (503 `stopping`), interrupt the daily backup, and close streams with `: bye`. Let any open transaction finish within the shutdown budget and exit within 10 s; SQLite rolls back an unfinished transaction on the next start. Do not wait on worker processes or send them stops. The next start recovers by 4.5.

## 10 Storage

**The place.** `~/.local/share/velody/queue/`, mode 0700, with `queue.db`, `queue.lock`, `backups/` and `work/`. It is a path of its own: not `memory.db` (`backend/memory.py:23`), not `support.db` (`backend/support_store.py:16`), not `state.json` (`backend/actions.py:56`), not the agent's `~/.local/state/velody` (`backend/agent_jobs.py:39`).

**Modes.** Every file is 0600 and every folder 0700: `queue.db`, `queue.db-wal`, `queue.db-shm`, everything under `backups/` and `work/`, and the files workers make in attempt folders. The unit of the service and those of the workers (4.1) run with `UMask=0077`. The service does not rely on it and sets no mask itself, which would need `unsafe`: it gives each folder and file its mode where it makes it, and makes `queue.db` empty and 0600 before SQLite opens it, since SQLite gives the sidecar files the mode of the database. At start it corrects a broader mode on the folder and on the database files. Today's stores set the mode of their main file only (`backend/memory.py:250-253`, the folder 0700 and the file 0600; `backend/support_store.py:35-36`, `touch(mode=0o600)`).

**One writer.** At start the service takes `File::try_lock` (std) on `queue.lock`. A second instance finds the lock taken, writes one line to its log and exits with code 5; it never schedules. Workers never write the database. `restore` takes the same lock.

**Pragmas**, on every connection: `journal_mode=WAL`, `synchronous=FULL`, `foreign_keys=ON`, `busy_timeout=1000`, `wal_autocheckpoint=1000`, `journal_size_limit=67108864` (64 MiB). A read transaction is held for one statement, or for the snapshot of 9.4, never across an action outside the database.

**Schema 2** (`PRAGMA user_version = 2`): the base tables below are supplemented by migration 2 in `backend/queue/src/db.rs`.

```sql
CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE jobs (id TEXT PRIMARY KEY, seq INTEGER NOT NULL UNIQUE, order_no INTEGER NOT NULL, kind TEXT NOT NULL, strict INTEGER NOT NULL,
  request TEXT NOT NULL, title TEXT NOT NULL, device TEXT NOT NULL, gpu INTEGER, match_key TEXT NOT NULL, replaces TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('queued','starting','running','awaiting_user','retry_wait','cancelling','uncertain',
  'succeeded','failed','cancelled','declined','unanswered','expired','replaced','unknown')),
  version INTEGER NOT NULL, revision INTEGER NOT NULL, restored INTEGER NOT NULL DEFAULT 0,
  admitted_at TEXT NOT NULL, age_deadline TEXT, approval_deadline TEXT, uncertain_deadline TEXT, retry_at TEXT,
  never_ran INTEGER NOT NULL DEFAULT 0, current_attempt INTEGER NOT NULL DEFAULT 0,
  cancel_at TEXT, stop_sent_at TEXT, stop_escalated_at TEXT, ended_at TEXT,
  told_at TEXT, retry_of TEXT UNIQUE REFERENCES jobs(id), replaced_by TEXT, restore_question INTEGER NOT NULL DEFAULT 0, resolved TEXT,
  last_code TEXT, result TEXT, result_state TEXT NOT NULL);
CREATE TABLE order_keys (key TEXT PRIMARY KEY, body_hash TEXT NOT NULL, answer TEXT NOT NULL, at TEXT NOT NULL,
  job TEXT NOT NULL REFERENCES jobs(id));
CREATE TABLE attempts (job TEXT NOT NULL REFERENCES jobs(id), n INTEGER NOT NULL, kind TEXT NOT NULL, effect_n INTEGER,
  unit TEXT NOT NULL, boot_id TEXT NOT NULL, revision INTEGER NOT NULL, dispatched_at TEXT NOT NULL, claim TEXT, outcome TEXT,
  exit_result TEXT, exit_code TEXT, exit_status TEXT, result TEXT, receipt TEXT, launched_at TEXT, recorded_at TEXT, PRIMARY KEY (job, n));
CREATE TABLE effects (job TEXT NOT NULL REFERENCES jobs(id), n INTEGER NOT NULL, payload_hash TEXT NOT NULL,
  receiver TEXT NOT NULL, keyed INTEGER NOT NULL, state TEXT NOT NULL, approved_at TEXT, receiver_key TEXT, attempt_n INTEGER,
  dispatched_at TEXT, receipt_at TEXT, resolved TEXT, PRIMARY KEY (job, n));
CREATE TABLE slots (resource TEXT PRIMARY KEY, job TEXT NOT NULL REFERENCES jobs(id), attempt_n INTEGER NOT NULL, since TEXT NOT NULL);
CREATE TABLE news (seq INTEGER PRIMARY KEY AUTOINCREMENT, job TEXT NOT NULL REFERENCES jobs(id), state TEXT NOT NULL,
  at TEXT NOT NULL, applied TEXT NOT NULL, told INTEGER NOT NULL DEFAULT 0);
CREATE TABLE stray_limits (unit TEXT PRIMARY KEY, invocation TEXT NOT NULL, due_at TEXT NOT NULL);
```

`slots` keys: `gpu0`, `gpu1`, `cpu1`, `cpu2`. `meta` holds `boot_id`, `order_no`, `gap_seq`, the episode id and since time, and the restore reconciliation flag. `latest_seq` is the news high-water in `sqlite_sequence` (9.4).

**Migrations.** Each is one transaction: its `CREATE` and `ALTER` statements, its data changes, and `PRAGMA user_version = n`. Measured 2026-12-27 with the system `sqlite3` 3.46.1: `user_version` set inside a transaction is undone by `ROLLBACK` and kept by `COMMIT`. Before the first migration of a start a backup is taken under a name of its own (below). A database whose `user_version` is above the newest migration the binary knows is left as it is: the service logs both numbers and exits with code 3, one of the unit's `RestartPreventExitStatus=2 3 4 5`. Going back across a schema change is a restore (below).

**Backups.** Check hourly. If the newest daily backup is over 24 h old, `VACUUM INTO 'backups/queue-<YYYYMMDD-HHMMSS>.db.part'`, fsync, rename to `.db`, fsync the directory. For pre-migration backups use `pre-migration-<YYYYMMDD-HHMMSS>.db` and the same publication protocol. The copy includes the WAL-consistent state and no strict text. Keep seven daily and three pre-migration copies.

**Restore and going back.** The same four steps, whether a daily backup is put back after a damaged database (4.6) or the one from before a migration when an older binary is to run again:

1. `systemctl --user stop velody-queue`.
2. Stop only the units verified as this queue’s by 4.4; wait for their children too.
3. `velody-queue restore backups/<file>` takes `queue.lock`, validates the backup and refuses unless a successful query proves all owned units and children stopped. Durably mark restore in progress before moving `queue.db`, `-wal`, `-shm` and `work/` into a unique `aside-…/`; fsync directories. The marker blocks startup; never initialize an empty queue over it. Keep aside folders for numbering on interruption.
   - Copy to adjacent `queue.db.part`. In rollback journal mode, mark in one transaction: mark outcome-less attempts `lost`, remove slots, delete all news rows and advance `gap_seq` to the discarded high-water. Retain readable newer counters from the aside DB as floors, except that order and news counters at or above the interface limit are reported and skipped. Set snapshot reconciliation pending (9.4) and clear episode protection. For each job keep the max of its stored attempt high-water and numbers in its attempt rows and moved `a<n>` folders. Clear obsolete timers and update versions of changed jobs.
   - Mark restored effect-kind jobs `restored=1` (retry guard, 6.4); leave terminal states unchanged. Put unfinished effect kinds in `uncertain`, retaining known decisions and marking open effects `unknown`. Ask about the whole job (`effect:0`, `restore_question=1`), with a 7-day deadline or earlier existing deadline. His `applied` confirms every effect and closes the open ones as applied; `not_applied` settles the open ones as not applied before the ending rule; dismissal ends `unknown`. Never dispatch from that question. Unfinished work without effects ends `cancelled` on a committed cancel, else `failed` with `lost` if phase exhausted, else `replaced` (1, no news) or `queued`. A restored `queued` job gets a new `age_deadline`, one hour from the restore. Set `ended_at` on terminal outcomes. Restore does not replay missing later admissions.
   - Close and fsync the marked part, rename to `queue.db`, fsync the queue directory, then durably remove the restore marker. After interruption, finish publication if known complete, or repeat marking from the backup, never from unfinished output.
4. `systemctl --user start velody-queue`. The first snapshot reconciles counters and protection. Restored outcomes are in the snapshot, not recreated as old news.

`deploy/roll.py --back` returns to the last recorded version. Across schemas it waits for all jobs that could run (including those awaiting an answer), stops the queue, then checks again. Restore is not a merge: it can requeue unfinished work from the backup and leaves newer job states in `aside-…/`. The roll counts changed or added `(id, state)` pairs before and after waiting and refuses to forget them without `--drop-newer`. It never stops workers; if the restore cannot prove them stopped it refuses. Use the four manual steps above on older releases. A roll that fails after the new queue has changed the database goes back while no job can run on it. With such a job it stays on the new version, reports the failure and records the version for `--back`, but only if stage and gateway are healthy on it. If they are not, it goes back and leaves the queue stopped with its jobs kept.

## 11 Crates, toolchain and CI

Every version and licence below was read on crates.io on 2026-12-27 (`https://crates.io/api/v1/crates/<name>/<version>`, field `license`), the day after the plan's look-up of 2026-12-26; the versions are the newest stable ones there. Where the plan wrote a licence shortly (`MIT` for `serde`, `log`, `env_logger`, `thiserror`, `anyhow`, `hmac`, `sha2`), crates.io gives `MIT OR Apache-2.0`; both are permissive and the string of crates.io stands.

| Role | Chosen | Why | Not chosen | Why not |
|---|---|---|---|---|
| Runtime | `tokio` 1.55.0 (MIT) | `axum` is built on it | `smol` 2.0.2 (Apache-2.0 OR MIT) | `axum` needs tokio |
| HTTP server | `axum` 0.8.9 (MIT) | the epic names Axum | `actix-web` 4.25.0 (MIT OR Apache-2.0) | a second runtime |
| SQLite driver | `rusqlite` 0.44.0 (MIT) with `libsqlite3-sys` 0.41.0 (MIT), feature `bundled` | one writer and no pool; `bundled` compiles SQLite 3.55.0 from the crate (its `sqlite3.h`, `#define SQLITE_VERSION "3.55.0"`, and its README), the same on every machine; no system `libsqlite3` is needed | `sqlx` 0.9.1 (MIT OR Apache-2.0), `diesel` 2.4.1 (MIT OR Apache-2.0) | an async pool and an ORM are not needed for one writer |
| Migrations | own code | a dozen lines: `user_version`, a list of scripts | `rusqlite_migration` 2.9.0 (Apache-2.0) | unneeded |
| Serialization | `serde` 1.0.230, `serde_json` 1.0.157 (MIT OR Apache-2.0) | the standard | `simd-json` 0.19.0 (Apache-2.0 OR MIT) | speed is not needed |
| Logging | `tracing` 0.1.45, `tracing-subscriber` 0.3.24 (MIT) | fields for ids, attempt numbers and codes | `log` 0.4.35, `env_logger` 0.11.13 (MIT OR Apache-2.0) | unstructured |
| Ids | none: `lower(hex(randomblob(16)))` of the bundled SQLite | job ids; order keys come from the gateway | `uuid` 1.30.0 (Apache-2.0 OR MIT), `ulid` 3.0.0 (MIT) | 16 random bytes need no crate; the order of jobs comes from the admission sequence, not from the id |
| Time | `std` | UTC text for deadlines, `Instant` for timers | `jiff` 1.1.1 (Unlicense OR MIT), `chrono` 0.4.46 (MIT OR Apache-2.0) | no calendars: `since` and `until` are dates the gateway parsed |
| Errors | `thiserror` 2.0.24 (MIT OR Apache-2.0) | every failure is a code | `anyhow` 1.0.105 (MIT OR Apache-2.0) | errors map to codes |
| Hashing | `hmac` 0.13.0, `sha2` 0.11.3 (MIT OR Apache-2.0) | HMAC-SHA-256 for the token, SHA-256 for hashes, in Rust | `ring` 0.17.14 (Apache-2.0 AND ISC) | a C build |
| Process control | `tokio`'s `Command` calling `systemd-run` and `systemctl` | the behaviour of these calls was measured on this systemd (4.2, 4.3) | `zbus` 6.9.0 (MIT) | published on 2026-12-26, one day before this document |
| | | | `systemd` 0.11.1 (LGPL-2.1-or-later WITH GCC-exception-2.0) | LGPL is not permissive |
| File lock | `std` `File::try_lock` | one call | `fs4` 1.1.1, `fd-lock` 4.0.4 (MIT OR Apache-2.0) | unneeded |

The plan's note on the bundled SQLite, that 3.55.0 has the WAL-reset fix of 3.51.3, was not checked here; the version was.

**Licence duties.** `LICENSE:1-8` keeps the project itself under personal, non-commercial terms and says that third-party components remain under their own licences, with a pointer to `THIRD_PARTY_NOTICES.md`. So: permissive licences only (MIT, Apache-2.0, ISC, Unlicense); no GPL, LGPL or AGPL. Every chosen crate is listed in `THIRD_PARTY_NOTICES.md` with its name, version and licence text, as `THIRD_PARTY_NOTICES.md:9-14` lists the server-side dependencies now. MIT and ISC want the notice kept; Apache-2.0 wants the notice and a note on changed files, and no crate is changed. The bundled SQLite is public domain: its source says "The author disclaims copyright to this source code" (`sqlite3.h` in the crate). The transitive dependencies are checked in Q2.

**Toolchain.** `backend/queue/rust-toolchain.toml` pins `1.100.1` (installed here: `rustc 1.100.1 (20ddd0171 2026-11-25)`). Edition 2024, as `backend/stage/core/Cargo.toml:4`. A workspace of its own: `backend/stage/core` is a wasm `cdylib` without dependencies (`backend/stage/core/Cargo.toml:8-9`) and is not joined. `Cargo.lock` is committed and every build runs with `--locked`.

**CI.** `.github/workflows/ci.yml` has its Rust steps after the JDK, and the runner is self-hosted (`[self-hosted, linux, x64, velody]`). `cargo` is not on such a runner's `PATH` by default (here it is `~/.cargo/bin/cargo`), so each step exports it first. `Queue service, the two programs` runs `cargo build --locked --bins` in `backend/queue` before `Backend unit tests`, which plays every conversation of `play/` against these programs with `CONTRACT_PLAY_NO_SKIP=1`; elsewhere a machine without them skips the nine conversations of the queue by name (`backend/tests/run.py`, `MAY_BE_LEFT_OUT`). The step `Queue service` then runs `cargo fmt --check`, `cargo clippy --locked -- -D warnings` and `cargo test --locked`, and plays none again.

## 12 Left out, and not known

**Left out on purpose:** priorities among jobs; credentials per device; locks and queues across several machines (one service, one database, one user); workers on other machines; TLS (loopback only); encryption at rest; a Unix socket; exactly-once effects for receivers that take no key (such an effect with an unknown outcome becomes `uncertain`); exclusive use of a GPU's memory.

Before the first strict kind: `confides` in `backend/actions.py` has to cover results of the queue, and swap that lies on disk has to be excluded for strict text.
Before the first kind with an effect, its question is spoken when it begins to ask, and its card shows that a payload goes on below the edge, and keeps line breaks and spaces.

**Not known:**
- The mode of the gateway token file (`backend/podcast_media.py:12` names it; its mode is not set by the code read here).
- Whether this machine's virtual disk flushes on `fsync`: the design asks for `fsync`, it cannot promise what the disk does with it.
- How much memory the voice model needs on GPU 0 beside the image, vector and song services, which share it.
- Whether `PRAGMA user_version` inside a transaction behaves the same in the bundled SQLite 3.55.0 as measured in the system's 3.46.1.
- The plan's note that SQLite 3.55.0 carries the WAL-reset fix of 3.51.3.
- The gateway's words for each outcome; they are the gateway's, and not written here.
- Whether `$INVOCATION_ID` is the same for the three commands of a unit on a systemd older than the 259 measured here.
- What a podcast's worker needs at most in memory; the 12G of 6.1 is the agent's number (`backend/agent_jobs.py:187`).

## 13 Where each criterion is answered

| Criterion | Section |
|---|---|
| Q01 | Status line at the top; this leaf adds only this file |
| Q03a | 3: fifteen states, 28 events, M1–M3, decline and silence |
| Q03b | 2 (fences; commit, then action; the fence link comes first and only prevents); 3 (column "First durable write" of every accepting cell; "Workers raise nothing"); 4.1, 4.5 (the one settle procedure) |
| Q04 | 2 (fences, the trigger, late results, the races); 3 (the `cancelling` rows of M3 keep a late success); 4.5 (every attempt row without an outcome) |
| Q05a | 5: entries 1–73 |
| Q05b | 5, column "Recovery run again"; 4.1 (a number is launched once); 4.2 (the fence and the claim's invocation id); 8.3 (one episode per revision) |
| Q06 | 4.4 (`boot_id`, no answer), 4.6 (degraded, health, operator steps, `ENOSPC`) |
| Q07a | 4.1 (unit names, numbers never reused), 4.4 (strays, looked for before each start) |
| Q07b | 4.2, 4.3 (the exit record of the run that took the claim; success needs three things) |
| Q07c | 4.2 (the fence), 4.4 (stopped), 4.5 (fence, confirm, read, commit); 3 (`launch_unconfirmed`, `never_ran`, `stop_confirmed`) |
| Q18a | 10 ("The place", "Modes", "One writer") |
| Q18b | 10 ("Pragmas") |
| Q18c | 10 ("Migrations", "Backups", "Restore and going back") |
| Q08a | 7: proposal, approval and hash-bound key; M1 approval and M2 start |
| Q08b | 7: ending rule; M1 cancel, M2 age, M3 settlement |
| Q08c | 7: resolve and payload-free question; 3: pill; 6.1: deadline |
| Q09a | 6.1 (three per phase, backoff), 6.4 (classes, user retry, `retry_of` unique) |
| Q09b | 6.1 (every number and its rule; `awaiting_user`) |
| Q10a | 6.2 |
| Q10b | 6.1 (slots, 32), 1 ("A full queue"), 9.2 (429 `queue_full`) |
| Q10c | 6.3 |
| Q11a | 3 (state table, column "Pill") |
| Q11b | 9.5 (first two bullets) |
| Q12 | 9.5 (the beat of 3 s; 10 s without the queue) |
| Q13a | 8.1–8.2: strict files and marker, tmpfs and no core dump; 9.4: cleanup |
| Q13b | 8.1 ("A stored request holds parameters only"), 1 (secret refused) |
| Q13c | 8.2 (the table and "Trace of a marker") |
| Q14a | 6.2 and 9.4: monotonic order; 8.3: save and replay |
| Q14b | 8.3: named episode and retention; 9.4: reconciliation |
| Q16a | 9.1–9.2: limits and eleven operations |
| Q16b | 9.1: derived signing key, proof, Host and Origin, local threat boundary |
| Q16c | 1, 6.4, 7, 9.3–9.4: repeat and conflict rules |
| Q17a | 9.4: transactional snapshot, cursor floor, bounded stream and repeats |
| Q17b | 9.4 (only `told`, and only of an outcome; the snapshot at every start and reconnect); 5 entries 27 to 30 |
| Q22 | 1 (kinds, play and stop never enter), 6.1 (every waiting state's age) |
| Q23a | 1 ("Match and replacement, in one transaction"), 3 (`merge`, `replace`), 5 entries 3 to 5 |
| Q23b | 1 ("What never changes"), 3 (`merge` and `replace` on states past waiting), 9.2 (the answer) |
| Q19a | 11 (the table: eleven roles, chosen and not chosen) |
| Q19b | 11 (versions, SPDX, the date, "Licence duties", "Toolchain", "CI") |
| Q21 | 9.1 (address), 9.6 (`SIGTERM`) |
