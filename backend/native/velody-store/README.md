# velody-store

What the gateway and the stage keep in SQLite, as the Python keeps it. Until a whole service is replaced, Python and Rust open the
same files, and each reads what the other has written. Here now: `support_store.rs`, `context_monitor.rs`, `memory.rs` with
`memory_views.rs` (what is distilled and the archive), `songs.rs` (`stage/song_library.py`, with `npz.rs` for the points beside a
dance), `shots.rs` (`stage/stage_shots.py`, in the song library's file), `editions.rs` (`stage/editions.py`), `recall.rs`, `growth.rs` and
`means.rs` (the last two keep a JSON file each, written as a whole, as does `dances.rs`, `stage/catalog.py`), `access.rs` (the files of
`access.py` and the gateway's token), and `db.rs` for all.

## How a store is written

- One file for each Python module. A struct holds the path (and what Python holds in memory between calls); the path is handed in.
- Every connection comes from `db::connect` and lives as long as Python's does: one for a method, none while a model is asked.
- SQL texts are Python's, the schema to the space (SQLite keeps it as written). Transactions are where Python's are: its
  `sqlite3` begins one before the first writing statement, so a read before it stands outside.
- The clock, new names and whatever asks another program are arguments (`now`, `record`, `capture`, `ask`).
- What is worked out before and after the SQL is a rule and lives in `velody-logic`.
- A failure says Python's class and words (`Error::as_python`).

The SQLite here is the crate's own (3.55), Python's is Ubuntu's (3.46). `db::connect` sets what differs: deleted words are
overwritten (`secure_delete`) and foreign keys are off. One difference stays: a searched word whose `LIKE` pattern is over 50,000
bytes is refused also where the only records looked at have no words; Python answers `[]` there.
Stored JSON with `NaN`, `Infinity` or a whole number beyond 64 bits is Python's alone: `serde_json` cannot hold it.
Names are Python's `uuid4().hex[:12]`: twelve hex digits of chance.

## How it is judged

The door answers scripts: `{"store": "support_store", "folder": ..., "calls": [{"call": "begin", "name": ..., ...}]}`, one line in,
one line out (`velody-door/src/store.rs`). The judge (`kit/v2/store.py` of the port's work folder) gives today's Python and the door
the same calls, each on a folder of its own, and compares every answer and then tables, schema, settings, files and which of the
deleted words are still in the file; lets one side go on where the other stopped; kills the door and looks for a prefix of the calls;
and lets both write at once. `velody-door/scripts/STORE.jsonl` keeps short scripts with Python's answers and rows for `cargo test`.

A new store: its file here, its calls in the door, its class in `store.py`, its entry in `ported.toml`.
