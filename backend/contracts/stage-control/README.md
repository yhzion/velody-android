# stage-control

The control line between the gateway and the stage. It carries the orders
that put something on a phone's screen and the stage's reports back. It is
fire-and-forget: a message that is not answered is not retried by name, only
by the line coming back (see Breakage).

## Who opens it

The gateway opens it. `StageLink` connects to `VELODY_STAGE_WS`, by default
`ws://127.0.0.1:8122/control` `backend/stage_link.py:23` (`STAGE_URL`). The
stage serves `0.0.0.0:8122` `backend/stage/director.py:1254` (`main`) and
routes `/control` straight to `control_link` `backend/stage/director.py:1052`
(`ws_handler`). `/control` is for this machine alone: the peer must be on
loopback and the request must name the stage by a loopback or `localhost`
host, and a page in a browser is refused even then — an `Origin` header
answers 403 (`backend/stage/director.py:1126` (`welcome`),
`backend/stage/director.py:1194` (`process_request`)). No token is read on
this path (`backend/stage/director.py:1127` (`welcome`)). Frames are capped
at 4 MiB on the stage `backend/stage/director.py:1254`
(`main`) and 16 MiB on the gateway `backend/stage_link.py:226` (`_run`).

## Message order

The gateway leads: `show` and `speech` put an answer or a lesson on the
screen, `saying` and `answered` move it with her voice, `question` asks with
buttons, `perform` and `prepare` stage songs, and `card`, `queue`, `support`
keep the screen current. The stage answers with `facts`, `lesson`, `sing`,
and `song`, and with `support` and `steer` for what he touched. `next`
announces the questions that may follow.

## Messages

| Message | Direction | Sent by | Read by |
|---|---|---|---|
| `answered` | gateway-to-stage | `backend/stage_link.py` (`answered`) | `backend/stage/director.py` (`control_link`) |
| `begin` | gateway-to-stage | `backend/stage_link.py` (`begin`) | `backend/stage/director.py` (`control_link`) |
| `card` | gateway-to-stage | `backend/stage_link.py` (`card`) | `backend/stage/director.py` (`control_link`) |
| `card_away` | gateway-to-stage | `backend/stage_link.py` (`card_away`) | `backend/stage/director.py` (`control_link`) |
| `clear` | gateway-to-stage | `backend/stage_link.py` (`clear`) | `backend/stage/director.py` (`control_link`) |
| `dance` | gateway-to-stage | `backend/stage_link.py` (`dance`) | `backend/stage/director.py` (`control_link`) |
| `facts` | gateway-to-stage | `backend/stage_link.py` (`facts`) | `backend/stage/director.py` (`control_link`) |
| `lyrics` | gateway-to-stage | `backend/stage_link.py` (`lyrics`) | `backend/stage/director.py` (`control_link`) |
| `navigation` | gateway-to-stage | `backend/stage_link.py` (`navigation`) | `backend/stage/director.py` (`control_link`) |
| `outside` | gateway-to-stage | `backend/stage_link.py` (`outside`) | `backend/stage/director.py` (`control_link`) |
| `perform` | gateway-to-stage | `backend/stage_link.py` (`perform`) | `backend/stage/director.py` (`control_link`) |
| `prepare` | gateway-to-stage | `backend/stage_link.py` (`prepare`) | `backend/stage/director.py` (`control_link`) |
| `question` | gateway-to-stage | `backend/voice_gateway.py` (`ask`), `backend/voice_gateway.py` (`end_question`) | `backend/stage/director.py` (`control_link`) |
| `queue` | gateway-to-stage | `backend/stage_link.py` (`queue`) | `backend/stage/director.py` (`control_link`) |
| `saying` | gateway-to-stage | `backend/stage_link.py` (`said`), `backend/stage_link.py` (`saying`) | `backend/stage/director.py` (`control_link`) |
| `scout` | gateway-to-stage | `backend/stage_link.py` (`scout`) | `backend/stage/director.py` (`control_link`) |
| `show` | gateway-to-stage | `backend/stage_link.py` (`show`), `backend/stage_link.py` (`teach`) | `backend/stage/director.py` (`control_link`) |
| `speech` | gateway-to-stage | `backend/stage_link.py` (`speech`), `backend/stage_link.py` (`thought`) | `backend/stage/director.py` (`control_link`) |
| `support` | gateway-to-stage | `backend/stage_link.py` (`support`) | `backend/stage/director.py` (`control_link`) |
| `wish` | gateway-to-stage | `backend/stage_link.py` (`wish`) | `backend/stage/director.py` (`control_link`) |
| `facts` | stage-to-gateway | `backend/stage/director.py` (`_look`), `backend/stage/director.py` (`_tell_facts`), `backend/stage/director.py` (`ask`), `backend/stage/director.py` (`control_link`) | `backend/stage_link.py` (`_read`) |
| `lesson` | stage-to-gateway | `backend/stage/director.py` (`ask`), `backend/stage/director.py` (`leave`), `backend/stage/lesson.py` (`_ready`), `backend/stage/lesson.py` (`_stage`), `backend/stage/lesson.py` (`_tell`), `backend/stage/lesson.py` (`answered`), `backend/stage/lesson.py` (`begin`), `backend/stage/lesson.py` (`prepare`) | `backend/stage_link.py` (`_read`) |
| `next` | stage-to-gateway | `backend/stage/director.py` (`announce`) | `backend/stage_link.py` (`_read`) |
| `sing` | stage-to-gateway | `backend/stage/performance.py` (`_tell_gateway`) | `backend/stage_link.py` (`_read`) |
| `song` | stage-to-gateway | `backend/stage/director.py` (`sing`), `backend/stage/performance.py` (`sing`) | `backend/stage_link.py` (`_read`) |
| `steer` | stage-to-gateway | `backend/stage/director.py` (`page_link`) | `backend/stage_link.py` (`_read`) |
| `support` | stage-to-gateway | `backend/stage/cards.py` (`touched`) | `backend/stage_link.py` (`_read`) |

