"""Reuse only successful CI evidence for the same code and tool environment.

An unavailable API or an old evidence record means ``skip=false``: the ordinary
checks still run.  Downloaded artifacts are read as data, never executed.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "guards"))
import ci_scope  # noqa: E402
import ledger  # noqa: E402

CI_PATH = ".github/workflows/ci.yml"
RELEASE_PATH = ".github/workflows/release.yml"
JOB_LABELS = {
    "guards": "velody-isolated",
    "test": "velody",
    "prove": "velody",
    "prove-rust": "velody-isolated",
    "prove_app": "velody-isolated",
    "evidence": "velody-isolated",
}
TEST_OUTPUTS = (
    "native",
    "judges",
    "queue_programs",
    "android",
    "fields",
    "screen_core",
    "syntax",
    "compat",
    "release",
    "queue",
    "backend",
    "examples",
    "checker",
    "revision",
    "fixture",
    "tag",
)
SUCCESS_OUTPUTS = tuple(name for name in TEST_OUTPUTS if name not in {"release", "fixture", "tag", "revision"})
SHA = re.compile(r"^[0-9a-f]{40}$")
DIGEST = re.compile(r"^[0-9a-f]{64}$")


def git(*args: str) -> str:
    return subprocess.run(["git", *args], cwd=ROOT, check=True, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=30).stdout.strip()


def api(path: str) -> Any:
    done = subprocess.run(["gh", "api", path], check=True, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=30)
    return json.loads(done.stdout)


def api_download(path: str, destination: Path) -> None:
    with destination.open("wb") as output:
        subprocess.run(["gh", "api", path], check=True, stdout=output, stdin=subprocess.DEVNULL, timeout=120)


def job_list(value: Any) -> list[dict]:
    if isinstance(value, dict):
        value = value.get("jobs", [])
    if not isinstance(value, list) or not all(isinstance(item, dict) for item in value):
        raise ValueError("invalid jobs response")
    return value


def version(command: list[str]) -> str | None:
    try:
        done = subprocess.run(command, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=12)
    except OSError:
        return None
    except subprocess.SubprocessError:
        return None
    # "Picked up JAVA_TOOL_OPTIONS" carries one runner instance's home folder: not a version, and not for a public record.
    lines = [line.strip() for line in (done.stdout + done.stderr).splitlines() if line.strip() and not line.startswith("Picked up ")]
    return " | ".join(lines[:2])[:400] if done.returncode == 0 and lines else None


def python_packages() -> list[list[str]]:
    code = "import importlib.metadata as m,json;print(json.dumps(sorted((p.metadata['Name'] or '',p.version) for p in m.distributions() if p.metadata['Name']),ensure_ascii=True))"
    done = subprocess.run([sys.executable, "-c", code], check=True, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=20)
    return json.loads(done.stdout)


def environment() -> dict:
    """Record versions and a package digest, never paths or credentials."""
    packages = python_packages()
    package_digest = hashlib.sha256(json.dumps(packages, separators=(",", ":"), ensure_ascii=True).encode()).hexdigest()
    tools = {
        "python": sys.version,
        "python_packages": package_digest,
        "node": version(["node", "--version"]),
        "npm": version(["npm", "--version"]),
        "npx": version(["npx", "--version"]),
        "uv": version(["uv", "--version"]),
        "uvx": version(["uvx", "--version"]),
        "cargo": version(["cargo", "--version"]),
        "rustc": version(["rustc", "--version"]),
        "java": version(["java", "-version"]),
        "git": version(["git", "--version"]),
        "gh": version(["gh", "--version"]),
        "aapt2": version(["aapt2", "version"]),
        "adb": version(["adb", "version"]),
        "os": [platform.system(), platform.release(), platform.machine()],
        "runner_os": os.environ.get("RUNNER_OS"),
        "runner_arch": os.environ.get("RUNNER_ARCH"),
    }
    wrapper = ROOT / "gradle/wrapper/gradle-wrapper.properties"
    tools["gradle_wrapper"] = wrapper.read_text(encoding="utf-8") if wrapper.is_file() else None
    canonical = json.dumps(tools, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    return {
        "fingerprint": hashlib.sha256(canonical.encode()).hexdigest(),
        "runner": os.environ.get("RUNNER_NAME"),
        "tools": tools,
    }


def parse_environment(value: object) -> dict:
    if isinstance(value, str):
        value = json.loads(value)
    if not isinstance(value, dict) or not isinstance(value.get("fingerprint"), str) or not DIGEST.fullmatch(value["fingerprint"]):
        raise ValueError("missing environment fingerprint")
    if not isinstance(value.get("tools"), dict):
        raise ValueError("missing environment tools")
    return value


def current_scope(base: str) -> dict:
    if not SHA.fullmatch(base):
        raise ValueError("invalid base revision")
    return ci_scope.plan(ledger.incidents(), "push", ci_scope.changed(ROOT, base))


def current_context(job: str, base: str, recorded: dict) -> dict:
    repo = os.environ["GITHUB_REPOSITORY"]
    run_id = os.environ["GITHUB_RUN_ID"]
    run = api(f"repos/{repo}/actions/runs/{run_id}")
    if run.get("head_sha") != git("rev-parse", "HEAD") or (run.get("head_repository") or {}).get("full_name") != repo:
        raise ValueError("unexpected current run identity")
    if job == "release":
        if run.get("event") != "push" or run.get("path") != RELEASE_PATH or os.environ.get("GITHUB_REF_TYPE") != "tag":
            raise ValueError("release reuse is only for tag pushes")
    elif run.get("event") != "push" or run.get("path") != CI_PATH or os.environ.get("GITHUB_REF") != "refs/heads/main":
        raise ValueError("CI reuse is only for main pushes")
    jobs = job_list(api(f"repos/{repo}/actions/runs/{run_id}/attempts/{run['run_attempt']}/jobs?per_page=100"))
    name = "release" if job == "release" else job
    current_job = next((item for item in jobs if item.get("name") == name and item.get("runner_name") == os.environ.get("RUNNER_NAME")), None)
    if current_job is None:
        raise ValueError("current runner is not visible")
    labels = set(current_job.get("labels") or [])
    if job == "release":
        if "velody-release" not in labels:
            raise ValueError("wrong release runner")
    elif JOB_LABELS[job] not in labels:
        raise ValueError("wrong CI runner class")
    return {
        "repo": repo,
        "run": run,
        "head": run["head_sha"],
        "tree": git("rev-parse", "HEAD^{tree}"),
        "base": base,
        "scope": current_scope(base),
        "environment": recorded,
        "labels": labels,
        "job": job,
    }


def valid_test_outputs(outputs: dict) -> None:
    if any(outputs.get(name) != "success" for name in SUCCESS_OUTPUTS):
        raise ValueError("incomplete test outputs")
    if not isinstance(outputs.get("tag"), str) or not outputs["tag"] or not isinstance(outputs.get("revision"), str) or not outputs["revision"]:
        raise ValueError("missing compatibility evidence")
    if not ((outputs.get("release") == "success" and outputs.get("fixture") == "skipped") or (outputs.get("release") == "skipped" and outputs.get("fixture") == "success")):
        raise ValueError("ambiguous compatibility evidence")
    # Tags may have changed since the PR even when its tree and base are identical.
    with tempfile.TemporaryDirectory(prefix="reuse-baseline-") as folder:
        tag, revision, released = ci_scope.previous(ROOT, Path(folder))
    baseline = "release" if released is not None else "fixture"
    if (outputs["tag"], outputs["revision"]) != (tag, revision) or outputs[baseline] != "success":
        raise ValueError("compatibility baseline changed")


def valid_candidate(record: dict, api_jobs: list[dict], current: dict, job: str, record_tree: str) -> dict:
    """Validate one downloaded record without executing any of its contents."""
    candidate_run = current["candidate_run"]
    if record.get("event") != "pull_request" or record.get("pr_head") != candidate_run.get("head_sha"):
        raise ValueError("wrong PR identity")
    if record.get("run") != str(candidate_run["id"]) or record.get("attempt") != str(candidate_run["run_attempt"]):
        raise ValueError("wrong run attempt")
    if record.get("base") != current["base"] or record_tree != current["tree"]:
        raise ValueError("code or base changed")
    jobs = record.get("jobs")
    if not isinstance(jobs, dict) or not {"guards", "test", "prove", "prove-rust", "prove_app"} <= jobs.keys():
        raise ValueError("incomplete evidence")
    by_name = {item.get("name"): item for item in api_jobs}
    required = ["guards", "test", "evidence"]
    for name, key in (("prove", "prove"), ("prove-rust", "rust"), ("prove_app", "app")):
        if current["scope"][key]["selected"] or job == name:
            required.append(name)
    for name in required:
        item = by_name.get(name)
        if item is None or item.get("conclusion") != "success" or item.get("head_sha") != candidate_run["head_sha"]:
            raise ValueError("unsuccessful evidence job")
    candidate_name = "test" if job == "release" else job
    candidate = jobs[candidate_name]
    if candidate.get("result") != "success" or by_name[candidate_name].get("conclusion") != "success":
        raise ValueError("requested job did not pass")
    outputs = candidate.get("outputs")
    if not isinstance(outputs, dict) or outputs.get("reused_from"):
        raise ValueError("only fresh evidence can be reused")
    env = parse_environment(outputs.get("environment"))
    if env["fingerprint"] != current["environment"]["fingerprint"]:
        raise ValueError("tool environment changed")
    labels = set(by_name[candidate_name].get("labels") or [])
    if JOB_LABELS[candidate_name] not in labels or not {"self-hosted", "linux", "x64"} <= labels:
        raise ValueError("wrong evidence runner class")
    if job in {"release", "test"}:
        valid_test_outputs(outputs)
    elif job == "guards":
        scope = current["scope"]
        if outputs.get("general") != "success" or any(outputs.get(name) != str(scope[name]["selected"]).lower() for name in ("prove", "rust", "app")):
            raise ValueError("scope changed")
    else:
        selected = current["scope"][{"prove": "prove", "prove-rust": "rust", "prove_app": "app"}[job]]["selected"]
        if not selected or outputs.get("replay") != "success":
            raise ValueError("proof was not selected or did not pass")
    normal = {key: value for key, value in outputs.items() if key not in {"environment", "reused_from"}}
    return {
        "outputs": normal,
        "reused_from": {
            "run": candidate_run["id"],
            "attempt": candidate_run["run_attempt"],
            "job": candidate_name,
            "artifact": current["artifact"],
        },
    }


def commit_tree(repo: str, sha: str, current_head: str, current_tree: str) -> str:
    if sha == current_head:
        return current_tree
    return api(f"repos/{repo}/git/commits/{sha}")["tree"]["sha"]


def candidate_runs(repo: str, pr: dict, workflow_id: int) -> list[dict]:
    head = pr["head"]["sha"]
    runs = api(f"repos/{repo}/actions/workflows/ci.yml/runs?event=pull_request&head_sha={head}&per_page=20")
    runs = [run for run in runs.get("workflow_runs", []) if run.get("path") == CI_PATH and run.get("workflow_id") == workflow_id and (run.get("head_repository") or {}).get("full_name") == repo]
    if not runs:
        return []
    # A rerun changes updated_at and run_attempt, but never the workflow's run number.
    latest = max(runs, key=lambda run: (run["run_number"], run["run_attempt"]))
    if latest.get("status") != "completed" or latest.get("conclusion") != "success":
        return []
    return [latest]


def load_record(repo: str, run: dict) -> tuple[dict, list[dict], int]:
    attempt = run["run_attempt"]
    artifacts = api(f"repos/{repo}/actions/runs/{run['id']}/artifacts?per_page=100")
    artifact = next((item for item in artifacts.get("artifacts", []) if item.get("name") == f"ci-results-{attempt}" and not item.get("expired")), None)
    if artifact is None:
        raise ValueError("missing evidence artifact")
    with tempfile.TemporaryDirectory(prefix="ci-reuse-") as folder:
        archive = Path(folder) / "evidence.zip"
        api_download(f"repos/{repo}/actions/artifacts/{artifact['id']}/zip", archive)
        with zipfile.ZipFile(archive) as zipped:
            if "results.json" not in zipped.namelist():
                raise ValueError("missing results.json")
            record = json.loads(zipped.read("results.json"))
    jobs = job_list(api(f"repos/{repo}/actions/runs/{run['id']}/attempts/{attempt}/jobs?per_page=100"))
    return record, jobs, artifact["id"]


def find_reuse(current: dict) -> dict | None:
    repo = current["repo"]
    workflow = api(f"repos/{repo}/actions/workflows/ci.yml")
    pulls = api(f"repos/{repo}/commits/{current['head']}/pulls")
    for pr in pulls:
        if not pr.get("merged_at") or pr.get("merge_commit_sha") != current["head"]:
            continue
        head_repo = (pr.get("head", {}).get("repo") or {}).get("full_name")
        base_repo = (pr.get("base", {}).get("repo") or {}).get("full_name")
        if head_repo != repo or base_repo != repo or pr.get("base", {}).get("ref") != "main":
            continue
        for run in candidate_runs(repo, pr, workflow["id"]):
            try:
                record, api_jobs, artifact = load_record(repo, run)
                current["candidate_run"] = run
                current["artifact"] = artifact
                record_tree = commit_tree(repo, record["head"], current["head"], current["tree"])
                return valid_candidate(record, api_jobs, current, current["job"], record_tree)
            except Exception as error:
                print(f"Skipping invalid CI evidence: {type(error).__name__}", file=sys.stderr)
                continue
    return None


def write_decision(decision: dict, output: Path | None) -> None:
    if output is not None:
        output.write_text(json.dumps(decision, ensure_ascii=False), encoding="utf-8")
    destination = os.environ.get("GITHUB_OUTPUT")
    if not destination:
        return
    with open(destination, "a", encoding="utf-8") as stream:
        stream.write(f"skip={'true' if decision['skip'] else 'false'}\n")
        stream.write(f"environment={json.dumps(decision['environment'], ensure_ascii=False)}\n")
        stream.write(f"reused_from={json.dumps(decision['reused_from'], ensure_ascii=False) if decision['reused_from'] else ''}\n")
        for key, value in decision["outputs"].items():
            stream.write(f"{key}={value}\n")


def decide(job: str, base: str, output: Path | None) -> None:
    # Every event records the tool environment: PR runs make the evidence that a later main push or tag reuses.
    recorded: dict = {"fingerprint": None}
    reused = None
    try:
        recorded = environment()
        reused = find_reuse(current_context(job, base, recorded))
    except Exception as error:  # Lookup failure must never suppress ordinary checks.
        print(f"CI evidence reuse unavailable: {type(error).__name__}", file=sys.stderr)
    decision = {
        "job": job,
        "skip": reused is not None,
        "environment": recorded,
        "outputs": reused["outputs"] if reused else {},
        "reused_from": reused["reused_from"] if reused else {},
    }
    write_decision(decision, output)


def validate(path: Path) -> int:
    record = json.loads(path.read_text(encoding="utf-8"))
    jobs = record.get("jobs", {})
    if not isinstance(jobs, dict) or not {"guards", "test", "prove", "prove-rust", "prove_app"} <= jobs.keys():
        raise ValueError("incomplete CI evidence")
    reused = []
    for name, job in jobs.items():
        outputs = job.get("outputs", {})
        source = outputs.get("reused_from", "")
        if not source:
            continue
        meta = json.loads(source)
        if set(meta) != {"run", "attempt", "job", "artifact"} or meta["job"] != name:
            raise ValueError(f"invalid reuse provenance for {name}")
        if not all(isinstance(meta[key], int) and meta[key] > 0 for key in ("run", "attempt", "artifact")):
            raise ValueError(f"invalid reuse identifiers for {name}")
        parse_environment(outputs.get("environment"))
        if job.get("result") != "success":
            raise ValueError(f"reused job did not pass: {name}")
        reused.append(name)
    # Failed runs must still be recorded: the evidence job's last step requires success after the upload.
    print("CI evidence validated; reused jobs: " + (", ".join(reused) if reused else "none"))
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--job", choices=[*JOB_LABELS, "release"])
    parser.add_argument("--base")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--validate", type=Path)
    args = parser.parse_args(argv)
    if args.validate:
        try:
            return validate(args.validate)
        except (OSError, ValueError, KeyError, TypeError, json.JSONDecodeError) as error:
            print(f"Invalid CI evidence: {error}", file=sys.stderr)
            return 1
    if not args.job or not args.base:
        parser.error("--job and --base are required")
    decide(args.job, args.base, args.output)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
