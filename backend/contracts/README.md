# Contracts

The schemas in this directory decide what each side may send. When prose differs, the schema decides. The prose is the module docstring of backend/protocol.py (`backend/protocol.py:1-83` (`protocol`)) and `docs/cuestream-contract.md`. Two tools in this directory check the schemas and the examples: `check.py` in Python with the modes `examples`, `lint` and `compat`, and `checker/` in Rust with `examples`. `lines.json` holds the lines for the tools: per line the side that lags (`older`), per direction its kind, sender and receiver.

## Where

| Line | Port and path | Schema files | Code of each side | Who lags |
|---|---|---|---|---|
| phone | 8121, `/v1/voice` | `phone/gateway-to-phone.schema.json`, `phone/phone-to-gateway.schema.json` | App: `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt`; gateway: `backend/voice_gateway.py` | phone |
| stage-control | 8122, `/control` | `stage-control/gateway-to-stage.schema.json`, `stage-control/stage-to-gateway.schema.json` | Gateway: `backend/stage_link.py`; stage: `backend/stage/director.py` | gateway |
| stage-page | 8122, `/ws` | `stage-page/page-to-stage.schema.json`, `stage-page/stage-to-page.schema.json` | Page: `backend/stage/web/stage.js`; stage: `backend/stage/director.py` | page |
| bridge | 8120, HTTP | `bridge/exchange.schema.json` | Bridge: `backend/native/velody-bridge/src/http.rs`; caller: the client | client |
| queue | 8123, HTTP | `queue/exchange.schema.json` | Caller: `backend/` (the gateway); queue: `backend/queue/` | gateway |
| queue-worker | the attempt folder's files | `queue-worker/order.schema.json`, `queue-worker/records.schema.json` | Queue: `backend/queue/src/launch.rs`, `backend/queue/src/settle.rs`; worker: the program of the kind | worker |
| cast | 8122, `/cast` and `GET /casting` | `cast/sender-to-stage.schema.json`, `cast/stage-to-sender.schema.json`, `cast/receiver-to-stage.schema.json`, `cast/stage-to-receiver.schema.json`, `cast/casting.schema.json` | App: `app/src/main/java/io/github/yhzion/velody/cast/CastCodec.kt`; stage: `backend/stage/cast.py`; receiver: the presentation, outside this repository | client (the phone or the receiver) |
| page-app | inside the app, `window.velody` and `velodyNative` | `page-app/page-to-app.schema.json`, `page-app/app-to-page.schema.json` | Page: `backend/stage/web/stage.js`; app: `app/src/main/java/io/github/yhzion/velody/ui/StageLink.kt` | app |

The README of each line says who may open it, in what order messages come, who sends and reads each one, what happens when it breaks, and where the two ends differ today. The camera on a way (`backend/stage/eyes.py`, `/eyes`) is a line of binary frames from the app to the stage, with no contract either: each is 4 bytes big-endian length, a JSON head `{"focal","turn"}` and a JPEG.

## Field lists

Run `python3 guards/ci_scope.py fields` from the repository root for the Markdown field index. CI saves it as `fields.md` in the `contracts` artifact. It reads `lines.json` and walks each direction schema, including nested objects, arrays and alternatives. Each row gives a schema pointer, its local `required` list and its other properties. A branch's requirements apply only in that branch; an `if` tests a shape, it does not declare fields. Read descriptions and conditions in the schema for absence and defaults. Keep the sender and reader locations and the meaning in prose, not a second field index or a copy of the examples.

## Form