## Where the two ends disagree

A field is listed here only when one end sends it and the other never reads
it, or the receiver reads it when it is there although no sender sends it.
The schemas already say which fields are required and closed; this says what
each end does with the rest.

- `show.key`, `show.model`: no sender sends them; `ask` reads
  `req.get("key")` and `req.get("model")` when they are there, falling back
  to the screen model `backend/stage/director.py:488` (`ask`),
  `backend/stage/director.py:510` (`ask`).
- `perform.track.thumbnail`, `perform.track.playlist`, `perform.track.ts`,
  `perform.track.edition`, `prepare.track.thumbnail`,
  `prepare.track.playlist`, `prepare.track.ts`, `prepare.track.edition`: sent
  by `backend/stage_link.py:130` (`perform`) and
  `backend/stage_link.py:133` (`prepare`), and `control_link` hands the whole
  `track` to the performance `backend/stage/director.py:1012` (`control_link`),
  `backend/stage/director.py:1014` (`control_link`). Only `edition` is ever
  looked at, by `playable` when it picks an approved edition
  `backend/stage/editions.py:704` (`playable`); the other three are not read.
- `lyrics.track.title`, `lyrics.track.artist`, `lyrics.track.duration_ms`,
  `lyrics.track.url`, `lyrics.track.path`, `lyrics.track.video`,
  `lyrics.track.video.title`, `lyrics.track.video.channel`,
  `lyrics.track.thumbnail`, `lyrics.track.radio`, `lyrics.track.playlist`,
  `lyrics.track.ts`: sent by `backend/stage_link.py:153` (`lyrics`); the
  receiver passes the whole `track` to `late_lyrics`
  `backend/stage/director.py:1028` (`control_link`), which hands it to
  `Performance.take` `backend/stage/performance.py:513` (`late_lyrics`);
  `take` reads `lyrics` and `lyrics_check` and their `confirmed`
  `backend/stage/performance.py:177-183` (`take`), and the rest of the track
  is not read.
- `support.state.on`, `support.state.listening`, `support.state.situation`,
  `support.state.label`, `support.state.hint`, `support.state.record`,
  `support.state.situations`, `support.state.situations.worship`,
  `support.state.situations.meeting`, `support.state.situations.lecture`,
  `support.state.situations.singing`, `support.state.situations.driving`,
  `support.state.situations.talk`: built from live state by
  `backend/support.py:286` (`tell_stage`); the receiver stores the whole
  `state` and forwards it to the page without reading a field
  `backend/stage/director.py:989` (`control_link`),
  `backend/stage/cards.py:265` (`support`).
- `queue.jobs[]`, `queue.jobs[].id`, `queue.jobs[].t`, `queue.jobs[].s`,
  `queue.jobs[].p`, `queue.jobs[].do`: sent by `backend/stage_link.py:173`
  (`queue`); the receiver stores the whole `jobs` list and forwards it
  without reading a field `backend/stage/director.py:991` (`control_link`),
  `backend/stage/cards.py:269` (`queue`).
- `question.buttons[]`, `question.buttons[].label`,
  `question.buttons[].answer`: sent by `backend/voice_gateway.py:929` (`ask`);
  the receiver takes `id`, `text`, and `buttons` whole and puts them on the
  page, reading no button field `backend/stage/director.py:300` (`question`).
  The closing shape comes from `backend/voice_gateway.py:961`
  (`end_question`).
