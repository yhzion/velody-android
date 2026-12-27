# bridge

The bridge is a small HTTP server beside the voice gateway: one request, one answer, nothing kept between calls. It serves dependency health and cached music tracks. Its contract is one document per exchange: the `request` and the `response` of the same call in one `$def`.

## The line

- Who may call: anybody who can reach the port. The bridge binds `0.0.0.0:8120` by default (`backend/native/velody-bridge/src/main.rs:12` (`main`)) and checks no token, no `Origin`, no caller address (`backend/native/velody-bridge/src/http.rs:73` (`answer`, the GET branch), `backend/native/velody-bridge/src/http.rs:68` (`answer`, the POST branch)).
- Who calls in practice: the phone's media player, with URLs the gateway builds as `http://<public host>:8120/media/<id>` (`backend/actions.py:53` (`MEDIA_BASE`)). No in-tree code builds or parses an exchange: the app hands the URL to the Android `MediaPlayer` and reads nothing itself (`app/src/main/java/io/github/yhzion/velody/voice/MusicPlayer.kt:419` (`preheat`), `app/src/main/java/io/github/yhzion/velody/voice/MusicPlayer.kt:481` (`playTrack`)), so every message of the table below is sent by the bridge and read by nobody in this tree.
- Order: request, then answer. Every answer carries `Connection: close`, which hyper writes as it closes the line (`backend/native/velody-bridge/src/http.rs:51` (`line`)), so the connection is not reused. Calls are served concurrently (`backend/native/velody-bridge/src/http.rs:31` (`serve`)).
- When it breaks: a dropped call loses only its answer; the next call starts fresh. The media 404 carries `Content-Type` and the length hyper gives its body (`backend/native/velody-bridge/src/media.rs:22-24` (`send`)). The client lags (`lines.json`: `older: client`), and a roll restarts the bridge first, then the stage, then the gateway (`deploy/roll.py:29` (`ORDER`)), so every answer must fit an older caller. `GET /sessions`, which an earlier release answered, is gone since `5b6faf4`; a call to it now receives the `GET * 404` answer.

## The messages

| Message | Direction | Sent by | Read by |
|---|---|---|---|
| `GET * 404` | exchange | `backend/native/velody-bridge/src/http.rs` (`answer`) | nobody in this tree |
| `GET /health 200` | exchange | `backend/native/velody-bridge/src/http.rs` (`answer`), `backend/native/velody-bridge/src/health.rs` (`body`) | nobody in this tree |
| `GET /media/{id} 200` | exchange | `backend/native/velody-bridge/src/media.rs` (`send`) | nobody in this tree |
| `GET /media/{id} 206` | exchange | `backend/native/velody-bridge/src/media.rs` (`send`) | nobody in this tree |
| `GET /media/{id} 404` | exchange | `backend/native/velody-bridge/src/media.rs` (`send`) | nobody in this tree |
| `POST * 404` | exchange | `backend/native/velody-bridge/src/http.rs` (`answer`) | nobody in this tree |

## What one end has and the other has not

Every response field is read by the caller, which is not in this tree. The places below are where the two ends disagree, decided by the code; they are stated, not repaired.

- `GET /health 200.request.headers`, `GET * 404.request.headers`: present, none of them read; the bridge routes on the path alone (`backend/native/velody-bridge/src/http.rs:73` (`answer`), `backend/native/velody-bridge/src/http.rs:68` (`answer`)).
- `GET /health 200.response.body.rex`, `GET /health 200.response.body.llm`, `GET /health 200.response.body.voice`, `GET /health 200.response.body.tts`, `GET /health 200.response.body.haru`, `GET /health 200.response.body.gateway`: each is one dependency probe's result, false or true; the boolean carries no closed value set (`backend/native/velody-bridge/src/health.rs:56` (`body`)).
- `GET /media/{id} 200.response.body`, `GET /media/{id} 206.response.body`: the raw bytes of the cached file, written after the headers; an example shows them as a placeholder string (`backend/native/velody-bridge/src/media.rs:34` (`send`), `:101` (`Song`)).
- `GET /media/{id} 206.request.headers`: a nonempty `Range` header is what makes the answer 206 (`backend/native/velody-bridge/src/media.rs:21` and `:33` (`send`)).
- `GET /media/{id} 404.request.headers`: present, not read (`backend/native/velody-bridge/src/media.rs:22-24` (`send`)).
- `POST * 404.request.body`: read and discarded when `Content-Length` says at most 1 MiB, left unread above that (`backend/native/velody-bridge/src/http.rs:70-72` (`answer`)).
- `POST * 404.request.path`: not read; every POST receives the same 404 (`backend/native/velody-bridge/src/http.rs:68` (`answer`)).

