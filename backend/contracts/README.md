# Contracts

The schemas in this directory decide what each side may send. When prose differs, the schema decides. The prose is the module docstring of backend/protocol.py (`backend/protocol.py:1-83` (`protocol`)) and `docs/cuestream-contract.md`. Two tools in this directory check the schemas and the examples: `check.py` in Python with the modes `examples`, `lint` and `compat`, and `checker/` in Rust with `examples`. `lines.json` holds the lines for the tools: per line the side that lags (`older`), per direction its kind, sender and receiver.

## Where

| Line | Port and path | Schema files | Code of each side | Who lags |
|---|---|---|---|---|
| phone | 8121, `/v1/voice` | `phone/gateway-to-phone.schema.json`, `phone/phone-to-gateway.schema.json` | App: `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt`; gateway: `backend/voice_gateway.py` | phone |
| stage-control | 8122, `/control` | `stage-control/gateway-to-stage.schema.json`, `stage-control/stage-to-gateway.schema.json` | Gateway: `backend/stage_link.py`; stage: `backend/stage/director.py` | gateway |
| stage-page | 8122, `/ws` | `stage-page/page-to-stage.schema.json`, `stage-page/stage-to-page.schema.json` | Page: `backend/stage/web/stage.js`; stage: `backend/stage/director.py` | page |
| bridge | 8120, HTTP | `bridge/exchange.schema.json` | Bridge: `backend/server.py`; caller: the client | client |

## Form

JSON Schema 2020-12, one file per direction. A message is one `$def`: `type: object`, `properties.type.const`, `required`, `additionalProperties: false`. The root is `oneOf` of `{"$ref": "#/$defs/NAME"}`, each `$def` once, under `unevaluatedProperties: false`. A bridge route contracts an exchange as one document, `{"request": {"method", "path", "query", "headers", "body"}, "response": {"status", "headers", "body"}}`; its `$def` requires `request` and `response`. Every object that has `properties` is closed with `additionalProperties: false`, at any depth; an object without `properties` is a map and stays open; under `if` a node with `properties` is neither closed nor described, for a condition describes no object. `$ref` stays in its file and out of a circle. `format` is not used. A `pattern` is `^`, then pieces, then `$`: a piece is a letter, a digit, one of `/ _ - : ,` or a blank, a backslash before one of `. / - + * ? ( ) [ ] { } | ^ $`, a dot, or a class `[...]` or `[^...]` of letters, digits, ranges of small letters, of capitals or of digits and `/ _ . :`, with `-` only last; after a piece at most one of `+ * ?`, `{n}` or `{n,m}` with n and m under 10000. No group and no alternation, which `enum` says, and `multipleOf` takes a whole number: `lint` refuses every other form, for the two validators read those differently. A union of shapes under one `type` is written with `oneOf` over lists of `required`, without `properties` inside, for example `{"oneOf": [{"required": ["on"]}, {"required": ["do"]}]}`. `binary` stands only at the root of a direction schema. `msg` puts `type` first (`backend/protocol.py:109-110` (`msg`)).

Keywords: `$schema` `$comment` `title` `description` `default` `type` `properties` `required` `additionalProperties` `items` `prefixItems` `minItems` `maxItems` `uniqueItems` `enum` `const` `oneOf` `anyOf` `allOf` `not` `if` `then` `else` `minimum` `maximum` `exclusiveMinimum` `exclusiveMaximum` `multipleOf` `minLength` `maxLength` `pattern` `minProperties` `contains` `propertyNames` `dependentRequired` `$defs` `$ref` `unevaluatedProperties`

## Optional and unknown fields