- `card.card.at`, `card.card.buttons[]`, `card.card.buttons[].label`,
  `card.card.buttons[].do`, `card.card.buttons[].value`, `card.card.term`,
  `card.card.record`, `card.card.location.accuracy`: sent by
  `backend/stage_link.py:177` (`card`); `put` lays the card through `plain`,
  which reads `kind`, `title`, `text`, `buttons`, and `rows` and forwards
  `buttons` whole `backend/stage/director.py:992` (`control_link`),
  `backend/stage/cards.py:307` (`put`), `backend/stage/cards.py:167`
  (`plain`).
- `lesson.news`: sent by `backend/stage/lesson.py:527` (`_stage`); the
  receiver reads `steps`, `say`, `cannot`, `failed`, and `gone`, never `news`
  `backend/teaching.py:125` (`hears`).
- `song.track.lyrics`, `song.track.lyrics[]`, `song.track.lyrics[].t_ms`,
  `song.track.lyrics[].text`: sent with the finished song; the receiver
  handles `url`, `path`, `title`, and `id` and never reads `lyrics`
  `backend/stage_link.py:282` (`_read`), `backend/actions.py:3173`
  (`on_song`).

## Breakage

The gateway retries the line every second `backend/stage_link.py:226` (`_run`).
`backend/stage_link.py:24` (`FRESH_S`) and the outbox holds at most 128
`backend/stage_link.py:27` (`MAX_OUTBOX`). While the line is down, `_send`
still queues every message, of every type, but a new `perform`, `clear`,
`queue`, `support`, or `outside` replaces the older one of the same type for
the same device, and a `clear` without `song` also replaces the pending
`perform` and `prepare` for it; other types only pile up
`backend/stage_link.py:202-209` (`_send`). An entry older than `FRESH_S`
leaves the queue when the next message is sent, when the line drops, and in
`_write`, and whoever waited for its answer is settled with `None`
`backend/stage_link.py:210-213` (`_send`), `backend/stage_link.py:248-256`
(`_lost`), `backend/stage_link.py:258-270` (`_write`). Everything still fresh
is sent when the line is back, whatever its type — a `show` queued while the
line was down arrives too. When the line comes back, `stage_is_back` says
again `outside`, the support state, and the queue, and forgets
`now_playing` so the phone's next report stages the song again
`backend/actions.py:3059` (`stage_is_back`).

## Shapes worth naming

`question` has two shapes, with `done` sometimes; `question.device` and
`question.ttl_s` are read from the gateway's ask. `facts.empty` is there
only when the stage says so itself. Of `sing`, the fields `from`, `till`,
`words`, `lines`, and `calls` are there only with a sing-along moment, and
`lines[]` and `calls[]` are arrays of words; the schema refuses a `sing`
with a `track_id` of its own and no moment. `queue.jobs[].do` is sometimes;
a dev-inbox `card` has `rows` and `buttons` sometimes, and `buttons[].do`
is a closed set.

## What a stage keeps beside the schemas

The conversations in `play/` hold a server to these.

- The stage takes the messages of the line in the order they come, so a `wish` is answered after an earlier `clear` has been done (`backend/stage/director.py:977` (`control_link`), `backend/stage/director.py:1041` (`control_link`)).
- `card_away` with an empty `id` takes every card off: the gateway sends it so when conversation support has nothing more to show (`backend/stage/director.py:995-997` (`control_link`), `backend/stage/cards.py:303` (`away`), `backend/support.py:412` (`_told_to`)).
- When the last control line is gone the stage empties the `queue` of every page (`backend/stage/director.py:1044-1046` (`control_link`)): nobody is left to tell of the sub-tasks. A line that goes while another is open empties nothing. The gateway says the queue again when it is back (`backend/actions.py:3070` (`stage_is_back`)).
- A card the page puts away or has read is told to the gateway as `support` with `do` `card_away` or `card_read` and the card's id as `value`: the gateway lays some cards again after a restart, and none he is done with (`backend/stage/cards.py:383` (`touched`), `backend/actions.py:3091-3094` (`on_support`)).
- A `support` from a page goes to every control line that is open (`backend/stage/director.py:320` (`tell`)).
- No page of a browser gets the control line, under no spelling of its path: `/%63ontrol` opens no line for it either. The stage compares the path as it stands, without decoding it (`backend/stage/director.py:1052` (`ws_handler`), `backend/stage/director.py:1127` (`welcome`)); today it answers that spelling 404.

Asking queue pills and decision rows use `job_ask`; decision buttons use
`job_answer`. A pill opens a question, never approves it.