JSON Schema 2020-12, one file per direction. A message is one `$def`: `type: object`, `properties.type.const`, `required`, `additionalProperties: false`. The root is `oneOf` of `{"$ref": "#/$defs/NAME"}`, each `$def` once, under `unevaluatedProperties: false`. A bridge or queue route contracts a request and its response as one exchange document. A direction of the kind `files` contracts the contents of files: its `$defs` are those contents, each an object without a `type`. Every object that has `properties` is closed with `additionalProperties: false`, at any depth; an object without `properties` is a map and stays open; under `if` a node with `properties` is neither closed nor described, for a condition describes no object. `$ref` stays in its file and out of a circle. `format` is not used. A `pattern` is `^`, then pieces, then `$`: a piece is a letter, a digit, one of `/ _ - : ,` or a blank, a backslash before one of `. / - + * ? ( ) [ ] { } | ^ $`, a dot, or a class `[...]` or `[^...]` of letters, digits, ranges of small letters, of capitals or of digits and `/ _ . :`, with `-` only last; after a piece at most one of `+ * ?`, `{n}` or `{n,m}` with n and m under 10000. No group and no alternation, which `enum` says, and `multipleOf` takes a whole number: `lint` refuses every other form, for the two validators read those differently. A union of shapes under one `type` is written with `oneOf` over lists of `required`, without `properties` inside, for example `{"oneOf": [{"required": ["on"]}, {"required": ["do"]}]}`. `binary` stands only at the root of a direction schema. `msg` puts `type` first (`backend/protocol.py:110-111` (`msg`)).

Keywords: `$schema` `$comment` `title` `description` `default` `type` `properties` `required` `additionalProperties` `items` `prefixItems` `minItems` `maxItems` `uniqueItems` `enum` `const` `oneOf` `anyOf` `allOf` `not` `if` `then` `else` `minimum` `maximum` `exclusiveMinimum` `exclusiveMaximum` `multipleOf` `minLength` `maxLength` `pattern` `minProperties` `contains` `propertyNames` `dependentRequired` `$defs` `$ref` `unevaluatedProperties`

## Optional and unknown fields

`required` means the sender always sends the field. An optional field says in its `description` when it is absent and what the receiver does then; `lint` refuses one without it. A field or `type` outside the contract is forbidden to a sender and ignored by a receiver. Every receiver drops it today: the app (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:123-189` (`WireCodec.decodeServerEvent`)), the gateway on the phone line (`backend/voice_gateway.py:2098-2161` (`PhoneSession.on_control`)) and on the stage line (`backend/stage_link.py:272-292` (`StageLink._read`)), the stage for the gateway (`backend/stage/director.py:974-1046` (`control_link`)) and for a page (`backend/stage/director.py:889-940` (`page_link`)), and the page (`backend/stage/web/stage.js:3025-3124` (`takeIn`)). No side validates on the wire today: nothing under `backend/` but `backend/contracts/check.py` imports `jsonschema`.

## Binary audio

The frames of the `cast` line are pictures and sound of another form; `cast/README.md` says them byte by byte. The rest of this section is about the phone line.

PCM16 little-endian, mono, 24 kHz, both ways: phone to gateway (`backend/protocol.py:11-12` (`protocol`)) and gateway to phone (`backend/protocol.py:46` (`protocol`)). A direction schema states it in a root keyword `binary`, which `common/binary.schema.json` contracts. A frame holds a whole number of samples: that is the only property of a frame the tools check. They cannot check the sample rate, the channel count or the sample values of a frame. An odd frame today: from the phone it ends the session (`backend/voice_gateway.py:2190-2191` (`PhoneSession.run`)), through `backend/voice_gateway.py:1315` (`PhoneSession.on_audio`) and `backend/haru_realtime.py:58-59` (`pcm16_to_f32`); to the phone the app ignores the last byte (`app/src/main/java/io/github/yhzion/velody/voice/AudioMath.kt:80-90` (`AudioMath.bytesToShorts`)) and drops a frame under 2 bytes (`app/src/main/java/io/github/yhzion/velody/voice/DuplexAudio.kt:949-956` (`DuplexAudio.feedPlayback`)).

## An older side with a newer one

Who lags stands in `lines.json`. The phone on `phone` is updated by hand and says its version in `hello` (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:47` (`WireCodec.hello`)), which nothing reads. The gateway on `stage-control` and `queue` and the client on `bridge` lag because a roll restarts the bridge, then the queue, then the stage, then the gateway (`deploy/roll.py:64` (`ORDER`)). The page on `stage-page` loads new files only when nobody would notice (`backend/stage/web/stage.js:2908-2912` (`compare`)).

