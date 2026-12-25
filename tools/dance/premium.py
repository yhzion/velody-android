"""The operator's side of premium stages (backend/stage/premium_build.py): from supplied measurements to a package that he lets on stage himself.

    python3 tools/dance/premium.py prepare FOLDER [--request request.json] [--archive ID=FILE.npz]    measures, builds, and tells what is missing
    python3 tools/dance/premium.py missing RECORDING EDITION                                          what the ledger still asks for
    python3 tools/dance/premium.py review FOLDER RENDERED.json                                        judges a rehearsal of the candidate
    python3 tools/dance/premium.py approve RECORDING EDITION DIGEST                                   the digest that a passed review has told

Every file is one of the private FOLDER and is named from there; nothing is fetched. The answer is JSON on standard output, also when something is
refused. Exit status: 0 nothing is in the way of the next step, 1 something is missing or did not pass, 2 refused."""
from __future__ import annotations

import argparse
import json
import logging
import sqlite3
import sys
from pathlib import Path

BACKEND = Path(__file__).resolve().parents[2] / "backend"
sys.path[:0] = [str(BACKEND), str(BACKEND / "stage")]

import editions
import premium_build


def prepare(args: argparse.Namespace) -> tuple[int, dict]:
    archives = {}
    for one in args.archive:
        name, _, file = one.partition("=")
        if not file or name in archives:
            raise ValueError(f"--archive {one}: not ID=FILE, or there twice")
        archives[name] = Path(file)
    report = premium_build.prepare(args.folder, premium_build.read(args.folder, args.request), archives)
    return {"refused": 2, "incomplete": 1}.get(report["state"], 0), report


def missing(args: argparse.Namespace) -> tuple[int, dict]:
    blockers = editions.missing(args.recording, args.edition)
    return int(bool(blockers)), {"blockers": blockers}


def review(args: argparse.Namespace) -> tuple[int, dict]:
    result = premium_build.review(args.folder, args.rendered)
    return int(result["verdict"] != "pass"), {k: v for k, v in result.items() if k != "measures"}


def approve(args: argparse.Namespace) -> tuple[int, dict]:
    editions.approve(args.recording, args.edition, args.digest)
    return 0, {"approved": args.digest}


def main(argv: list[str] | None = None) -> int:
    ask = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    todo = ask.add_subparsers(required=True)
    one = todo.add_parser("prepare")
    one.add_argument("folder", type=Path)
    one.add_argument("--request", default="request.json", metavar="FILE")
    one.add_argument("--archive", action="append", default=[], metavar="ID=FILE", help="goes before the one of the request; may be given again")
    one.set_defaults(run=prepare)
    one = todo.add_parser("missing")
    one.add_argument("recording")
    one.add_argument("edition")
    one.set_defaults(run=missing)
    one = todo.add_parser("review")
    one.add_argument("folder", type=Path)
    one.add_argument("rendered", metavar="RENDERED.json")
    one.set_defaults(run=review)
    one = todo.add_parser("approve")
    one.add_argument("recording")
    one.add_argument("edition")
    one.add_argument("digest", help="the whole of it")
    one.set_defaults(run=approve)
    args = ask.parse_args(argv)
    try:
        status, told = args.run(args)
    except (OSError, ValueError, sqlite3.Error) as why:
        status, told = 2, {"state": "refused", "blockers": [{"stage": "request", "rule": "refused", "what": str(why)}]}
    print(json.dumps(told, ensure_ascii=False, indent=1))
    return status


if __name__ == "__main__":
    logging.getLogger().addHandler(logging.NullHandler())  # what is wrong is told in the answer
    sys.exit(main())
