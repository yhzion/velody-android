# Phone line
## The line, who opens it, and the rights
One WebSocket per phone, opened by the phone to the gateway at
`ws://<host>:8121/v1/voice?token=<token>`. Text messages are JSON objects with
a `type` field; binary messages are PCM16 little-endian mono audio at 24 kHz
in both directions. The gateway sends `welcome` then `mode` on open
(`backend/voice_gateway.py:2178` (`run`)); the phone answers with `hello`
(`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:38` (`hello`)).
`ping` is answered by `pong` with the same `t` (`backend/voice_gateway.py:2138` (`on_control`)).
The token is the `token` query parameter, compared with `secrets.compare_digest`
against `~/.config/velody/gateway.token` (`backend/voice_gateway.py:2215` (`process_request`)).
A peer may omit it only with no `Origin` header and a trusted address
(`backend/voice_gateway.py:2227` (`process_request`)): an address in
`~/.config/velody/trusted-nets` or `VELODY_TRUSTED_NETS`, never loopback
(`backend/access.py:32` (`trusted`)). `/health` answers 200 without a token
(`backend/voice_gateway.py:2217` (`process_request`)). `/v1/operator` is for
loopback only — from any other address it answers 403 — and even on loopback
it wants the token or a trusted address with no `Origin`
(`backend/voice_gateway.py:2219` (`process_request`)). Any other path than
`/v1/voice` answers 404; a wrong token, or neither trusted address nor
token, answers 401 (`backend/voice_gateway.py:2223` (`process_request`)).
## What happens when it breaks
Non-JSON text, or JSON that is not an object, is dropped silently
(`backend/voice_gateway.py:2194` (`run`)). An unknown `type` is dropped: the
phone returns `null` from `decodeServerEvent`
(`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:123` (`decodeServerEvent`)),
and the gateway has no branch for it in `on_control`
(`backend/voice_gateway.py:2101` (`on_control`)). An odd-byte binary frame
ends the session from the phone side: `pcm16_to_f32` raises on the trailing
byte and the exception leaves `run` (`backend/audio.py:11` (`pcm16_to_f32`)).
From the gateway side the phone ignores the trailing byte
(`app/src/main/java/io/github/yhzion/velody/voice/AudioMath.kt:81` (`bytesToShorts`)).
One message may be at most 4 MiB (`backend/voice_gateway.py:2263` (`serve`)).
## Owner-reviewed Android tasks

This is an additive change gated by `hello.android_tasks` on the existing
voice line, not by `app_version` or a new `welcome.features` value. Only the
Rust gateway offers drafts. An older gateway ignores the capability and
reports. Without the capability, an explicit phone request gets an unavailable
notice, not a connector lookup. Neither an operator injection nor `say` is
an owner's spoken request. A device named in the request stays in its text:
only the originating phone gets it. Its owner may approve the same-phone
task on a sheet over Velody, or select and approve a destination manually.
Credentials, invitations, addresses and screen images never travel back to
the gateway. Only the separately approved readback below carries an answer.

One start waits for review. The phone can decline it or send `active` upon
confirmation; a manual start may instead open with `active` and a fresh id.
Only an active task gets guide or cancel drafts, under its original id. Each
requires confirmation; dismissing one leaves the task active. Stopping the
voice conversation is not confirmation of cancellation. The first matching
terminal state ends the task. `reply` means an answer is on the phone,
not that an operation was completed. The gateway sends a fixed Korean
`assistant_text` acknowledgment, never a new request. The phone shows the
actual result locally. Invalid reports, including extra fields, are dropped.
`blocked` may carry `"reason":"press"`: only a button is left that the owner
presses himself. An older gateway drops a report with this field, so the phone
sends it only when `welcome.features` has `android_task_press`.
Ids cannot be reused, transferred between phones or resumed on a replacement
socket. On disconnect the binding ends; drafts and notices are not queued.

### On-screen answers without sharing the screen

When the first identified `hello` includes both `android_tasks: true` and
`android_lookups: true`, the Rust gateway can send an `android_lookup` to that
microphone's own socket. It carries the original question, not an app command.
The phone checks the question independently. A lookup cannot launch another
app, start screen capture, approve a draft, or become a task revision. A
legacy draft cannot authorize a lookup. Ordinary web and connector requests
keep their existing routes. There is no connector fallback on a failed lookup.