Free: a new `type` or route; a new optional field; a new field the sender always sends, where the older side receives. Breaking: a `type`, field or route gone or renamed; a field's type changed; a new value of a closed set (the app shows IDLE for a value it does not know: `app/src/main/java/io/github/yhzion/velody/voice/Contract.kt:16-22` (`VoiceState.of`)); a changed meaning; a field the receiver now requires, where the older side sends. Nothing is gated today: `app_version` is described at `backend/protocol.py:13` (`protocol`) and nothing reads it. A gated change needs code and a test of its own.

The owner can accept a break that harms nobody. `guards/contract_accepted.json` names the release it is accepted for, each example and the place that breaks, and why; `ci_scope.py compat` then reports it as accepted. The list says nothing once a later release is the older side, and an entry that does not break as listed fails the check. Only the owner adds to it.

## Limits

The largest message of each line: 8121 is 4 MiB (`backend/voice_gateway.py:2262-2263` (`Gateway.serve`)); 8122 is 4 MiB (`backend/stage/director.py:1254-1258` (`main`)); the gateway's client on `/control` takes 16 MiB (`backend/stage_link.py:222-226` (`StageLink._run`)); the bridge reads no POST body above 1 MiB (`backend/native/velody-bridge/src/http.rs`, `answer`). A valid example stays under the limit of its line.

## Examples

Every valid example is a message or exchange the code sends or answers today, or, where nobody sends one, the shape its reader takes. All texts are made up. Where each message is built stands in the README of its line.

`examples` asks of names and edits: each example file is named, in ASCII, `NAME-valid.json`, `NAME-valid-*.json`, `NAME-invalid-*.json` or `NAME-valid.pcm` / `NAME-valid-*.pcm` / `NAME-invalid-*.pcm`, with `NAME` a `$def` of its direction (a frame takes any `NAME`); each `$def` has a valid and a refused example, and a direction with `binary` has a valid and a refused frame. A refused JSON example differs from a `-valid` example of the same `NAME` in exactly one JSON path, counted key by key and index by index, and the refused line names that path.

## How to check

Run `lint` first. It reads strictly, the examples too, all that the Rust tool reads: a key twice in one object, a lone surrogate, a float out of range, nesting deeper than 127 and a file name that is not ASCII fail. Rust compiles a schema when it loads it and answers `examples` alone. On a tree `lint` refuses, the Python verdict decides.

Use the `contracts` artifact from CI's existing comparison at the checked commit: `examples-python.txt`, `examples-rust.txt`, `examples.diff` and `examples-exits.txt`. Both checkers and the diff must succeed. Equal output is evidence about these examples only. Check intent with the sender and reader, missing cases against the product, and clocks, ordering and concurrency with separate behavioral tests. Two validators can agree on the wrong contract.

`compat.txt` is a separate result. `python3 guards/ci_scope.py compat` uses the highest version-sorted local release tag merged into `HEAD`, excluding tags on `HEAD`. It records the tag, commit and directions, then asks `check.py compat OLD NEW ROOT` with **today's** `lines.json` in ROOT. Only directions also present in OLD participate. An older sender's valid messages are tried strictly against the new schema; an older receiver sees new valid messages with unknown fields allowed. Exchanges test released requests and new responses. This also checks for lost definitions and changed binary descriptors. An absent direction or an example never supplied was not exercised.

Before a tag has direction schemas the release comparison is **skipped** and the small `rules/compat/released` fixture is checked instead. That fixture is not release evidence. Missing release history, unusable published schemas or a failing comparison fail the check. See `ci-results` for the separate example, field, release and fixture outcomes, including omissions.

