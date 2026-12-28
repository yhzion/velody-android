# Guards

What has gone wrong in Velody once is written down here, with what stops it from going wrong again. Checking that the guards are there is not the same as putting a failure back.

    python3 guards/run.py              rules, ruff, types, scripts, ledger, release, services and threads
    python3 guards/ledger.py --table   what kinds of failures there were, and what stands before them
    python3 guards/prove.py            replant failures with non-app guards (build first with tools/native/build.sh)
    python3 guards/prove.py --app      replant failures guarded only by app tests or Android lint, with Gradle

## What CI ran

Every pull request, push to `main` and manual run asks `guards` for the general checks and `test` for the ordinary tests, builds, lint and [contract checks](../backend/contracts/README.md#how-to-check). These include the Android tests on the unchanged app, not an app replant. A newer run of the same PR can cancel an older run. Main does its own checks even if a PR had the same source tree.

`guards/ci_scope.py plan` compares the checked-out commit with the PR base SHA (not the PR head) or the commit before a push. Both names of a rename count. A manual run, an unavailable base, or changes in `guards/`, `CHANGELOG.md` or `.github/workflows/ci.yml` select both proofs. Otherwise:

| Job | Also selected by | What it tries, after the general checks |
|---|---|---|
| `prove` | `backend/tests/`, `ruff.toml`, `pyrightconfig.json`, `.basedpyright/` or a file replanted by this job | All entries with a replant and at least one non-app guard. Only the non-app guards of a mixed entry are asked. |
| `prove_app` | `app/`, Gradle files and wrapper, or a file replanted by this job | All entries with a replant and only `app:` or `lint:` guards. Waits for `test` to pass first. |

The path selects a **job**, not individual incidents. A skipped job proves nothing. The `evidence` job requires the general checks and both outcomes to agree with the selection. A selected proof must finish successfully with a `red` result for each expected incident; an empty run, stale edit, missing result or already failing guard is not proof. `--wide` is an investigation, not this check.

Read the run summary and the artifacts for that attempt. `guard-scope` has the general log and `scope.json`: event, base, actual checkout, changed and matching paths, target incident IDs and fixes for each job, and reasons for entries or guards not replayed. `prove` and `prove-app` keep the transcripts when attempted. `ci-results` holds `results.json` with the PR head, job results and individual outcomes, including skipped checks. Match incident IDs to `guards/incidents/` at that checkout. Missing evidence is not a pass.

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

## Where a rule has to be broken

The line says why: `# guard: <rule>: <reason>` for `rules.py`, `# noqa: <rule>  <reason>` for Ruff, `# pyright: ignore[<rule>]  <reason>` for types, `@Suppress`/`tools:ignore` for the app. What the type
checker has said for long stands in `.basedpyright/baseline.json`: only what is new fails. After something of it was repaired: `python3 guards/run.py --settle`.
