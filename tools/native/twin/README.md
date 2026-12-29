# The twin

Old and new server, each whole in a sealed world of its own (`tools/native/world`), given the same scene. What they send, ask,
start and leave is written down, made comparable and compared.

    python3 tools/native/twin/run.py [SCENE ...]    today's Python against itself (SCENE: a number or a file name in scenes/)
    ... --rust [SCENE ...]                          today's Python against the Rust gateway; a part that is missing is said as
                                                    `not there yet: G4 on_audio` (exit 3), not as a difference
    ... --rust-stage [SCENE ...]                    scenes with a stage: today's gateway, the Rust stage; with --rust, both new
    ... --cheats [SCENE ...]                        each fault of cheats.json, planted in a copy of the Python, must be noticed
    ... --times N, --keep DIR                       N runs in a row; keep records and logs (DIR/<scene>-<run>/{old,new}/)

It needs user namespaces, as the world does. Scenes with `"stage": true` also run today's stage, which needs Pillow: set
`VELODY_JUDGE_PYTHON` to a Python that has it (CI's judge venv).

## A scene: `scenes/NAME.json`

    {"about": "...", "stage": false, "home": {"rel/path": "text or JSON"}, "programs": [...], "outside": [...], "steps": [...]}

`outside`: rules of the made-up internet, the first that fits wins (fields at the top of `services.py`): `service` (mind, stage,
ear, polish, stt, tts, ...), `has` (words in what is asked), `objects` or `text`, `status`, `end: cut`, `hold: name`, `times`.
`programs`: as `world/fakes.py`; a start or request that nothing takes fails the scene.

`steps`, each waiting for what it names (30 s, or `within`), never for a length of time:

    {"open": "phone"}            also "page" (stage), another name for a second link; "token", "origin", "query"
    {"send": {...}}              to the phone's line; "on": "page" or "stage" for another. "${x}": a value saved before
    {"say": ["words", 9, {"words": "...", "frames": 20}]}     speech (a tone per utterance) and frames of silence, in real time
    {"mic": true|false}, {"raw": "text"}, {"hex": "00"}, {"cut": "phone"}, {"close": "page"}
    {"wait": {"phone": {match}}, "save": {"x": "id"}}         the next message holding these fields; also "page", "stage"
    {"wait": {"sound": 8}}, {"wait": {"outside": "mind", "nth": 2}}, {"wait": {"program": "gh"}}, {"wait": {"closed": "phone"}}
    {"release": "name"}, {"clock": 200}, {"stop": "stage"}, {"start": "stage"}

The first step begins when the gateway has its stage line and nothing new has come for 1.5 s; the record ends the same way.

## What is compared

Each link's messages in order, the made-up recordings by text and frames; the stage line; requests by service; program starts;
files of HOME (databases by their rows); warnings and errors of the logs; how the servers ended and what they left running.
A step that takes one side much longer (over 1.5 s and 35 %), twice in a row, is a difference: a wait that was made longer
shows only so. Ids, counters, times and folders are made equal (`compare.py`). Whatever else differs between two runs of the
Python stands in `noise.json` with its reason, and only that is ignored.

Not judged: picture and sound quality, true providers, load, the order between sockets, scenes that are not written.
