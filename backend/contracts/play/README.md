# Conversations

`python3 backend/contracts/play ADDRESS LINE FILE --token T` plays one side of `conversations/<line>/<name>.json` against `ADDRESS` (`host:port`) and holds the other side to the contract. It imports nothing of the backend. Exit 0 `PASS name`; 1 `FAIL name step N [link]: expected …; got …` (`step 0`: opening, `step end`: left over); 2 the file or the call is wrong. An answer to a request, or all that comes on one line, is at most 4 MiB, and a conversation ends within 60 s.

What a conversation asks is promised by a schema or by the README of the line. Texts the server writes, ids of cues and their number are not asked.

## Form

Keys of a file: `guards` (one sentence), `line`, `steps`, and if needed `links`, `messages`, `alone`.

- `messages`: named messages, read first from `conversations/<line>.messages.json` and then from the file. Where a step takes a message, a name may stand, with `with` to change single fields of it.
- `links`: name → `line`, `end` (of the `cast` line alone: `sender` or `receiver`), `query`, `token` (`false`, or another than the given one), `origin`, `host` (the name in the address), `path`, `status` (the opening must be answered with it: a number, or `{"$gt": n}`), `closed` (opens at its first `return`). Without `links` there is one, named as the line.
- `alone`: the server must serve nothing else meanwhile.

A file checks something: it has a step `expect` or `all`, or a link with `status`, and no `expect` or `all` is empty.

A step is one of these, with `on` to name the link:

| Step | What it does |
|---|---|
| `send` | a message, or a list of them; each must fit its schema. A list, and with `times` so many of each, goes in one write, `${n}` counting |
| `raw` | a text sent as it is, or a number of zero bytes sent as audio |
| `expect` | a message with the fields named, or a list of them in any order; `within` (ms, 3000, at most 5000), `save` (name → field), `times` expects it so many times, `${n}` counting |
| `all` | every message like this one, at least one, until another comes or 600 ms pass, all of them `within`; `save` keeps the list, `is` (field → list) asks for exactly these values, `some` asks one of them to be like this too, `standing` keeps of the cues of one stream with one `id` only the last |
| `stall`, `resume` | the link takes nothing more, so that what the server sends waits at the server, and takes again |
| `drop`, `return` | the line is cut without a close frame, and opened again |
| `restart` | the runner prints `restart`; the caller restarts the server and writes a line to stdin. Every line is dropped before |

`seen` beside `send` names a link: the messages go one at a time, each when that link has the one before.

`may` beside `expect`, `all` or `drop` lists messages that may come meanwhile. What may always come, because it changes nothing for the client, stands once per line under `may` in `conversations/<line>.messages.json`: `like` is the message, `same` the fields that must equal those of the last message of this type on this connection (`unsaid`: what the client has before any), `sent` what the link must have sent last of that type, `before` a type that must not have come yet. It takes nothing from a step: what a step asks is taken by the step, and `all` counts what is like its message. The README of the line says why each may come.

Values: `${run}` (new each run), `${address}`, `${name}` of a saved value, `${name.max}` of a saved list, and what the caller hands the runner as `--known NAME=VALUE`; `{"$gt": n}`, `{"$lt": n}`, `{"$ne": v}`, `{"$has": text}`. A written object is matched in part: what it does not name may be there. Numbers are compared by value. Of a bridge answer the header names are compared as written `Like-This`, whatever case the server sends; their values as sent. Every message that comes is held to its schema and must be taken by a step or by `may`, else the run fails, also at a `drop` and 400 ms after the last step. A bridge conversation has `send` (`method`, `path`, `headers`) and after each its `expect` (`status`, `headers`, `body`).

A conversation of `queue` (docs/job-queue.md 9.1) is one signed exchange per step pair: its `send` (`method`, `path` with query, `headers`, `body`, `signed` false to send none, `stream` true for `GET /v1/news`) is signed by the runner with the time, a fresh nonce and `Authorization: Velody-Queue <hex>` under the token, and its answer must carry the `X-Velody-Proof` of that nonce and fit `queue/exchange.schema.json` (of an open stream: every line of it). A `stream` send keeps its answer open; an `expect` with `frames` (a list, in order) takes that stream's `data:` frames and ignores `: beat`s; `drop` cuts the stream. `save` names a field of the answer (`body.id`) or of the answer as a whole (`status`).

## Cast

A conversation of `cast` declares its links, each with its `end`; the stage is the server, and the query names the device (`device`, and `tool` for a tool) or whom to watch (`watch`). Beside texts a sender `send`s binary frames and a receiver `expect`s them: `{"kind": 1 to 5, "at": time}`, with `body` as hex and, when sent, `zeros` bytes after it. Every frame, sent or received, is held to `../cast/frames.py`. A received frame also has `size`, the bytes of its content, and its `body` is the first 64 of them. A line with an `end` takes 64 MiB, for the pictures.

## Two lines, one order

A server reads each line on its own. When a step on one line is followed by one on another, the server may read the second first. So before another link speaks, a link asks something that is always answered:

- a page, after every `hello`: `archive` `count` without a token is answered `locked`;
- the control line: `wish` is answered `facts`;
- the phone: `ping`;
- a big screen has nothing to ask: it is dropped, and the phone's page hears `watched`.

## What a server is started with

- A home whose `.local/share/velody/` holds a copy of `home/` (cached songs, the list the radio goes on from and the songs played before), and whose `.config/velody/gateway.token` holds the token given to the runner.
- No records of what was said around him: `records` `list` is answered with an empty list (`touch`).
- It must reach no model, voice or song server: the conversations ask for none. The gateway stands without a stage.
- The server of an `alone` conversation is its own.

## What the conversations do not see

Whoever writes a new server tests these kinds himself:

- two messages at the same instant: what one line or one device may do while another is in the middle of it;
- a reader that does not read: a page or a big screen that takes nothing must not hold up the others;
- a clock that jumps: ages and times to live are not to follow the wall clock;
- a range past the end of a file, and other ranges the bridge's README does not promise;
- sound itself: what is heard, said and played.
