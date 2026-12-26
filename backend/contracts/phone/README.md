# Phone line
## The line, who opens it, and the rights
One WebSocket per phone, opened by the phone to the gateway at
`ws://<host>:8121/v1/voice?token=<token>`. Text messages are JSON objects with
a `type` field; binary messages are PCM16 little-endian mono audio at 24 kHz
in both directions. The gateway sends `welcome` then `mode` on open
(`backend/voice_gateway.py:2158` (`run`)); the phone answers with `hello`
(`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:35` (`hello`)).
`ping` is answered by `pong` with the same `t` (`backend/voice_gateway.py:2118` (`on_control`)).
The token is the `token` query parameter, compared with `secrets.compare_digest`
against `~/.config/velody/gateway.token` (`backend/voice_gateway.py:2195` (`process_request`)).
A peer may omit it only with no `Origin` header and a trusted address
(`backend/voice_gateway.py:2207` (`process_request`)): an address in
`~/.config/velody/trusted-nets` or `VELODY_TRUSTED_NETS`, never loopback
(`backend/access.py:32` (`trusted`)). `/health` answers 200 without a token
(`backend/voice_gateway.py:2197` (`process_request`)). `/v1/operator` is for
loopback only — from any other address it answers 403 — and even on loopback
it wants the token or a trusted address with no `Origin`
(`backend/voice_gateway.py:2199` (`process_request`)). Any other path than
`/v1/voice` answers 404; a wrong token, or neither trusted address nor
token, answers 401 (`backend/voice_gateway.py:2203` (`process_request`)).
## What happens when it breaks
Non-JSON text, or JSON that is not an object, is dropped silently
(`backend/voice_gateway.py:2174` (`run`)). An unknown `type` is dropped: the
phone returns `null` from `decodeServerEvent`
(`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:120` (`decodeServerEvent`)),
and the gateway has no branch for it in `on_control`
(`backend/voice_gateway.py:2081` (`on_control`)). An odd-byte binary frame
ends the session from the phone side: `pcm16_to_f32` raises on the trailing
byte and the exception leaves `run` (`backend/haru_realtime.py:58` (`pcm16_to_f32`)).
From the gateway side the phone ignores the trailing byte
(`app/src/main/java/io/github/yhzion/velody/voice/AudioMath.kt:81` (`bytesToShorts`)).
One message may be at most 4 MiB (`backend/voice_gateway.py:2243` (`serve`)).
## Messages
| Message | Direction | Sent by | Read by |
|---|---|---|---|
| `app_update` | gateway-to-phone | `backend/actions.py` (`update`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `assistant_text` | gateway-to-phone | `backend/speech.py` (`_begin`), `backend/speech.py` (`_tell`), `backend/voice_gateway.py` (`_speak_locked`), `backend/voice_gateway.py` (`open_haru`), `backend/voice_gateway.py` (`play_haru`) | nobody in this tree |
| `connectors` | gateway-to-phone | `backend/actions.py` (`answer_connectors`), `backend/actions.py` (`switch`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `error` | gateway-to-phone | `backend/voice_gateway.py` (`open_haru`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `mode` | gateway-to-phone | `backend/voice_gateway.py` (`goes_silent`), `backend/voice_gateway.py` (`mute`), `backend/voice_gateway.py` (`report`), `backend/voice_gateway.py` (`run`), `backend/voice_gateway.py` (`set_mode`), `backend/voice_gateway.py` (`unheard`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `models` | gateway-to-phone | `backend/actions.py` (`answer_models`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `music` | gateway-to-phone | `backend/actions.py` (`_radio`), `backend/actions.py` (`control`), `backend/actions.py` (`decline`), `backend/actions.py` (`enqueue`), `backend/actions.py` (`offer_for`), `backend/actions.py` (`start`), `backend/actions.py` (`stop_music`), `backend/speech.py` (`run`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `pong` | gateway-to-phone | `backend/voice_gateway.py` (`on_control`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `question` | gateway-to-phone | `backend/voice_gateway.py` (`ask`), `backend/voice_gateway.py` (`end_question`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `sign_in` | gateway-to-phone | `backend/actions.py` (`answer_connectors`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `state` | gateway-to-phone | `backend/voice_gateway.py` (`set_state`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `user_text` | gateway-to-phone | `backend/voice_gateway.py` (`show_polished`), `backend/voice_gateway.py` (`show_said`), `backend/voice_gateway.py` (`unshow_said`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `welcome` | gateway-to-phone | `backend/voice_gateway.py` (`run`) | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`decodeServerEvent`) |
| `aecho` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`aecho`) | `backend/voice_gateway.py` (`on_control`) |
| `answer` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`answer`) | `backend/voice_gateway.py` (`on_answer`), `backend/voice_gateway.py` (`on_control`) |
| `connect` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`connect`) | `backend/actions.py` (`on_control`), `backend/connectors.py` (`answer`), `backend/voice_gateway.py` (`on_control`) |
| `connectors` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`connectors`) | `backend/actions.py` (`on_control`), `backend/connectors.py` (`answer`), `backend/voice_gateway.py` (`on_control`) |
| `disconnect` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`disconnect`) | `backend/actions.py` (`on_control`), `backend/connectors.py` (`answer`), `backend/voice_gateway.py` (`on_control`) |
| `hello` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`hello`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `location` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/VoiceController.kt` (`power`), `app/src/main/java/io/github/yhzion/velody/voice/VoiceController.kt` (`requestLocationAndSend`), `app/src/main/java/io/github/yhzion/velody/voice/VoiceController.kt` (`unavailable`), `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`location`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `models` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`models`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
| `music` | phone-to-gateway | `app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt` (`music`) | `backend/actions.py` (`on_control`), `backend/voice_gateway.py` (`on_control`) |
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
- `assistant_text`, `assistant_text.delta`: sent in pieces of spoken text
  (`backend/speech.py:656` (`_begin`)); the phone has no branch for it in
  `decodeServerEvent`, so nobody reads it
  (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:120` (`decodeServerEvent`)).
- `hello.app_version`: sent in `hello` (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:35` (`hello`));
  the gateway `hello` branch reads `device`, `wake`, `aecho`, `location` and
  `mode`, never `app_version` (`backend/voice_gateway.py:2081` (`on_control`)).
- `hello.location.accuracy`: sent with the fix (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:44` (`hello`));
  the gateway keeps the whole `location` object but never reads `accuracy`
  from it (`backend/voice_gateway.py:2086` (`on_control`)).
- `set_mode.mic_noise`: read and used to set the ear's noise floor when present
  (`backend/voice_gateway.py:2097` (`on_control`)); the phone's `setMode` never
  puts it in (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:59` (`setMode`)).
- `user_text.final`: always sent as `true` (`backend/voice_gateway.py:1930` (`show_said`));
  the phone reads only `text` and `seq` (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:136` (`decodeServerEvent`)).
- `sign_in.id`: sent with the sign-in page (`backend/connectors.py:93` (`answer`));
  the phone reads only `url`, and only when it starts with `https://`
  (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:178` (`decodeServerEvent`)).
- `music.track.lyrics`, `music.track.lyrics[]`, `music.track.lyrics[].t_ms`,
  `music.track.lyrics[].text`, `music.track.lyrics_check`,
  `music.track.lyrics_check.agreement`, `music.track.lyrics_check.by`,
  `music.track.lyrics_check.by[]`, `music.track.lyrics_check.confirmed`,
  `music.track.lyrics_check.script`, `music.track.lyrics_late`,
  `music.track.path`, `music.track.thumbnail`, `music.track.ts`,
  `music.track.video`, `music.track.video.channel`,
  `music.track.video.title`: sent with the playing track
  (`backend/actions.py:2907` (`start`)); `parseTrack` reads only `id`,
  `duration_ms`, `url`, `title`, `artist`, `playlist` and `radio`
  (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:187` (`parseTrack`)).
- `music.tracks[].lyrics`, `music.tracks[].lyrics[]`,
  `music.tracks[].lyrics[].t_ms`, `music.tracks[].lyrics[].text`,
  `music.tracks[].lyrics_check`, `music.tracks[].lyrics_check.agreement`,
  `music.tracks[].lyrics_check.by`, `music.tracks[].lyrics_check.by[]`,
  `music.tracks[].lyrics_check.confirmed`,
  `music.tracks[].lyrics_check.script`, `music.tracks[].lyrics_late`,
  `music.tracks[].path`, `music.tracks[].thumbnail`, `music.tracks[].ts`,
  `music.tracks[].video`, `music.tracks[].video.channel`,
  `music.tracks[].video.title`: sent with each queued track
  (`backend/actions.py:2907` (`start`)); each entry is parsed with the same
  `parseTrack`, so the same fields go unread
  (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:187` (`parseTrack`)).
## Where the prose of `protocol.py` says otherwise
The prose names the same message types in both directions, but not the same
about these:
- `welcome.features`: prose `[str]` (`backend/protocol.py:47` (`module`));
  code sends only the nine names in `FEATURES` (`backend/protocol.py:95` (`FEATURES`)).
- `user_text.final`: prose `bool` (`backend/protocol.py:52` (`module`));
  gateway always sends `true` (`backend/voice_gateway.py:1930` (`show_said`)).
- `models.current`: prose open map `{role id: model id}`
  (`backend/protocol.py:54` (`module`)); the schema requires all fourteen role
  ids, as `answer_models` returns `model_choice.current()` built from them
  (`backend/actions.py:3611` (`answer_models`)).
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
  (`backend/voice_gateway.py:2118` (`on_control`)).
- `hello.wake`: prose `bool` (`backend/protocol.py:13` (`module`)); phone
  always sends `false` (`app/src/main/java/io/github/yhzion/velody/voice/WireCodec.kt:44` (`hello`)).
## Fields that come and go, and shapes in twos
`location` is a fix with `lat`, `lon` and `accuracy`, or `{off: true}`
(`backend/voice_gateway.py:2113` (`on_control`)); `question` is `text` and
`buttons`, or a closing `{done: true}` (`backend/voice_gateway.py:953` (`end_question`)).
`set_mode.aecho` is always there (`backend/voice_gateway.py:2099` (`on_control`));
`playback.remaining` and `signed_in.code` are there when the phone reports
them (`backend/microsoft.py:235` (`finish`)). `state` values: `idle`,
`listening`, `thinking`, `speaking` (`backend/voice_gateway.py:628` (`set_state`)).