`required` means the sender always sends the field. An optional field says in its `description` when it is absent and what the receiver does then; `lint` refuses one without it. A field or `type` outside the contract is forbidden to a sender and ignored by a receiver. Every receiver drops it today: the app (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:120-184` (`WireCodec.decodeServerEvent`)), the gateway on the phone line (`backend/voice_gateway.py:2078-2141` (`PhoneSession.on_control`)) and on the stage line (`backend/stage_link.py:272-292` (`StageLink._read`)), the stage for the gateway (`backend/stage/director.py:960-1032` (`control_link`)) and for a page (`backend/stage/director.py:875-926` (`page_link`)), and the page (`backend/stage/web/stage.js:3025-3124` (`takeIn`)). No side validates on the wire today: nothing under `backend/` but `backend/contracts/check.py` imports `jsonschema`.

## Binary audio

PCM16 little-endian, mono, 24 kHz, both ways: phone to gateway (`backend/protocol.py:11-12` (`protocol`)) and gateway to phone (`backend/protocol.py:46` (`protocol`)). A direction schema states it in a root keyword `binary`, which `common/binary.schema.json` contracts. A frame holds a whole number of samples: that is the only property of a frame the tools check. They cannot check the sample rate, the channel count or the sample values of a frame. An odd frame today: from the phone it ends the session (`backend/voice_gateway.py:2170-2171` (`PhoneSession.run`)), through `backend/voice_gateway.py:1308` (`PhoneSession.on_audio`) and `backend/haru_realtime.py:58-59` (`pcm16_to_f32`); to the phone the app ignores the last byte (`app/src/main/java/io/github/yhzion/velody/voice/AudioMath.kt:80-90` (`AudioMath.bytesToShorts`)) and drops a frame under 2 bytes (`app/src/main/java/io/github/yhzion/velody/voice/DuplexAudio.kt:732-739` (`DuplexAudio.feedPlayback`)).

## An older side with a newer one

Who lags stands in `lines.json`. The phone on `phone` is updated by hand and says its version in `hello` (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:44` (`WireCodec.hello`)), which nothing reads. The gateway on `stage-control` and the client on `bridge` lag because a roll restarts the bridge, then the stage, then the gateway (`deploy/roll.py:28` (`ORDER`)). The page on `stage-page` loads new files only when nobody would notice (`backend/stage/web/stage.js:2908-2912` (`compare`)).

Free: a new `type` or route; a new optional field; a new field the sender always sends, where the older side receives. Breaking: a `type`, field or route gone or renamed; a field's type changed; a new value of a closed set (the app shows IDLE for a value it does not know: `app/src/main/java/io/github/yhzion/velody/voice/Contract.kt:16-22` (`VoiceState.of`)); a changed meaning; a field the receiver now requires, where the older side sends. Nothing is gated today: `app_version` is described at `backend/protocol.py:13` (`protocol`) and nothing reads it. A gated change needs code and a test of its own.

## Limits

The largest message of each line: 8121 is 4 MiB (`backend/voice_gateway.py:2242-2243` (`Gateway.serve`)); 8122 is 4 MiB (`backend/stage/director.py:1240-1244` (`main`)); the gateway's client on `/control` takes 16 MiB (`backend/stage_link.py:222-226` (`StageLink._run`)); the bridge reads no POST body above 1 MiB (`backend/server.py:124-126` (`Handler.do_POST`)). A valid example stays under the limit of its line.

## Examples

Every valid example is a message or exchange the code sends or answers today. All texts are made up.

`examples` asks of names and edits: each example file is named, in ASCII, `NAME-valid.json`, `NAME-valid-*.json`, `NAME-invalid-*.json` or `NAME-valid.pcm` / `NAME-valid-*.pcm` / `NAME-invalid-*.pcm`, with `NAME` a `$def` of its direction (a frame takes any `NAME`); each `$def` has a valid and a refused example, and a direction with `binary` has a valid and a refused frame. A refused JSON example differs from a `-valid` example of the same `NAME` in exactly one JSON path, counted key by key and index by index, and the refused line names that path.

