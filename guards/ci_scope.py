"""CI's path decision, evidence of the replants, and the two reports made from the wire contracts."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

import ledger
import prove

ROOT = ledger.ROOT
sys.path.insert(0, str(ROOT / "backend"))

COMMON = ("guards/", ".github/workflows/ci.yml", "CHANGELOG.md")
PROVE = ("backend/tests/", "ruff.toml", "pyrightconfig.json", ".basedpyright/")
APP = ("app/", "gradle/", "gradlew", "gradlew.bat", "gradle.properties", "build.gradle.kts", "settings.gradle.kts")
APP_GUARDS = ("app:", "lint:")
# The Rust proof also answers for the crates and the contracts. A change of the changelog alone does not ask for it.
RUST = ("guards/", ".github/workflows/ci.yml", "backend/queue/", "backend/native/", "backend/contracts/", "backend/velody_native.py", "backend/tests/")


def outputs(**values: str) -> None:
    if path := os.environ.get("GITHUB_OUTPUT"):
        with open(path, "a") as out:
            for key, value in values.items():
                print(f"{key}={value}", file=out)


def git(root: Path, *args: str) -> str:
    return subprocess.run(["git", *args], cwd=root, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, check=True, text=True, timeout=60).stdout


def changed(root: Path, base: str) -> list[str] | None:
    """Both names of a rename count. An absent base never means an empty diff."""
    if not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", base) or not base.strip("0"):
        return None
    try:
        return list(filter(None, git(root, "diff", "--name-only", "--no-renames", "-z", f"{base}^{{commit}}", "HEAD", "--").split("\0")))
    except subprocess.CalledProcessError as exc:
        print(f"Cannot compare with {base}; asking for both proofs: {exc}", file=sys.stderr)
        return None


def targets(entries: list[dict], app: bool) -> list[dict]:
    # prove.py --app selects entries whose guards are ALL app or lint, not every replant of a Kotlin file.
    halves = (ledger.other_half(e, ROOT) for e in entries)
    return [e for e in halves if e["guards"] and prove.replants(e) and app == all(g.startswith(APP_GUARDS) for g in e["guards"])]


def rust_targets(entries: list[dict]) -> list[tuple[dict, list[dict]]]:
    """What prove-rust puts back, each with its replants: the Rust halves (--rust) and the historical faults whose rule lives in Python now (--moved)."""
    found = []
    for e in entries:
        if e.get("no_failure") or not ledger.is_rust(e):
            continue
        if ledger.rust_guards(e):
            items = ledger.rust_replants(e)
        else:
            half = ledger.other_half(e, ROOT)
            items = prove.replants(half) if e.get("id") in ledger.RUST_HISTORY and half["guards"] else []
        if items:
            found.append((e, items))
    return found


def plan(entries: list[dict], event: str, paths: list[str] | None) -> dict:
    """Which proofs a change asks for: ``prove``, ``rust`` and ``app``, each a job of ci.yml."""
    reason = "manual run" if event == "workflow_dispatch" else "base unavailable" if paths is None else "changed paths"
    result: dict = {"event": event, "selection": reason, "changed": paths, "not_replayed": {}}
    for name, app in (("prove", False), ("rust", False), ("app", True)):
        if name == "rust":
            rust = rust_targets(entries)
            cases, files, triggers = [e for e, _ in rust], {r["file"] for _, items in rust for r in items}, RUST
        else:
            cases = targets(entries, app)
            files, triggers = {r["file"] for e in cases for r in prove.replants(e)}, COMMON + (APP if app else PROVE)
        directories = tuple(t for t in triggers if t.endswith("/"))
        matched = [p for p in paths or [] if p in files or p in triggers or p.startswith(directories)]
        result[name] = {"selected": event == "workflow_dispatch" or paths is None or bool(matched), "matched": matched, "targets": {e["at"]: e["fixed"] for e in cases}}
    for e in entries:
        if e["at"] in result["prove"]["targets"]:
            if omitted := [g for g in e["guards"] if g.startswith(APP_GUARDS)]:
                result["not_replayed"][e["at"]] = {"fixed": e["fixed"], "mixed_entry_omits": omitted}
        elif e["at"] not in result["app"]["targets"] and e["at"] not in result["rust"]["targets"]:
            result["not_replayed"][e["at"]] = {k: e[k] for k in ("fixed", "no_failure", "unguarded", "unproven") if k in e}
    return result


def require_red(cases: list[dict], transcript: str) -> None:
    """An exit status of zero alone also describes an empty selection in prove.py."""
    expected = sorted(e["at"] for e in cases)
    seen = sorted(re.findall(r"^red +(\S+) +\d+\.\d s  ", transcript, re.M))
    n = len(expected)
    summary = transcript.rstrip().rpartition("\n")[2]
    if not n or expected != seen or re.search(r"^(GREEN |RED ALREADY )", transcript, re.M) or not summary.startswith(f"{n} of {n} failures were put back and stopped,"):
        raise ValueError(f"incomplete proof: expected {n} distinct incident results, saw {len(seen)} red; missing {sorted(set(expected) - set(seen))}")


def fields(contracts: Path) -> str:
    """List local declarations, not a guess at which branch or condition holds on the wire."""
    from contracts import check

    def names(keys: list[str]) -> str:
        return ", ".join("`" + k.replace("|", "\\|").replace("`", "&#96;") + "`" for k in sorted(keys)) or "—"

    directions, errors = check.load_lines(contracts)
    if not directions:
        raise ValueError(errors)
    rows = ["# Contract fields", "", "Local keywords at each schema pointer. Branches apply only within that branch; `if` tests do not declare fields."]
    for line, direction, spec in directions:
        path = f"{line}/{direction}.schema.json"
        ok, schema, why = check.load_schema(contracts / path, True)
        if not ok:
            raise ValueError(f"{path}: {why}")
        rows += ["", f"## `{path}` ({spec['kind']}, older: {spec['older']})", "", "| Schema pointer | Required here | Other properties here |", "|---|---|---|"]
        for pointer, node, condition in check.walk_nodes(schema):
            required = node.get("required", [])
            props = node.get("properties", {})
            if not condition and (props or required):
                rows.append(f"| {names([pointer or '/'])} | {names(required)} | {names([k for k in props if k not in required])} |")
    return "\n".join(rows) + "\n"


def previous(root: Path, folder: Path) -> tuple[str, str, Path | None]:
    """Use only local release tags, not a PR base, the tag on HEAD itself or the rules fixtures inside a tag."""
    head = git(root, "rev-parse", "HEAD").strip()
    for tag in git(root, "tag", "--list", "v*.*.*", "--merged=HEAD", "--sort=-v:refname").splitlines():
        if not re.fullmatch(r"v\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?", tag):
            continue
        revision = git(root, "rev-parse", f"refs/tags/{tag}^{{commit}}").strip()
        if revision == head:
            continue
        files = git(root, "ls-tree", "-r", "--name-only", revision, "--", "backend/contracts").splitlines()
        if not any(re.fullmatch(r"backend/contracts/(?!common/|rules/)[^/]+/[^/]+\.schema\.json", p) for p in files):
            return tag, revision, None
        archive = folder / "contracts.tar"
        git(root, "archive", "--format=tar", f"--output={archive}", f"{revision}:backend/contracts")
        with tarfile.open(archive) as tar:
            tar.extractall(folder / "released", filter="data")
        return tag, revision, folder / "released"
    raise ValueError("no previous release tag in the history; cannot establish compatibility")


def accepted(rows: list[tuple], tag: str, listed: Path) -> list[tuple]:
    """The breaks the owner took knowingly, for one release as the older side: named example by example, with the very place that breaks.
    With any other release the list says nothing, and an entry that does not break as listed fails the check."""
    if not listed.is_file() or (kept := json.loads(listed.read_text()))["baseline"] != tag:
        return rows
    left, said = dict(kept["examples"]), []
    for status, path, reasons in rows:
        if status == "FAIL" and reasons == [left.get(path)]:
            status, reasons = "ok", [f"{left.pop(path)}: breaks with {tag}, accepted in {listed.name}"]
        said.append((status, path, reasons))
    return said + [("FAIL", path, [f"{listed.name} accepts {where}, which does not break"]) for path, where in left.items()]


def compat(root: Path) -> int:
    from contracts import check

    contracts = root / "backend/contracts"
    with tempfile.TemporaryDirectory(prefix="contracts-") as temp:
        tag, revision, old = previous(root, Path(temp))
        print(f"Previous release: {tag} ({revision})")
        outputs(tag=tag, revision=revision, baseline="release" if old else "fixture")
        if old is None:
            print("Release comparison skipped: no published schemas. Checking only the rules/compat/released fixture.")
            old = contracts / "rules/compat/released"
        directions, errors = check.load_lines(contracts)
        if not directions:
            raise ValueError(errors)
        for line, direction, spec in directions:
            path = f"{line}/{direction}.schema.json"
            status = "included" if (old / path).is_file() else "skipped: absent from baseline"
            print(f"{path} ({spec['kind']}, older: {spec['older']}): {status}")
        rows = check.compat_mode(old, contracts, contracts)
        return check.report(accepted(rows, tag, root / "guards/contract_accepted.json"))


def main(args: list[str]) -> int:
    match args:
        case ["plan"]:
            event, base = os.environ["GITHUB_EVENT_NAME"], os.environ.get("CI_BASE", "")
            scope = plan(ledger.incidents(), event, changed(ROOT, base))
            print(json.dumps({"base": base or None, "head": git(ROOT, "rev-parse", "HEAD").strip(), **scope}, indent=2, ensure_ascii=False))
            outputs(selection=scope["selection"], **{name: json.dumps(scope[name]["selected"]) for name in ("prove", "rust", "app")})
        case ["require", ("prove" | "app") as mode, path]:
            require_red(targets(ledger.incidents(), mode == "app"), Path(path).read_text())
        case ["fields"]:
            print(fields(ROOT / "backend/contracts"), end="")
        case ["compat"]:
            return compat(ROOT)
        case _:
            sys.exit("usage: ci_scope.py plan | require prove|app LOG | fields | compat")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
