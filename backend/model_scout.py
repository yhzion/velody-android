"""Looks on Hugging Face for a model that can do what he wishes for, and brings one here. It is the first thing to be done with a wish that needs an ability Velody does not have
(``dev_loop.build_brief``): what a good open model does in a second needs no code of our own.

    python3 backend/model_scout.py find "korean text to speech with emotion" [--task text-to-speech] [--most 8]
    python3 backend/model_scout.py bring OWNER/NAME [--at REVISION]

``find`` names what fits this machine, the best first, and says what speaks against each. ``bring`` downloads one revision and prints its folder and hash to be written into the
code. Files that run code when they are opened (pickles, python of a stranger) are never brought."""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.parse
import urllib.request
from datetime import datetime, timezone

HUB = "https://huggingface.co"
FREE = {"apache-2.0", "mit", "bsd-3-clause", "bsd-2-clause", "cc-by-4.0", "cc0-1.0", "openrail", "openrail++", "bigscience-openrail-m", "unlicense", "isc"}
HIS_OWN = {"cc-by-nc-4.0", "cc-by-nc-sa-4.0", "gemma", "llama3", "llama3.1", "llama3.2", "llama3.3", "llama4", "other"}  # to be read before it is used
SAFE = re.compile(r"\.(?:safetensors|onnx|onnx_data|gguf|json|txt|model|tiktoken|jinja|md|yaml|yml|wav|npz)$")
WEIGHTS = re.compile(r"\.(?:safetensors|onnx|onnx_data|gguf)$")
OPENS_CODE = re.compile(r"\.(?:bin|pt|pth|ckpt|pkl|pickle|h5|msgpack)$")
KEEP_FREE = 60e9  # bytes of the disk that stay free
HEAVIEST = 60e9


def _get(path: str, **asked) -> object:
    url = f"{HUB}{path}" + (f"?{urllib.parse.urlencode(asked, doseq=True)}" if asked else "")
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "velody-model-scout"}), timeout=20) as answer:
        return json.loads(answer.read())


def room() -> dict:
    """What this machine has left, in bytes: on the disk and on its best card."""
    try:
        cards = subprocess.run(["nvidia-smi", "--query-gpu=memory.free", "--format=csv,noheader,nounits"], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=10).stdout.split()
    except (OSError, subprocess.SubprocessError):
        cards = []
    return {"disk": shutil.disk_usage(os.path.expanduser("~")).free, "card": max((int(free) * 2**20 for free in cards), default=0)}


def judged(model: dict, left: dict, now: datetime) -> dict:
    """One model with all that decides about it. ``model``: as the hub describes it, with the sizes of its files."""
    files = {f["rfilename"]: int(f.get("size") or 0) for f in model.get("siblings") or ()}
    weights = sum(size for name, size in files.items() if WEIGHTS.search(name))
    licence = str((model.get("cardData") or {}).get("license") or next((tag[8:] for tag in model.get("tags") or () if tag.startswith("license:")), "")).lower()
    changed = datetime.fromisoformat(str(model.get("lastModified") or "2000-01-01T00:00:00Z").replace("Z", "+00:00"))
    years = max(0.0, (now - changed).days / 365)
    against = [reason for is_so, reason in (
        (not weights, "no weights that can be opened safely" if any(OPENS_CODE.search(name) for name in files) else "no weights"),
        (model.get("gated"), "gated: he has to agree to its terms himself"),
        (licence not in FREE, f"licence {licence or 'unknown'}: read it first" if licence in HIS_OWN or not licence else f"licence {licence}"),
        (any(name.endswith(".py") for name in files), "brings code of its own: use it only through a library that knows it"),
        (weights * 1.3 > left["card"], f"{weights / 1e9:.1f} GB do not fit on a card now"),
        (weights + KEEP_FREE > left["disk"], "the disk is too full")) if is_so]
    worth = math.log10(10 + (model.get("downloads") or 0)) + 1.5 * math.log10(1 + (model.get("likes") or 0)) - 1.2 * years - 1.5 * len(against) - 4 * (not weights)
    return {"id": model["id"], "at": model.get("sha"), "task": model.get("pipeline_tag"), "licence": licence, "changed": f"{changed:%Y-%m}", "downloads": model.get("downloads"), "likes": model.get("likes"),
            "gigabytes": round(weights / 1e9, 1), "against": against, "worth": round(worth, 2)}


def find(wish: str, task: str = "", most: int = 8, get=_get, left: dict | None = None, now: datetime | None = None) -> list[dict]:
    """What may help with ``wish`` (a few English words), the best first. The hub searches in names only, so every word is also tried alone, and what is popular for the task goes along."""
    left, now = left or room(), now or datetime.now(timezone.utc)
    words = [word for word in re.findall(r"[\w.-]+", wish.lower()) if len(word) > 2]
    seen: dict[str, None] = {}
    more = {"pipeline_tag": task} if task else {}
    asks = [{"search": " ".join(words)}, *({"search": word} for word in words[:4]), *([{}] if task else [])]
    for asked in asks:
        for order in ("trendingScore", "downloads"):
            for model in get("/api/models", **asked, **more, sort=order, direction=-1, limit=12):
                seen.setdefault(model["id"])
    found = []
    for id in list(seen)[:40]:
        try:
            found.append(judged(get(f"/api/models/{id}", blobs="true"), left, now))
        except (OSError, ValueError, KeyError):
            continue
    return sorted(found, key=lambda one: -one["worth"])[:most]


def bring(id: str, at: str = "", get=_get, left: dict | None = None) -> dict:
    """Downloads the safe files of one revision. Raises ValueError when it must not be brought."""
    model = get(f"/api/models/{id}" + (f"/revision/{at}" if at else ""), blobs="true")
    about = judged(model, left or room(), datetime.now(timezone.utc))
    if refused := [reason for reason in about["against"] if reason.startswith(("no weights", "gated", "the disk"))]:
        raise ValueError(f"{id}: {'; '.join(refused)}")
    wanted = [f["rfilename"] for f in model["siblings"] if SAFE.search(f["rfilename"])]
    if (size := sum(int(f.get("size") or 0) for f in model["siblings"] if f["rfilename"] in wanted)) > HEAVIEST:
        raise ValueError(f"{id}: {size / 1e9:.0f} GB are too much to be brought without asking him")
    began = time.monotonic()
    folder = subprocess.run(["uvx", "--from", "huggingface_hub", "hf", "download", id, "--revision", model["sha"], *wanted], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=7200)
    if folder.returncode:
        raise ValueError(f"{id} did not come: {folder.stderr.strip()[-300:]}")
    return {"id": id, "at": model["sha"], "folder": folder.stdout.strip().splitlines()[-1].removeprefix("path="), "gigabytes": round(size / 1e9, 1), "seconds": round(time.monotonic() - began), "licence": about["licence"], "against": about["against"]}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    does = parser.add_subparsers(dest="does", required=True)
    looking = does.add_parser("find")
    looking.add_argument("wish")
    looking.add_argument("--task", default="")
    looking.add_argument("--most", type=int, default=8)
    bringing = does.add_parser("bring")
    bringing.add_argument("id")
    bringing.add_argument("--at", default="")
    asked = parser.parse_args()
    try:
        told = find(asked.wish, asked.task, asked.most) if asked.does == "find" else bring(asked.id, asked.at)
    except (OSError, ValueError) as exc:
        print(exc, file=sys.stderr)
        return 1
    print(json.dumps(told, ensure_ascii=False, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
