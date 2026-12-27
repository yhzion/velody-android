# Guards

What has gone wrong in Velody once is written down here, with what stops it from going wrong again. CI asks all of it for every pull request.

    python3 guards/run.py              what can be seen without running her: rules, ruff, types, scripts, ledger, release (15 s)
    python3 guards/ledger.py --table   what kinds of failures there were, and what stands before them
    python3 guards/prove.py            puts every past failure back into a copy of the code and sees its guards go red
    python3 guards/prove.py --app      the same for the app, with Gradle

## Something was repaired

Every line under `Fixed` in `CHANGELOG.md` needs an entry in `guards/incidents/`; without one CI fails. `ledger.py` says how an entry looks.

1. Find the cause, not the symptom: what in the code let it happen, and why did nobody notice?
2. Choose the simplest guard that would have stopped it **without knowing it beforehand**. In this order:
   a type or a lint rule that is there (`ruff.toml`, `pyrightconfig.json`, `app/lint.xml`), a new rule in `rules.py`, a test that looks at everything of a kind (`backend/tests/test_guard_*.py`:
   every role, every message, every button), and only then a test of this one failure.
3. Put the failure back in `[incident.replant]`: as small as it was, at the place where it was, so that it runs until it does the harm. `python3 guards/prove.py <words of the cause>` must say `red`.

A guard must hold when the code changes: it looks at what he sees, hears or gets, and not at how it is done inside. It waits for what it awaits and never for a time. When the code has moved on and a
replant is stale, say how the failure would look today; when it cannot happen any more, say `unproven = "..."`.

## What has moved to Rust

Put the Rust `guards` and `replant` under `[incident.rust]` beside the Python ones. While both files are there, CI asks both halves; when the Python file goes, the Rust half carries the entry.
Name a denied `clippy:<lint>` or `rustc:<lint>`, a compiler error like `rustc:E0308`, an exact `cargo:<crate>::<module>::<test>`, or `check:rust`.
For a test in `tests/`, put the target before the name: `cargo:velody-queue::running_jobs::a_name`.
`python3 guards/prove.py --rust [words]` keeps the Cargo build in each copy, with only loopback in its network namespace. Install `unshare` and `ip` and give Cargo the locked dependencies beforehand; the copies never fetch them.
`--rust --wide` asks only denied lints, `check:rust`, and tests in `guard_*` files or modules; a build that breaks does not count as a failed test.
`ledger.py --table` counts the Rust half separately. Once there are ten Rust entries, nine out of ten must have a Rust guard too.

## Where a rule has to be broken

The line says why: `# guard: <rule>: <reason>` for `rules.py`, `# noqa: <rule>  <reason>` for Ruff, `# pyright: ignore[<rule>]  <reason>` for types, `@Suppress`/`tools:ignore` for the app. What the type
checker has said for long stands in `.basedpyright/baseline.json`: only what is new fails. After something of it was repaired: `python3 guards/run.py --settle`.