One difference is kept, measured on 2026-12-27 with a copy of this directory: a string with a line break, under `$` and `.`. Python's `re` reads `$` also before one trailing line break, and its `.` matches every character but a line feed; the Rust crate reads a `pattern` as JavaScript does: `$` only at the end of the string, `.` matching no line break. Measured on `steer`'s `do`: pattern `^a$` on `a\n` gives Python `ok`, Rust `FAIL`; pattern `^a.c$` on `a\rc` and on `a\u2028c` gives Python `ok`, Rust `FAIL`; on `a\nc` both refuse. Keep strings with a line break out of the schemas and the examples; the fuzz of the two tools does.

Python: `python3 backend/contracts/check.py examples`, `python3 backend/contracts/check.py lint`, `python3 backend/contracts/check.py compat OLD [NEW [ROOT]]`. Rust: `cargo run --locked --quiet --manifest-path backend/contracts/checker/Cargo.toml -- examples`. NEW and ROOT default to the directory of the tool. Both print one line per decision, `ok`, `refused` or `FAIL`, and end with counts; `compat` prefixes its paths with `released:` and `new:`. Exit 0 when nothing failed, else 1; `compat` without OLD prints its usage line and exits 2.

## Play

`play/` holds conversations that are played to a server at an address, the same to the current server and to the one that shall replace it: `python3 backend/contracts/play ADDRESS LINE FILE --token T`. They ask for what a schema cannot say: order, answers, what a returning line is told. `backend/tests/test_contract_play.py` plays them to the Python gateway and stage, the Rust bridge and the queue. `play/README.md` has the form and what a server must be started with.

## How to change

1. Read the shape where the code builds the message and where the other side reads it. Change the schema and its examples, keeping every valid example under the limit of its line. A new `type` also takes a valid and an invalid example and its row in the README of its line.
2. Run `python3 backend/contracts/check.py examples` and `python3 backend/contracts/check.py lint`. `refused` is the right answer for an `-invalid` example; only `FAIL` is a failure.
3. Run the Rust tool: `cargo run --locked --quiet --manifest-path backend/contracts/checker/Cargo.toml -- examples`, and compare its lines with the Python `examples` lines by `diff`.
4. Run `python3 backend/tests/run.py test_contracts test_contract_play` and the tests of what you changed: every message that a test makes the servers send is judged too, in any test file.
5. A message that the product sends is never excused: it gets its `$def`. Where a test makes up a message and leaves fields out, complete the test's message. `backend/tests/contract_excused.json` is only for a test that needs a broken message.
6. The tests find by themselves what any file directly in `backend/` sends. A new file in `backend/stage/` that speaks to a page or to the gateway is added to `STAGE_FILES` in `backend/tests/test_contracts.py` and to `PLACES` in `backend/tests/contract_messages.py`.
7. Run `python3 guards/ci_scope.py fields` and inspect the changed shapes. Use `python3 guards/ci_scope.py compat` for the previous release; use `check.py compat OLD` with an explicit contract directory to investigate another baseline.
8. Name a breaking or gated change as such in the request that brings it, with the baseline and `compat` result.

## Choice

| Choice | Why |
|---|---|
| JSON Schema 2020-12 (chosen) | The root `unevaluatedProperties` sees through `oneOf` and `$ref`. Measured 2026-12-27: in draft 07 a root `additionalProperties: false` rejects a valid message. |
| OpenAPI 3.1 | Not taken (2026-12-27). It contracts HTTP operations; the phone and stage lines are WebSocket messages, not HTTP. The bridge and queue routes alone are HTTP, and exchange documents cover them. |
| A binary interface language (Protocol Buffers) | Not taken (2026-12-27). The code sends JSON text frames and PCM frames only; no binary interface language is used in `backend` or `app`. |
| Types of one language | Not taken (2026-12-27). The receivers are Kotlin and JavaScript as well as Python and Rust; one language's types would not check the others. |
| Today's prose in `protocol.py` | Not taken (2026-12-27). Prose is not machine-checkable; the tools cannot refuse a message from a paragraph. |