## The answers

Six outcomes and no other: `GET /health` answers 200; `GET /media/<id>` answers 200, 206 or 404; any other GET and every POST answer 404.

- The id rule: the id is what follows `/media/` up to a `?`, with an `.ext` suffix split off, and must match `^[A-Za-z0-9_-]{6,20}$` (`backend/native/velody-bridge/src/media.rs:45` (`id`)). An id beginning `velody-pod-` is refused without a lookup (`backend/native/velody-bridge/src/media.rs:48` (`id`)). A path with a further `/` leaves the id outside the rule and is refused the same way.
- In a range, an end past the file is cut to the last byte, and a suffix longer than the file is the whole file (`backend/native/velody-bridge/src/media.rs:69` (`span`)). A start past the end is not promised: today's answer to it is malformed, with a `Content-Length` of 0 and a `Content-Range` that runs backwards (`backend/native/velody-bridge/src/media.rs:69-86` (`span`, `length`)).
- `GET /media/<id>` is refused with the 404 JSON body when no cached file matches (`backend/native/velody-bridge/src/media.rs:22-24` (`send`)); that answer carries `Content-Type` and the length hyper gives its body.
- Range forms: `bytes=1000-1999` (bytes 1000 through 1999), `bytes=1000-` (1000 to the end of the file), `bytes=-500` (the last 500 bytes) (`backend/native/velody-bridge/src/media.rs:69` (`span`)). The status is 206 whenever a `Range` header is present and nonempty, 200 when it is absent or empty. A `Range` the code cannot read — no digits around the `-`, or no `bytes=` prefix — answers 206 with the whole file (`backend/native/velody-bridge/src/media.rs:21` and `:33` (`send`), `:69` (`span`)).
- `Content-Type` of each answer: the JSON answers `application/json; charset=utf-8` (`backend/native/velody-bridge/src/http.rs:93` (`head`)); the media 404 `application/json` (`backend/native/velody-bridge/src/media.rs:23` (`send`)); a served file `audio/mpeg` for an mp3 and `audio/mp4` for every other name (`backend/native/velody-bridge/src/media.rs:61` (`kind`)).
- `Server` and `Date` are not sent: hyper writes the status line and the headers, and is told to leave `Date` out (`backend/native/velody-bridge/src/http.rs:51` (`line`)); the schema requires neither.

## Headers and bodies

Each answer's `response.headers` is an open map that requires what a caller needs: `Content-Type` on every answer, and on the two media answers `Accept-Ranges` and `Content-Length`, which a player needs to seek, and on the 206 `Content-Range` (`backend/native/velody-bridge/src/media.rs:35-40` (`send`)). hyper writes `Content-Length` and `Connection: close` with every answer (`backend/native/velody-bridge/src/http.rs:51` (`line`)); neither is required: nothing in this tree reads those answers (`deploy/roll.py:27` asks 8121, 8122, 8131 and 8130, not the bridge), and a body is complete by `Content-Length`, by chunks or by the end of the connection. An answer without `Connection`, or with `keep-alive`, is as good: the media player needs no close. Only the 206 asks for `Range` on the request side. `response.body` is always sent: the health map on `GET /health 200`, the `{ok, error}` map on the three 404s, the file bytes on the two media answers. `error` is any text that is not empty; the bridge says `not found`.

## Examples

Examples are named for their `$def`. The valid ones show what the bridge sends today, with made-up ids, model id and dates, but for two that show what another server may send (`get-404-valid-chunked`, `get-media-id-206-valid-keep-alive`); the `Content-Length` values match the example bodies. A refused example is its valid one with one change, and the name says the change.
