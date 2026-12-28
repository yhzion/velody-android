# bridge

The bridge is a small HTTP server beside the voice gateway: one request, one answer, nothing kept between calls. It serves dependency health and cached music tracks. Its contract is one document per exchange: the `request` and the `response` of the same call in one `$def`.

## The line

- Who may call: anybody who can reach the port. The bridge binds `0.0.0.0:8120` by default (`backend/native/velody-bridge/src/main.rs`, `run`) and checks no token, no `Origin`, no caller address (`backend/native/velody-bridge/src/http.rs`, `answer`).
- Who calls in practice: the phone's media player, with URLs the gateway builds as `http://<public host>:8120/media/<id>` (`backend/actions.py:55` (`MEDIA_BASE`)). No in-tree code builds or parses an exchange: the app hands the URL to the Android `MediaPlayer` and reads nothing itself (`app/src/main/java/io/github/yhzion/velody/voice/MusicPlayer.kt:419` (`preheat`), `app/src/main/java/io/github/yhzion/velody/voice/MusicPlayer.kt:481` (`playTrack`)), so every message of the table below is sent by the bridge and read by nobody in this tree.
- Order: request, then answer. Every answer carries `Connection: close`, which hyper writes as it closes the line (`backend/native/velody-bridge/src/http.rs`, `line`), so the connection is not reused. Calls are served concurrently (`http.rs`, `serve`).
- When it breaks: a dropped call loses only its answer; the next call starts fresh. The media 404 carries `Content-Type` and the length hyper gives its body (`backend/native/velody-bridge/src/media.rs`, `missing`). The client lags (`lines.json`: `older: client`), and a roll restarts the bridge first, then the stage, then the gateway (`deploy/roll.py:30` (`ORDER`)), so every answer must fit an older caller. `GET /sessions`, which an earlier release answered, is gone since `5b6faf4`; a call to it now receives the `GET * 404` answer.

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

- `GET /health 200.request.headers`, `GET * 404.request.headers`: present, none of them read by the route (`backend/native/velody-bridge/src/http.rs`, `answer`, the GET branch and final 404).
- `GET /health 200.response.body.rex`, `GET /health 200.response.body.llm`, `GET /health 200.response.body.voice`, `GET /health 200.response.body.tts`, `GET /health 200.response.body.haru`, `GET /health 200.response.body.gateway`: each is one dependency probe's result, false or true; the boolean carries no closed value set (`backend/native/velody-bridge/src/health.rs`, `body`).
- `GET /media/{id} 200.response.body`, `GET /media/{id} 206.response.body`: the raw bytes of the cached file, written after the headers; an example shows them as a placeholder string (`backend/native/velody-bridge/src/media.rs`, `send` and `Song`).
- `GET /media/{id} 206.request.headers`: a nonempty `Range` header is what makes the answer 206 (`media.rs`, `send`).
- `GET /media/{id} 404.request.headers`: present, with no effect on the 404 (`media.rs`, `send`).
- `POST * 404.request.body`: read and discarded when `Content-Length` says at most 1 MiB, left unread above that (`backend/native/velody-bridge/src/http.rs`, `answer`).
- `POST * 404.request.path`: not read; every POST receives the same 404 (`http.rs`, `answer`).

## The answers

Six outcomes are covered by the schema: `GET /health` answers 200; `GET /media/<id>` answers 200, 206 or 404; any other GET and every POST answer 404. Other methods answer 501 (`backend/native/velody-bridge/src/http.rs`, `answer`).

- The id rule: the id is what follows `/media/` up to a `?`, with an `.ext` suffix split off, and must match `^[A-Za-z0-9_-]{6,20}$` (`backend/native/velody-bridge/src/media.rs`, `id`). An id beginning `velody-pod-` is refused without a lookup. A further `/` before the first `.` or `?` leaves the id outside the rule and is refused the same way; what follows them is not looked at, so `/media/<id>.m4a/extra` is served, as Python served it.
- In a range, an end past the file is cut to the last byte, and a suffix longer than the file is the whole file (`media.rs`, `span`). A start past the end is not promised: today's answer to it is malformed, with a `Content-Length` of 0 and a `Content-Range` that runs backwards (`media.rs`, `span` and `length`).
- `GET /media/<id>` is refused with the 404 JSON body when no cached file matches (`media.rs`, `send` and `missing`); that answer carries `Content-Type` and the length hyper gives its body.
- Range forms: `bytes=1000-1999` (bytes 1000 through 1999), `bytes=1000-` (1000 to the end of the file), `bytes=-500` (the last 500 bytes) (`media.rs`, `span`). The status is 206 whenever a `Range` header is present and nonempty, 200 when it is absent or empty. A `Range` the code cannot read — no digits around the `-`, or no `bytes=` prefix — answers 206 with the whole file (`media.rs`, `send` and `span`).
- `Content-Type` of each answer: the JSON answers `application/json; charset=utf-8` (`backend/native/velody-bridge/src/http.rs`, `answer`); the media 404 `application/json` (`media.rs`, `missing`); a served file `audio/mpeg` for an mp3 and `audio/mp4` for every other name (`media.rs`, `kind`).
- `Server` and `Date` are not sent: hyper writes the status line and the headers, and is told to leave `Date` out (`http.rs`, `line`); the schema requires neither.

## Headers and bodies

Each answer's `response.headers` is an open map that requires what a caller needs: `Content-Type` on every answer, and on the two media answers `Accept-Ranges` and `Content-Length`, which a player needs to seek, and on the 206 `Content-Range` (`backend/native/velody-bridge/src/media.rs`, `send`). hyper writes `Content-Length` and `Connection: close` with these answers (`backend/native/velody-bridge/src/http.rs`, `line`); neither is required on the 404 or health answers. Nothing in this tree reads those answers (`deploy/roll.py:27-31` does not probe the bridge), and a body is complete by `Content-Length`, by chunks or by the end of the connection. An answer without `Connection`, or with `keep-alive`, is as good: the media player needs no close. Only the 206 asks for `Range` on the request side. `response.body` is always sent: the health map on `GET /health 200`, the `{ok, error}` map on the three 404s, the file bytes on the two media answers. `error` is any text that is not empty; the bridge says `not found`.

## Examples

Examples are named for their `$def`. Valid examples use made-up data and show what the schema accepts, not the exact headers of the Rust bridge: they retain `Server` and `Date`, and `get-media-id-404-valid.json` omits `Content-Length` and `Connection: close`. `get-404-valid-chunked` and `get-media-id-206-valid-keep-alive` show alternate framing. A refused example is its valid one with one change, and the name says the change.