The phone can check Android's next scheduled alarm, battery and charging
state, and free space on internal storage. It cannot infer the order of a
clock app's list or which alarms are disabled. Typed lookups stay local.
A spoken lookup ends with `android_lookup_done` on the originating line,
including when the phone cannot show an answer. The receipt has no result
or error details. It elicits no task acknowledgment. An unanswered lookup
expires after ten seconds. It never displaces an approved manual task.

### Private readback

The Rust gateway adds the optional **top-level** `welcome.android_task_speech: true`
only after the local voice service confirms `private_synthesis: true` on
`GET /health`. It is not a value in the closed `features` list. Older phones
ignore the field. Without it (including on the Python gateway), the approval
does not offer speech and the answer stays on the screen.

An accepted same-phone handoff can send `android_task_answer` if its
approval disclosed sending the answer to the PC to read aloud. This includes
typed goals. Manual invitations and remote tasks never send one. For a spoken
lookup only, a separate setting, off by default, authorizes the same private
readback. The phone rechecks privacy and permission before adding `speak: true`
to its matching receipt and sending the answer. This setting does not authorize
any other task. Changing the server or credentials turns it off. The phone
enforces the kind of approval: `active` and `reply` do not identify
it to the gateway. The state frame never carries the goal or the answer.
The phone sends at most 300 UTF-16 units, including the notice that the rest
is on screen if it shortened the answer.

An accepted `reply` or timely `android_lookup_done` with `speak: true` allows one answer within 10 seconds on that connection
and id, until a new task or disconnect. Without private listening conditions
or if `POST /synth-private` fails, nothing is spoken. No queued playback,
ordinary synthesis, cache, caption, transcript, memory, model or stage event.
Only the submitting socket gets PCM and an `android_task_speech_end` for that
id after the final frame, or just the end if speech is skipped. A mismatched
or duplicate submission gets neither. The phone prevents casting through the
end and local playback drain, or until that line is discarded.

