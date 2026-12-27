# bridge

The bridge is a small HTTP server beside the voice gateway: one request, one answer, nothing kept between calls. It serves dependency health and cached music tracks. Its contract is one document per exchange: the `request` and the `response` of the same call in one `$def`.

## The line

- Who may call: anybody who can reach the port. The bridge binds `0.0.0.0:8120` by default (`backend/server.py:30` (`DEFAULT_HOST`)) and checks no token, no `Origin`, no caller address (`backend/server.py:97` (`do_GET`), `backend/server.py:122` (`do_POST`)).
- Who calls in practice: the phone's media player, with URLs the gateway builds as `http://<public host>:8120/media/<id>` (`backend/actions.py:53` (`MEDIA_BASE`)). No in-tree code builds or parses an exchange: the app hands the URL to the Android `MediaPlayer` and reads nothing itself (`app/src/main/java/io/github/yhzion/velody/voice/MusicPlayer.kt:419` (`preheat`), `app/src/main/java/io/github/yhzion/velody/voice/MusicPlayer.kt:481` (`playTrack`)), so every message of the table below is sent by the bridge and read by nobody in this tree.
- Order: request, then answer. Every answer carries `Connection: close` (`backend/server.py:93` (`_send`)), so the connection is not reused — the media 404 does not: it sends `Content-Type` alone (`backend/media_route.py:31-35` (`handle`)). Calls are served concurrently (`backend/server.py:135` (`main`)).
- When it breaks: a dropped call loses only its answer; the next call starts fresh. The media 404 goes out without a `Content-Length`, so its caller reads to the end of the stream (`backend/media_route.py:31-35` (`handle`)). The client lags (`lines.json`: `older: client`), and a roll restarts the bridge first, then the stage, then the gateway (`deploy/roll.py:29` (`ORDER`)), so every answer must fit an older caller. `GET /sessions`, which an earlier release answered, is gone since `5b6faf4`; a call to it now receives the `GET * 404` answer.

## The messages

| Message | Direction | Sent by | Read by |
|---|---|---|---|
| `GET * 404` | exchange | `backend/server.py` (`do_GET`) | nobody in this tree |
| `GET /health 200` | exchange | `backend/server.py` (`do_GET`) | nobody in this tree |
| `GET /media/{id} 200` | exchange | `backend/media_route.py` (`handle`) | nobody in this tree |
| `GET /media/{id} 206` | exchange | `backend/media_route.py` (`handle`) | nobody in this tree |
| `GET /media/{id} 404` | exchange | `backend/media_route.py` (`handle`) | nobody in this tree |
| `POST * 404` | exchange | `backend/server.py` (`do_POST`) | nobody in this tree |

## What one end has and the other has not

Every response field is read by the caller, which is not in this tree. The places below are where the two ends disagree, decided by the code; they are stated, not repaired.

- `GET /health 200.request.headers`, `GET * 404.request.headers`: present, none of them read; the bridge routes on the path alone (`backend/server.py:98` (`do_GET`), `backend/server.py:120` (`do_GET`)).
- `GET /health 200.response.body.rex`, `GET /health 200.response.body.llm`, `GET /health 200.response.body.voice`, `GET /health 200.response.body.tts`, `GET /health 200.response.body.haru`, `GET /health 200.response.body.gateway`: each is one dependency probe's result, false or true; the boolean carries no closed value set (`backend/server.py:104` (`do_GET`)).
- `GET /media/{id} 200.response.body`, `GET /media/{id} 206.response.body`: the raw bytes of the cached file, written after the headers; an example shows them as a placeholder string (`backend/media_route.py:56` (`handle`)).
- `GET /media/{id} 206.request.headers`: a nonempty `Range` header is what makes the answer 206 (`backend/media_route.py:48` (`handle`)).
- `GET /media/{id} 404.request.headers`: present, not read (`backend/media_route.py:31` (`handle`)).
- `POST * 404.request.body`: read and discarded when `Content-Length` says at most 1 MiB, left unread above that (`backend/server.py:125` (`do_POST`)).
- `POST * 404.request.path`: not read; every POST receives the same 404 (`backend/server.py:122` (`do_POST`)).

## The answers

Six outcomes and no other: `GET /health` answers 200; `GET /media/<id>` answers 200, 206 or 404; any other GET and every POST answer 404.

- The id rule: the id is what follows `/media/` up to a `?`, with an `.ext` suffix split off, and must match `^[A-Za-z0-9_-]{6,20}$` (`backend/media_route.py:11` (`ID_RE`), `backend/media_route.py:16` (`resolve`)). An id beginning `velody-pod-` is refused without a lookup (`backend/media_route.py:17` (`resolve`)). A path with a further `/` leaves the id outside the rule and is refused the same way.
- In a range, an end past the file is cut to the last byte, and a suffix longer than the file is the whole file (`backend/media_route.py:45-47` (`handle`)). A start past the end is not promised: today's answer to it is malformed, with a `Content-Length` below 1 or a `Content-Range` that runs backwards (`backend/media_route.py:45-51` (`handle`)).
- `GET /media/<id>` is refused with the 404 JSON body when no cached file matches (`backend/media_route.py:31-35` (`handle`)); that answer carries `Content-Type` alone and no `Content-Length`.
- Range forms: `bytes=1000-1999` (bytes 1000 through 1999), `bytes=1000-` (1000 to the end of the file), `bytes=-500` (the last 500 bytes) (`backend/media_route.py:43` (`handle`)). The status is 206 whenever a `Range` header is present and nonempty, 200 when it is absent or empty. A `Range` the code cannot read — no digits around the `-`, or no `bytes=` prefix — answers 206 with the whole file (`backend/media_route.py:42-48` (`handle`)).
- `Content-Type` of each answer: the JSON answers `application/json; charset=utf-8` (`backend/server.py:91` (`_send`)); the media 404 `application/json` (`backend/media_route.py:33` (`handle`)); a served file the type guessed from its name, `audio/mp4` when the guess fails (`backend/media_route.py:38` (`handle`)).
- `Server` and `Date` are added by the library's `send_response`, not by this code (`http/server.py:563-564` (`send_response`)); `Server` carries `velody-bridge/0.2` (`backend/server.py:83` (`Handler`)).

## Headers and bodies

Each answer's `response.headers` is an open map that requires what a caller needs: `Content-Type` on every answer, and on the two media answers `Accept-Ranges` and `Content-Length`, which a player needs to seek, and on the 206 `Content-Range` (`backend/media_route.py:49-54` (`handle`)). The bridge sends `Content-Length` and `Connection: close` with its JSON answers too (`backend/server.py:90-94` (`_send`)); neither is required: nothing in this tree reads those answers (`deploy/roll.py:27` asks 8121, 8122, 8131 and 8130, not the bridge), and a body is complete by `Content-Length`, by chunks or by the end of the connection. An answer without `Connection`, or with `keep-alive`, is as good: the media player needs no close. Only the 206 asks for `Range` on the request side. `response.body` is always sent: the health map on `GET /health 200`, the `{ok, error}` map on the three 404s, the file bytes on the two media answers. `error` is any text that is not empty; the bridge says `not found`.

## Examples

Examples are named for their `$def`. The valid ones show what the bridge sends today, with made-up ids, model id and dates, but for two that show what another server may send (`get-404-valid-chunked`, `get-media-id-206-valid-keep-alive`); the `Content-Length` values match the example bodies. A refused example is its valid one with one change, and the name says the change.
