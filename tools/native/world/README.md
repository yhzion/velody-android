# The sealed made-up world

What the Rust asks of the outside is judged in a world that nothing leaves: a made-up internet, mail server, programs, HOME and clock.
Compared per case: the answers (or kind of error), the requests per host in order (method, path, headers, body), how long a client
waited before it gave up, how long a call took, the programs started (argv, names of the environment, stdin, how ended) and the files
left in HOME (a SQLite database by its rows).

    python3 tools/native/world/check.py [SLICE ...]           CI: replay the kept cases against the Rust; no product Python needed
    ... --renew [SLICE ...]                                   after a wanted change: show the difference, keep what the Rust does now
    ... --record SLICE CASES                                  write the kept cases from today's Python
    ... --judge SLICE CASES [only=call,call recorded vary=45 seen=12]   today's Python against the Rust, every case and variant
    ... --cheats SLICE                                        each fault of slices/SLICE_cheats.json must turn the replay red
    ... --selftest                                            nothing gets out; clock, certificates, programs, protocols

It needs user namespaces (`kernel.apparmor_restrict_unprivileged_userns=0`); a machine without them fails, it never passes.

Kept cases: `backend/native/velody-world-door/cases/SLICE.jsonl`, a case and what was done (`want`) per line. `--record` takes of all
cases and variants the few that notice as much: the Python is changed one place at a time (the functions under `outside` in
`ported.toml`), and cases that answer otherwise are kept, the lightest first (what several cases
share stands once, on a line of its own). `cargo test` holds that every function under `outside`
is entered by a kept case, apart from what `not_yet.json` names (parts not brought into this world yet; the list only shrinks). A case made for what no change of the Python can show (a limit, a rounding, a caller who leaves) is
marked `"keep": true` where it is made: it is always kept, and `--record` writes nothing if it cannot be.

The replay of all slices stays under three minutes: it runs 48 worlds side by side (a slice gets one per 8 s of waiting, the slowest
cases first; a case that differs in time alone is asked again with few beside it), and a slice may keep no more than 400 kB and 200 s
of calls, none of them more than 35 s by itself (`record.py` fills to 180; `cargo test` refuses more). Once the Python is gone the kept cases are what guards; `--renew` writes them.

## A new slice

1. `slices/SLICE.py`, the Python side: lines `PORTS = [80, 443]` and `MODULES = ["weather"]` (the tables of `ported.toml` it covers;
   both JSON lists, read as text), `reset()` (reload modules that keep
   state), `call(name, args, kwargs)` (as the product's callers call it, with no injected `fetch`), `said(error)` (the kinds callers
   tell apart; words of a library are not compared, ours are).
2. `backend/native/velody-world-door/src/SLICE.rs`, the Rust side: `call(state, name, args) -> Value` saying `{"got": ..}` or
   `{"raises": kind, "text": ..}` in the same words; a match arm in `main.rs`, where each case gets a state of its own. What goes on
   after an answer must be awaited before the case ends. A replay has no product Python: where a case needs a second program
   (a race for one file), the door starts itself, and the Python only when `VELODY_WORLD_OTHER=python`.
3. A case file (generate it), then `--judge` until green, then `--record`.
4. A few faults in `slices/SLICE_cheats.json` (`name`, `file`, `old`, `new`), then `--cheats`.

## A case

    {"name": "go-kind", "call": "navigation.destination", "args": ["주유소", true, {"lat": 37.5, "lon": 127.0}], "kwargs": {},
     "answers": [{"host": "overpass-api.de", "method": "POST", "path": "/api/interpreter", "body_has": "around:2000,", "json": {}}],
     "programs": [{"program": "gh", "argv_has": ["pr"], "stdout": "[]", "exit": 0}],
     "home": {".config/velody/token": "made-up"}, "clock": "2026-12-22T14:00:00+09:00", "vary": true}

- `calls: [{call, args, kwargs}, ...]` instead of `call`: several calls on one state (caches).
- Answers: the first entry that matches and has `times` left; the fields and ways (`late`, `silent`, `cut`, `reset`, `longer`, `sse`,
  `ws`, ...) stand at the top of `outside.py`, mail at the top of `smtp.py`. `host` is the `Host` header: `"127.0.0.1:10100"` for a
  local service (name the port in `PORTS`). A request or program start that nothing takes fails the case; so give every fallback an
  answer, for the varied cases go there.
- Programs: the fields at the top of `fakes.py`; only those a case names exist on PATH, beside the few real ones of `check.py`.
- `"names": {"rebind.example": ["93.184.215.14", "127.0.0.1"]}`: what that name resolves to, query by query (the last repeats).
- `"away": [8130]`: nothing listens on these ports of the slice in this case (connection refused).
- `"unordered": true`: the calls ask one host several things at once, so each host's requests are compared as a set.
- `clock` sets the wall clock of the program at the start of the case, noon of 2026-12-29 where a case names none; timeouts run in real
  time, so a silent answer costs as long as the client waits. Programs start in the tree, from wherever `check.py` is called.
- `vary: true` makes that case's answers late, silent, cut, torn down, empty, not JSON, of another status, too large, of a wrong
  length, and its JSON short of fields or of wrong types (`vary.py`). Turn it on for a few cases per call, not for all.

## Reading a difference

    --- go-kind#0:json23:elements.0={}          case # which answer : what was done to it
        result [0].got.name: python "A" | rust "B"

The first line that differs is usually the cause. `asked what nobody expected` for both sides means the case lacks an answer. A
difference in time alone is asked again, alone, before it counts. Run one case with `only=` and `recorded`. A difference that the
Python's own randomness or a value no caller can use makes (see `slices/places.py`) is settled in the adapter, with the reason beside
it, and nowhere else.

## The world, and what it does not do

`world.py`: network space with `lo` alone, every name resolving to 93.184.215.14 on it; every home, /tmp and /run emptied (but the
tree and the run's own room); no capability. Certificates of a run's own authority (`SSL_CERT_FILE`: urllib and velody-out both read
it). `clock.c` (preload) moves `clock_gettime`, `gettimeofday`, `time` and converts the absolute waits back, the futex call included:
without that, a moved clock hangs Rust's std. After a jump send `SIGRTMIN+5`.

Not judged: the log, picture and sound, numbers beyond 2^63 (Python keeps every digit), `NaN` in an answer (Python reads it,
serde_json refuses it), a database's schema beyond its columns. A static program or a direct system call would not hear the clock or
the preload.
