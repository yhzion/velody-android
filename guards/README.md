# Guards

What has gone wrong in Velody once is written down here, with what stops it from going wrong again. Checking that the guards are there is not the same as putting a failure back.

    python3 guards/run.py              rules, ruff, types, scripts, ledger, release, services and threads
    python3 guards/ledger.py --table   what kinds of failures there were, and what stands before them
    python3 guards/prove.py            replant failures with non-app guards (build first with tools/native/build.sh)
    python3 guards/prove.py --app      replant failures guarded only by app tests or Android lint, with Gradle
    python3 guards/prove.py --rust     the Rust half of each entry (below)

## What CI ran

Every pull request, push to `main` and manual run asks `guards` for the general checks and `test` for the ordinary tests, builds (the Rust parts, their judges and the job queue among them), lint and [contract checks](../backend/contracts/README.md#how-to-check). These include the Android tests on the unchanged app, not an app replant. A newer run of the same PR can cancel an older run. Main does its own checks even if a PR had the same source tree.

`guards/ci_scope.py plan` compares the checked-out commit with the PR base SHA (not the PR head) or the commit before a push. Both names of a rename count. A manual run, an unavailable base, or changes in `guards/` or `.github/workflows/ci.yml` select all three proofs; a change of `CHANGELOG.md` selects `prove` and `prove_app`. Otherwise:

| Job | Also selected by | What it tries, after the general checks |
|---|---|---|
| `prove` | `backend/tests/`, `ruff.toml`, `pyrightconfig.json`, `.basedpyright/` or a file replanted by this job | All entries with a replant and at least one non-app guard. Only the non-app guards of a mixed entry are asked. |
| `prove-rust` | `backend/queue/`, `backend/native/`, `backend/contracts/`, `backend/velody_native.py`, `backend/tests/` or a file replanted by this job | The Rust half of every entry, and the historical Rust faults whose rule lives in Python now. `prove.py --judge` says whether enough of them are stopped. |
| `prove_app` | `app/`, Gradle files and wrapper, or a file replanted by this job | All entries with a replant and only `app:` or `lint:` guards. Waits for `test` to pass first. |

The path selects a **job**, not individual incidents. A skipped job proves nothing. The `evidence` job requires the general checks and every outcome to agree with the selection. A selected `prove` or `prove_app` must finish successfully with a `red` result for each expected incident, and `prove-rust` with the judge's verdict; an empty run, stale edit, missing result or already failing guard is not proof. `--wide` is an investigation, not this check.

Read the run summary and the artifacts for that attempt. `guard-scope` has the general log and `scope.json`: event, base, actual checkout, changed and matching paths, target incident IDs and fixes for each job, and reasons for entries or guards not replayed. `prove` and `prove-app` keep the transcripts and `prove-rust` its two reports when attempted. `ci-results` holds `results.json` with the PR head, job results and individual outcomes, including skipped checks. Match incident IDs to `guards/incidents/` at that checkout. Missing evidence is not a pass.

## Something was repaired

Write `CHANGELOG.md` in English. For each change, put the text without its bullet in `guards/updates.ko.json` as a key and the Korean in-app message as its value. Keep each change on one line. The release uses the English section on GitHub and the same section in Korean on the phone. Run `python3 guards/updates.py X.Y.Z ko` to preview it. A missing or stale translation blocks publication.

Each `Fixed` bullet needs an entry in `guards/incidents/`. Its `says` field identifies the **Korean** message, not the English text. `ledger.py` checks the translated bullets in the order and versions defined by `CHANGELOG.md`. See its example for the other fields.

1. Find the cause, not the symptom: what in the code let it happen, and why did nobody notice?
2. Choose the simplest guard that would have stopped it **without knowing it beforehand**. In this order:
   a type or a lint rule that is there (`ruff.toml`, `pyrightconfig.json`, `app/lint.xml`), a new rule in `rules.py`, a test that looks at everything of a kind (`backend/tests/test_guard_*.py`:
   every role, every message, every button), and only then a test of this one failure.
3. Put the failure back in `[incident.replant]`: as small as it was, at the place where it was, so that it runs until it does the harm. Run `python3 guards/prove.py <words of the cause>` (add `--app` for an app-only entry) and keep the `red` line for that incident. A filter that found nothing is not a demonstration.

A guard must hold when the code changes: it looks at what he sees, hears or gets, and not at how it is done inside. It waits for what it awaits and never for a time. When the code has moved on and a
replant is stale, say how the failure would look today; when it cannot happen any more, say `unproven = "..."`.

## What has moved to Rust

Put the Rust `guards` and `replant` under `[incident.rust]` beside the Python ones. While both files are there, CI asks both halves; when the Python file goes, the Rust half carries the entry.
Give a historical entry its `id` and `kind` from `rust-faults.toml`; use `rust-later-...` for a new failure. The replant changes product code only: put back the old fault, not a new way to turn the guard red.
An E-number counts only when the complete old code no longer compiles.
Name a denied `clippy:<lint>` or `rustc:<lint>`, a compiler error like `rustc:E0308`, an exact `cargo:<crate>::<module>::<test>`, or `check:rust`.
For a test in `tests/`, put the target before the name: `cargo:velody-queue::running_jobs::a_name`.
A compiler error or lint stands alone: the build stops there. For `cargo:` and `check:rust`, give a `marker` in the Rust half; several Cargo guards share it.
A test earns credit only for a bare `assert!` (the marker is its expression), or for `assert_eq!`, `assert_ne!`, `assert!` or `panic!` with a message in the test (the marker is that message). Anything else earns nothing.
`python3 guards/prove.py --rust [words]` keeps the Cargo build in each copy, with only loopback in its network namespace. Install `unshare` and `ip` and give Cargo the locked dependencies beforehand; the copies never fetch them.
`--rust --wide` asks only denied lints, `check:rust`, and tests in `guard_*` files or modules; a build that breaks does not count as a failed test.
Runs with words or `--wide` are for diagnosis: when they do not fail, they exit 2, not 0. A run fails when an entry that names a guard and a replant was not caught. A clean test that fails once has to pass twice
before it counts as the starting point, and it has to pass again right after every red: a slow machine earns nothing.

The faults that were found while the backend moved to Rust stay a fixed list of 126 (`rust-faults.toml`), even when a guard goes away; at least 114 of them have to be stopped. Some broke a rule that lives in Python now
(the contract checker): their entry says under `[incident.rust]` why no Rust guard can see them, and has Python guards and a replant for the place where the rule is. `prove.py --moved --report PYTHON.json` puts these back;
there only a failed assertion of the named test counts. `prove.py --rust --report RUST.json` does the others, and `prove.py --judge RUST.json PYTHON.json` counts both for this revision and shows them apart.
`ledger.py --table` counts the Rust half separately. Nine out of ten Rust entries must have a guard where their rule lives: a Rust one, or a Python one when the Rust half says that the rule has moved.

## Where a rule has to be broken

The line says why: `# guard: <rule>: <reason>` for `rules.py`, `# noqa: <rule>  <reason>` for Ruff, `# pyright: ignore[<rule>]  <reason>` for types, `@Suppress`/`tools:ignore` for the app. What the type
checker has said for long stands in `.basedpyright/baseline.json`: only what is new fails. After something of it was repaired: `python3 guards/run.py --settle`.