| Example | Sent or answered at |
|---|---|
| `welcome-valid.json` | `backend/voice_gateway.py:2158` (`PhoneSession.run`) |
| `state-valid.json` | `backend/voice_gateway.py:628` (`PhoneSession.set_state`) |
| `audio-valid.pcm` (gateway to phone) | `backend/voice_gateway.py:572-578` (`PhoneSession.send_audio`) |
| `hello-valid.json` | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:34-56` (`WireCodec.hello`) |
| `ping-valid.json` | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:116` (`WireCodec.ping`) |
| `audio-valid.pcm` (phone to gateway) | `app/src/main/java/io/github/yhzion/velody/voice/VoiceSocket.kt:176-179` (`VoiceSocket.sendBinary`) |
| `card_away-valid.json` | `backend/stage_link.py:179-181` (`StageLink.card_away`) |
| `clear-valid.json` | `backend/stage_link.py:183-185` (`StageLink.clear`) |
| `facts-valid.json` | `backend/stage/director.py:491` (`Session.ask`) |
| `next-valid.json` | `backend/stage/director.py:844` (`produce.announce`) |
| `onair-valid.json` | `backend/stage/web/stage.js:2982-2991` (`setOnAir`) |
| `steer-valid.json` | `backend/stage/web/stage.js:2867-2869` (`stageEl`) |
| `moment-valid.json` | `backend/stage/director.py:165-171` (`Session.send`) |
| `watched-valid.json` | `backend/stage/director.py:247` (`Session.tell_page_who_looks`) |
| `health-valid.json` | `backend/server.py:97-114` (`Handler.do_GET`) |
| `not_found-valid.json` | `backend/server.py:122-129` (`Handler.do_POST`) |

## How to check

Run `lint` first. It reads strictly, the examples too, all that the Rust tool reads: a key twice in one object, a lone surrogate, a float out of range, nesting deeper than 127 and a file name that is not ASCII fail. So on a tree `lint` accepts the Rust tool decides as Python does; it compiles a schema when it loads it and answers `examples` alone. On a tree `lint` refuses, the Python verdict decides.

One difference is kept, measured on 2026-12-27 with a copy of this directory: a string with a line break, under `$` and `.`. Python's `re` reads `$` also before one trailing line break, and its `.` matches every character but a line feed; the Rust crate reads a `pattern` as JavaScript does: `$` only at the end of the string, `.` matching no line break. Measured on `steer`'s `do`: pattern `^a$` on `a\n` gives Python `ok`, Rust `FAIL`; pattern `^a.c$` on `a\rc` and on `a\u2028c` gives Python `ok`, Rust `FAIL`; on `a\nc` both refuse. Keep strings with a line break out of the schemas and the examples; the fuzz of the two tools does.

Python: `python3 backend/contracts/check.py examples`, `python3 backend/contracts/check.py lint`, `python3 backend/contracts/check.py compat OLD [NEW [ROOT]]`. Rust: `cargo run --locked --quiet --manifest-path backend/contracts/checker/Cargo.toml -- examples`. NEW and ROOT default to the directory of the tool. Both print one line per decision, `ok`, `refused` or `FAIL`, and end with counts; `compat` prefixes its paths with `released:` and `new:`. Exit 0 when nothing failed, else 1; `compat` without OLD prints its usage line and exits 2.

## How to change

1. Change the schema and its examples, keeping every valid example under the limit of its line.
2. Run `python3 backend/contracts/check.py examples` and `python3 backend/contracts/check.py lint`.
3. Run the Rust tool: `cargo run --locked --quiet --manifest-path backend/contracts/checker/Cargo.toml -- examples`, and compare its lines with the Python `examples` lines by `diff`.
4. Bring the last release into a directory with `rm -rf /tmp/released && mkdir -p /tmp/released && git archive <tag> backend/contracts | tar -x --strip-components=2 -C /tmp/released`, then run `python3 backend/contracts/check.py compat /tmp/released` against it; NEW defaults to the directory of the tool.
5. Until a release carries this directory, `rules/compat/released` stands for the last release; from the first such release, use that tag.
6. Name a breaking or gated change as such in the request that brings it, with the `compat` result.

## Choice

| Choice | Why |
|---|---|
| JSON Schema 2020-12 (chosen) | The root `unevaluatedProperties` sees through `oneOf` and `$ref`. Measured 2026-12-27: in draft 07 a root `additionalProperties: false` rejects a valid message. |
| OpenAPI 3.1 | Not taken (2026-12-27). It contracts HTTP operations; the phone and stage lines are WebSocket messages, not HTTP. The bridge route alone is HTTP, and an exchange document covers it. |
| A binary interface language (Protocol Buffers) | Not taken (2026-12-27). The code sends JSON text frames and PCM frames only; no binary interface language is used in `backend` or `app`. |
| Types of one language | Not taken (2026-12-27). The receivers are Kotlin and JavaScript as well as Python and Rust; one language's types would not check the others. |
| Today's prose in `protocol.py` | Not taken (2026-12-27). Prose is not machine-checkable; the tools cannot refuse a message from a paragraph. |