## Messages
| Message | Direction | Sent by | Read by |
|---|---|---|---|
| `android_lookup` | gateway-to-phone | `backend/native/velody-gateway/src/android_tasks.rs` (`prepare`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `android_task` | gateway-to-phone | `backend/native/velody-gateway/src/android_tasks.rs` (`draft`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `android_task_speech_end` | gateway-to-phone | `backend/native/velody-gateway/src/android_tasks.rs` (`speech_end`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `app_update` | gateway-to-phone | `backend/actions.py` (`update`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `assistant_text` | gateway-to-phone | `backend/native/velody-gateway/src/android_tasks.rs` (`notice`), `backend/speech.py` (`_tell`), `backend/voice_gateway.py` (`listen`), `backend/voice_gateway.py` (`_speak_locked`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `connectors` | gateway-to-phone | `backend/actions.py` (`answer_connectors`), `backend/actions.py` (`switch`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `error` | gateway-to-phone | nobody in this tree | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `mode` | gateway-to-phone | `backend/voice_gateway.py` (`goes_silent`), `backend/voice_gateway.py` (`mute`), `backend/voice_gateway.py` (`report`), `backend/voice_gateway.py` (`run`), `backend/voice_gateway.py` (`set_mode`), `backend/voice_gateway.py` (`unheard`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `models` | gateway-to-phone | `backend/actions.py` (`answer_models`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `music` | gateway-to-phone | `backend/actions.py` (`_radio`), `backend/actions.py` (`control`), `backend/actions.py` (`decline`), `backend/actions.py` (`enqueue`), `backend/actions.py` (`offer_for`), `backend/actions.py` (`start`), `backend/actions.py` (`stop_music`), `backend/speech.py` (`run`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `navigation` | gateway-to-phone | `backend/navigation.py` (`_follow`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `pong` | gateway-to-phone | `backend/voice_gateway.py` (`on_control`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `question` | gateway-to-phone | `backend/voice_gateway.py` (`ask`), `backend/voice_gateway.py` (`end_question`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `sign_in` | gateway-to-phone | `backend/actions.py` (`answer_connectors`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `state` | gateway-to-phone | `backend/voice_gateway.py` (`set_state`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `user_text` | gateway-to-phone | `backend/voice_gateway.py` (`show_polished`), `backend/voice_gateway.py` (`show_said`), `backend/voice_gateway.py` (`unshow_said`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `welcome` | gateway-to-phone | `backend/native/velody-gateway/src/line.rs` (`welcome`), `backend/voice_gateway.py` (`run`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `aecho` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`aecho`) | `backend/voice_gateway.py` (`on_control`) |
| `android_lookup_done` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`androidLookupDone`) | `backend/native/velody-gateway/src/line.rs` (`on_control`) |
| `android_task_answer` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`androidTaskAnswer`) | `backend/native/velody-gateway/src/android_tasks.rs` (`answer`) |
| `android_task_state` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`androidTaskState`) | `backend/native/velody-gateway/src/line.rs` (`on_control`), `backend/native/velody-gateway/src/android_tasks.rs` (`reported`) |
| `answer` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`answer`) | `backend/voice_gateway.py` (`on_answer`), `backend/voice_gateway.py` (`on_control`) |
| `connect` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`connect`) | `backend/actions.py` (`on_control`), `backend/connectors.py` (`answer`), `backend/voice_gateway.py` (`on_control`) |
| `connectors` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`connectors`) | `backend/actions.py` (`on_control`), `backend/connectors.py` (`answer`), `backend/voice_gateway.py` (`on_control`) |
| `disconnect` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`disconnect`) | `backend/actions.py` (`on_control`), `backend/connectors.py` (`answer`), `backend/voice_gateway.py` (`on_control`) |
| `hello` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`hello`) | `backend/native/velody-gateway/src/line.rs` (`hello`), `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `location` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/VoiceController.kt` (`power`), `app/src/main/java/io/github/yhzion/velody/voice/VoiceController.kt` (`requestLocationAndSend`), `app/src/main/java/io/github/yhzion/velody/voice/VoiceController.kt` (`unavailable`), `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`location`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `models` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`models`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `music` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`music`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `navigation` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`endNavigation`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `ping` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`ping`) | `backend/voice_gateway.py` (`on_control`) |
| `playback` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`playback`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `release` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`release`) | `backend/voice_gateway.py` (`on_control`) |
| `say` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`say`) | `backend/voice_gateway.py` (`on_control`) |
| `set_connector` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`setConnector`) | `backend/actions.py` (`on_control`), `backend/connectors.py` (`answer`), `backend/voice_gateway.py` (`on_control`) |
| `set_mode` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`setMode`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `set_model` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`setModel`) | `backend/actions.py` (`on_control`), `backend/model_choice.py` (`choose`), `backend/voice_gateway.py` (`on_control`) |
| `signed_in` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`signedIn`) | `backend/actions.py` (`on_control`), `backend/connectors.py` (`answer`), `backend/voice_gateway.py` (`on_control`) |
| `video` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`video`) | `backend/voice_gateway.py` (`on_control`), `backend/voice_gateway.py` (`video_reported`) |
## Differences between the two ends
Stated, not repaired: the schemas and the code stay as they are.
- `hello.app_version`: sent in `hello` (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:38` (`hello`));
  the gateway `hello` branch reads `device`, `wake`, `aecho`, `location` and
  `mode`, never `app_version` (`backend/voice_gateway.py:2101` (`on_control`)).
- `hello.location.accuracy`: sent with the fix (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:47` (`hello`));
  the gateway keeps the whole `location` object but never reads `accuracy`
  from it (`backend/voice_gateway.py:2106` (`on_control`)).
- `set_mode.mic_noise`: allowed by the schema, but no gateway reads it and the phone's `setMode` never
  puts it in (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:62` (`setMode`)).
- `user_text.final`: always sent as `true` (`backend/voice_gateway.py:1937` (`show_said`));
  the phone reads only `text` and `seq` (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:141` (`decodeServerEvent`)).
- `sign_in.id`: sent with the sign-in page (`backend/connectors.py:93` (`answer`));
  the phone reads only `url`, and only when it starts with `https://`
  (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:183` (`decodeServerEvent`)).
- `music.track.lyrics`, `music.track.lyrics[]`, `music.track.lyrics[].t_ms`,
  `music.track.lyrics[].text`, `music.track.lyrics_check`,
  `music.track.lyrics_check.agreement`, `music.track.lyrics_check.by`,
  `music.track.lyrics_check.by[]`, `music.track.lyrics_check.confirmed`,
  `music.track.lyrics_check.script`, `music.track.lyrics_late`,
  `music.track.path`, `music.track.ts`,
  `music.track.video`, `music.track.video.channel`,
  `music.track.video.title`: sent with the playing track
  (`backend/actions.py:2932` (`start`)); `parseTrack` reads `id`,
  `duration_ms`, `url`, `title`, `artist`, `playlist`, `radio` and `thumbnail`
  (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:192` (`parseTrack`)).
- `music.tracks[].lyrics`, `music.tracks[].lyrics[]`,
  `music.tracks[].lyrics[].t_ms`, `music.tracks[].lyrics[].text`,
  `music.tracks[].lyrics_check`, `music.tracks[].lyrics_check.agreement`,
  `music.tracks[].lyrics_check.by`, `music.tracks[].lyrics_check.by[]`,
  `music.tracks[].lyrics_check.confirmed`,
  `music.tracks[].lyrics_check.script`, `music.tracks[].lyrics_late`,
  `music.tracks[].path`, `music.tracks[].ts`,
  `music.tracks[].video`, `music.tracks[].video.channel`,
  `music.tracks[].video.title`: sent with each queued track
  (`backend/actions.py:2932` (`start`)); each entry is parsed with the same
  `parseTrack`, so the same fields go unread
  (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:192` (`parseTrack`)).
## Where the prose of `protocol.py` says otherwise
The prose names the same message types in both directions, but not the same
about these:
- `welcome.features`: prose `[str]` (`backend/protocol.py:47` (`module`));
  code sends only the nine names in `FEATURES` (`backend/protocol.py:95` (`FEATURES`)).
- `user_text.final`: prose `bool` (`backend/protocol.py:52` (`module`));
  gateway always sends `true` (`backend/voice_gateway.py:1937` (`show_said`)).
- `models.current`: prose open map `{role id: model id}`
  (`backend/protocol.py:54` (`module`)); the schema requires all fourteen role
  ids, as `answer_models` returns `model_choice.current()` built from them
  (`backend/actions.py:3696` (`answer_models`)).
- `connectors.items[].state`, `connectors.items[].reads[].id`: prose closes
  `state` to `on|off|unknown` but leaves `reads[].id` open as `str`
  (`backend/protocol.py:55` (`module`)); the schema closes `reads[].id` to
  `calendar` and `mail`.
- `sign_in.id`: prose `str` (`backend/protocol.py:59` (`module`)); the schema
  allows only `microsoft`, the one connector with a sign-in page
  (`backend/connectors.py:93` (`answer`)).
- `music` gateway-to-phone: prose `offer|play|queue|stop` only
  (`backend/protocol.py:61` (`module`)); the schema also has `next`, `pause`,
  `resume`.
- `music` `Track`: prose lists `url` as optional for every track and omits
  `lyrics_check`, `lyrics_late`, `ts` and `video` (`backend/protocol.py:78` (`module`));
  the schema makes `track.url` always present and includes those four fields.
- `pong.t`: prose `int` (`backend/protocol.py:66` (`module`)); gateway sends
  `data.get("t")`, `null` when the `ping` had no `t`
  (`backend/voice_gateway.py:2138` (`on_control`)).
- `hello.wake`: prose `bool` (`backend/protocol.py:13` (`module`)); phone
  always sends `false` (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:47` (`hello`)).
## Fields that come and go, and shapes in twos
`location` is a fix with `lat`, `lon` and `accuracy`, or `{off: true}`
(`backend/voice_gateway.py:2133` (`on_control`)); `question` is `text` and
`buttons`, or a closing `{done: true}` (`backend/voice_gateway.py:960` (`end_question`)).
`set_mode.aecho` is always there (`backend/voice_gateway.py:2119` (`on_control`));
`playback.remaining` and `signed_in.code` are there when the phone reports
them (`backend/microsoft.py:235` (`finish`)). `state` values: `idle`,
`listening`, `thinking`, `speaking` (`backend/voice_gateway.py:631` (`set_state`)).

## What a gateway keeps beside the schemas

The conversations in `play/` hold a server to these.

- The gateway takes the messages of one line in the order they come: a `pong` says that what was sent before has been taken (`backend/voice_gateway.py:2182-2196` (`run`)).
- `set_mode` is answered by `mode` with the mode and the `reason` asked, also when the line is in that mode already (`backend/voice_gateway.py:663` (`set_mode`)): the app counts its own reasons off and takes the mode only when none is left open (`app/src/main/java/io/github/yhzion/velody/voice/InteractionMachine.kt:102-105` (`onEvent`)). A change of state is told by `state` (`backend/voice_gateway.py:628` (`set_state`)), before or after that `mode`; a state may be told again, for the app copies it, and a state other than `speaking` also marks a pause in her written words, which twice is the same as once (`app/src/main/java/io/github/yhzion/velody/voice/Contract.kt:185` (`after`)). The `mode` on open is `idle`, and its `reason` is none that a phone sends.
- `assistant_text` comes in the order she speaks; the app joins the pieces to one answer and shows it while her voice is not heard (`app/src/main/java/io/github/yhzion/velody/voice/VoiceController.kt:520`). A piece after a new `user_text`, or after a pause of 1.2 s, begins a new answer.
- Three cases are answered with another mode than the one asked. While she is not silent, a `reason` `mute` mutes an open conversation and is answered `tap` with the reason `mute` (`backend/voice_gateway.py:634-635`, `backend/voice_gateway.py:670-676` (`mute`)). While she is silent, a `tap` becomes `continuous`, `orb_hold` excepted (`backend/voice_gateway.py:636-637`), and a `mute` is `idle` (`backend/voice_gateway.py:638-639`).
- A `hello` whose `mode` is `tap` or `continuous` takes the line into that mode, and that is told by `mode` when it differs from the present one: a phone that lost its line goes on where it was (`backend/voice_gateway.py:2111-2113` (`on_control`)).
- A `hello` carries a `location` with `lat`, `lon` and `accuracy` when the phone has its location on (`app/src/main/java/io/github/yhzion/velody/voice/VoiceController.kt:482`), and is taken with it as without (`backend/voice_gateway.py:2105-2106` (`on_control`)). Its `device` is any text: the maker and model of the phone, with capitals and spaces (`app/src/main/java/io/github/yhzion/velody/voice/VoiceController.kt:678`).
- A `set_mode` with a `mode` the gateway does not know changes nothing and ends nothing (`backend/voice_gateway.py:2114-2116` (`on_control`)).
- A `set_model` that is refused is answered by `models` with `error` saying why (`backend/actions.py:3691` (`answer_models`)). `error` of a `models` asked for alone is not fixed.
- A phone may open a new line while the gateway still holds the old one, as it does when the old one is not known to be dead. The new one is served (`backend/voice_gateway.py:2253` (`handler`)), and the newest line of a device is the phone (`backend/actions.py:521-522` (`phone_arrived`)), also after the old line has closed: a closed line takes only itself away (`backend/voice_gateway.py:2258-2260` (`handler`)).
- What a phone has reported is kept for its next line: the same report there, soon after, brings no songs a second time, which the phone would add to its list twice (`backend/actions.py:523-525` (`phone_arrived`), `backend/actions.py:2989` (`continue_local`)).
- A phone plays its list by itself and reports it by `playback`. When reports say `remaining` 0 at one song and then at another, the newest line of the device may get `music` `queue` with songs played before: it does when the report names a playlist that has the song, and there are songs played before whose files are there (`backend/actions.py:2981-3024` (`continue_local`, `_radio`)). The list and what was played are kept in `state.json` over a restart (`backend/actions.py:3042` (`keep_playlist`), `backend/actions.py:3111-3113` (`on_playback`)).
- `/health` and an unknown path are answered before the token is looked at (`backend/voice_gateway.py:2215` (`process_request`)).
