# Phone tasks (D1, #439)

**Proposal only.** The [phone line](../backend/contracts/phone/README.md) at `b37d3f1` has no such exchange. Its schemas close both directions: `hello.wake` is false, `hello.navigation` is true if present, and `welcome.features` has a closed set of values. Leave them, the versions, voice controls and PCM alone. `WireCodec.decodeServerEvent` dropping an unknown type is not agreement. No task rides on cast (#359).

## Who may ask

A client principal P asks the gateway G to act on one enrolled phone D. Require a protected, authenticated client link and a server-verified WSS connection with a distinct client certificate for D. G authenticates P and checks the grant for **P, D and operation** before looking up a task, routing, cancelling or revealing anything. D checks that same mapping against a local, revocable user grant. Bind one principal and device to the live socket and a fresh generation `g`. A principal handle on the wire only identifies the grant to check.

Plain WS, a shared query token, a trusted network, `hello.device`, `welcome.session` and the newest socket with a matching name do not establish this binding. Ambiguous or unauthorized targets get the same local `unavailable` as an absent target: no probe, effect, existence hint, identifier, status or cached answer. Never fall back to another phone.

## Opt in on each connection

On `/v1/voice` an opted-in phone may offer the WebSocket subprotocol `velody.tasks.1`; only exact selection on the protected connection permits task negotiation. This is an extension revision, not an app or gateway version test. Keep `welcome`, `mode` and `hello` unchanged. After those, G offers one capability; D explicitly accepts it; G confirms the match. G sends commands only after receiving acceptance and sending ready. D requires ready first, on that socket, in order. No inferred, remembered or partial agreement.

| Phone | Gateway | Permitted exchange |
|---|---|---|
| Legacy | Legacy | Voice only. |
| Legacy | New | No subprotocol offer; G sends no extension frames. |
| New | Legacy | No selection; D sends no extension frames. |
| New | New, disabled or different revision | No common selection; voice only. |
| New | New, selected but missing grant, capability, acceptance or ready | Stop negotiation; no command, result or cancel. Voice continues. |
| New | New, authorized and agreed | Only the selected operation for this binding. |

If an upgrade rejects the optional offer, reconnect for ordinary voice only. Never probe by sending a command. Ignore unsolicited task traffic without answering it.

## Proposed text frames

Each row requires `type` as named, `v` equal to 1 and `g`, plus exactly the listed fields. One flat JSON object, at most 1,024 UTF-8 bytes. Reject duplicate member names, extra or missing fields, coercions, unrecognized values and wrong directions before dispatch. `g`, `principal`, `window` and `request` are opaque 128-bit handles (32 lowercase hex digits); `step` is an integer 1–64.

| Type | Caller → receiver | Additional fields and meaning |
|---|---|---|
| `task_offer` | G → D | `principal`, `cap` = `activate` |
| `task_accept` | D → G | `cap`, `window` minted for the current unlocked foreground window and its approved controls |
| `task_ready` | G → D | Echo `cap`, `window` exactly |
| `task_command` | G → D | `request`, `step`, `window`, `op` = `activate`, `slot` = 1 or 2, `issued_ms`, `expires_ms` |
| `task_cancel` | G → D | `request`, `step` of the outstanding command; no new deadline |
| `task_result` | D → G | `request`, `step`, `status` = `applied`, `cancelled`, `refused` or `unknown` only; one terminal receipt at most |

`unavailable` and `not_sent` are local conclusions only, never wire statuses. Neither can stand in for a missing receipt.

Here `activate` addresses a locally approved button in a synthetic window, not arbitrary coordinates, text, scripts or intents. D keeps the mapping and evidence local. Never send screen contents, accessibility trees, screenshots, credentials or free-form errors. Only the originating authorized client may receive the terminal code. No task data in logs, analytics, prompts, stage traffic or persistent queues.

## One step, at most one effect

- **Time:** G fixes `issued_ms` and `expires_ms` at first issue. Both peers use integer Unix UTC milliseconds in `0..9007199254740991` inclusive for timestamps and `now_ms`. Reject out-of-range inputs and use checked arithmetic throughout, including monotonic deadlines; refuse overflow or underflow, never wrap or clamp. Require `0 < expires_ms - issued_ms <= 5000` and trusted clocks within 250 ms of each other. At both ends require `issued_ms <= now_ms + 250 < expires_ms`. On first sight also cap remaining time at `expires_ms - now_ms - 250` on a monotonic clock including sleep. Neither limit can move later. Unknown skew, clock discontinuity or either limit reached closes the step; no grace or refresh on duplicates.
- **Identity:** Key by authenticated P, D, socket generation, request and step. G allocates a fresh request per intent. Register each command before scheduling it. Keep the original fields and terminal marker in memory on both ends for the generation, one step in flight, at most 64 keys; refuse overflow, never evict to make room. Identical repeats do nothing. Reject changed fields under the same key, including changed expiry, without replacing or answering for the original. Ignore stray, repeated or conflicting cancels and results; only the first valid terminal result counts.
- **Sequence:** Start at step 1. Only after `applied` may G send the next consecutive step, and D must have confirmed the previous effect. Cancel, correction, Stop, refusal or an unknown outcome (including a missing receipt) closes the request to all later steps. Enforce this at each end as soon as known, even if a late receipt confirms an effect. Never reopen the request.
- **Commit:** Serialize cancellation, correction, Stop, revocation and loss with the last check at irreversible dispatch on D. Recheck the live binding, consent, permissions, negotiated operation, exact window and control, deadline and pending state there, not just on enqueue. Check authority and freshness again at result release and before G forwards it. A stale window, lock, Stop or revoked access fences pending work and suppresses further disclosure. A correction cancels outstanding work and stops later steps; it cannot edit an existing step.
- **Evidence:** A queued send, command arrival or cancel request proves no outcome. `cancelled` means cancellation won before dispatch; `refused` means a verified pre-dispatch refusal under a still-valid grant. Both mean zero effects. `applied` requires observation of the specific effect attributable to this step, not merely OS acceptance. Otherwise report `unknown` if still authorized. A late cancel cannot undo dispatch or change its result. Without a valid receipt after possible dispatch the client knows only `unknown`, never zero. No retry or rollback promise.
- **Loss:** Invalidate the generation on first observed loss or replacement, **before backoff**. Fence queued callbacks, discard pending work and receipts, and reject old frames even during reconnect. A new connection starts disabled with fresh negotiation and handles. No UI replay on reconnect or restart, even under a new key. A further attempt needs new user intent and a fresh observation.

## Synthetic conversations

Each case is independent and ordered. A and B both call themselves `Reed`; P has rights only on A, Q only on B. `link` abbreviates the first four events of success, `cmd` its delivered command, `cancel` the cancel below. `commit` is irreversible dispatch; `effect` is one actual button activation. `result:X` means delivery through G to P. Times are relative to issue. `effects` is the observer's actual count for the attempted step, **not** a client assertion. `client_known` is P's conclusion; `disclosures` lists all task data released to P, excluding local unavailability or inference from silence. The trace observer's events and private link handles are never disclosed to P.

```json
[
  {"case":"success","events":[
    "A and G verify binding for P, select velody.tasks.1, finish voice opening",
    {"type":"task_offer","v":1,"g":"11111111111111111111111111111111","principal":"22222222222222222222222222222222","cap":"activate"},
    {"type":"task_accept","v":1,"g":"11111111111111111111111111111111","cap":"activate","window":"33333333333333333333333333333333"},
    {"type":"task_ready","v":1,"g":"11111111111111111111111111111111","cap":"activate","window":"33333333333333333333333333333333"},
    {"type":"task_command","v":1,"g":"11111111111111111111111111111111","request":"44444444444444444444444444444444","step":1,"window":"33333333333333333333333333333333","op":"activate","slot":1,"issued_ms":2000000000000,"expires_ms":2000000005000},
    "commit","effect","A observes the step's marker change",
    {"type":"task_result","v":1,"g":"11111111111111111111111111111111","request":"44444444444444444444444444444444","step":1,"status":"applied"},"G forwards status to P"
  ],"effects":1,"client_known":"applied","disclosures":["applied"]},
  {"case":"both legacy","events":["legacy A opens legacy G","voice only"],"effects":0,"client_known":"unavailable","disclosures":[]},
  {"case":"legacy phone","events":["legacy A opens new G","no offer","voice only"],"effects":0,"client_known":"unavailable","disclosures":[]},
  {"case":"legacy gateway","events":["new A offers extension to legacy G","no selection","voice only"],"effects":0,"client_known":"unavailable","disclosures":[]},
  {"case":"revision mismatch","events":["A offers revision 1","G supports only 2","voice only"],"effects":0,"client_known":"unavailable","disclosures":[]},
  {"case":"missing capability","events":["select revision 1","G offers activate","A lacks activate","no accept or ready","voice continues"],"effects":0,"client_known":"unavailable","disclosures":[]},
  {"case":"shared credential","events":["voice opens with shared token only","no authenticated device binding","no selection"],"effects":0,"client_known":"unavailable","disclosures":[]},
  {"case":"same name, wrong principal","events":["link","Q has a private task on B with matching request and step","P targets B for command, cancel and result lookup","G denies each before lookup or routing","B's status goes only to Q"],"effects":0,"client_known":"unavailable","disclosures":[]},
  {"case":"stale window","events":["link","cmd","focus changes before commit","A blocks dispatch and release","timeout"],"effects":0,"client_known":"unknown","disclosures":[]},
  {"case":"access revoked","events":["link","cmd","local permission revoked","queued commit blocked","timeout"],"effects":0,"client_known":"unknown","disclosures":[]},
  {"case":"revoked before disclosure","events":["link","cmd","commit","effect","G receives applied","P's grant revoked","G suppresses forwarding","timeout"],"effects":1,"client_known":"unknown","disclosures":[]},
  {"case":"loss during backoff","events":["link","cmd","socket lost, generation invalidated","backoff begins","old callback tries commit before reopen","blocked"],"effects":0,"client_known":"unknown","disclosures":[]},
  {"case":"duplicate","events":["link","cmd","cmd","commit","effect","result:applied","cmd","duplicate receipt ignored"],"effects":1,"client_known":"applied","disclosures":["applied"]},
  {"case":"conflict","events":["link","cmd","same key with slot changed to 2 rejected","original slot 1 commits","effect","result:applied"],"effects":1,"client_known":"applied","disclosures":["applied"]},
  {"case":"65th key","events":["link","64 distinct keys retained, none pending","G refuses a 65th distinct key before send","no eviction"],"effects":0,"client_known":"not_sent","disclosures":[]},
  {"case":"verified refusal","events":["link","cmd","A finds approved button disabled before dispatch","result:refused"],"effects":0,"client_known":"refused","disclosures":["refused"]},
  {"case":"invalid wire status","events":["link","cmd","commit","effect","receipt with only status changed to unavailable rejected","timeout"],"effects":1,"client_known":"unknown","disclosures":[]},
  {"case":"invalid slot","events":["link","cmd with only slot changed to 3","A rejects before scheduling","timeout"],"effects":0,"client_known":"unknown","disclosures":[]},
  {"case":"expiry","events":["link","cmd","at +4700 ms same key with later expiry rejected","at +4750 ms commit blocked","timeout"],"effects":0,"client_known":"unknown","disclosures":[]},
  {"case":"untrusted clock","events":["link","G cannot bound skew","G withholds command"],"effects":0,"client_known":"not_sent","disclosures":[]},
  {"case":"time overflow","events":["link","G computes expiry from 9007199254740990 plus 5000 ms","outside common range, no send"],"effects":0,"client_known":"not_sent","disclosures":[]},
  {"case":"cancel wins","events":["link","cmd",
    {"type":"task_cancel","v":1,"g":"11111111111111111111111111111111","request":"44444444444444444444444444444444","step":1},
    "commit blocked","result:cancelled","same request step 2 blocked"
  ],"effects":0,"client_known":"cancelled","disclosures":["cancelled"]},
  {"case":"commit wins","events":["link","cmd","commit","effect","cancel","result:applied","same request step 2 blocked despite applied"],"effects":1,"client_known":"applied","disclosures":["applied"]},
  {"case":"correction","events":["link","cmd","P corrects the intent","cancel","commit blocked","result:cancelled","same request step 2 blocked"],"effects":0,"client_known":"cancelled","disclosures":["cancelled"]},
  {"case":"unknown stops request","events":["link","cmd","commit","effect","A cannot verify the effect","result:unknown","same request step 2 blocked"],"effects":1,"client_known":"unknown","disclosures":["unknown"]},
  {"case":"cancel wins, receipt lost","events":["link","cmd","cancel","commit blocked","cancelled receipt lost","no retry"],"effects":0,"client_known":"unknown","disclosures":[]},
  {"case":"commit wins, receipt lost","events":["link","cmd","commit","effect","cancel","applied receipt lost","no retry or rollback"],"effects":1,"client_known":"unknown","disclosures":[]},
  {"case":"reconnect","events":["link","cmd","commit","effect","loss before receipt","reopen disabled","negotiate fresh generation","old command, cancel and result rejected","no replay"],"effects":1,"client_known":"unknown","disclosures":[]}
]
```

## What blocks D2 (#440)

Obtain Android and Rust owner review of this exchange, including device enrollment, revocation, clock bounds, effect evidence and both mixed pairs. At replacement of `voice_gateway`, `actions` and `agent_jobs`, agree with #370's owner on a pinned Rust parity revision and the deployed compatibility baseline. Neither this draft nor the present Python implementation is that approval. Revisit #334 with the queue owner for durable report generation only, never for interactive steps.

Only then propose additive phone schemas, examples and ordered conversation tests on a separate feature branch, not `feat/rust`. Record exact files and revisions, contract lint, Python/Rust example agreement including single-field refusals, compatibility against the pinned baseline, and sanitized mixed-peer and race results. No temporary Python path or change to parity tests.
