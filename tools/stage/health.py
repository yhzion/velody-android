"""One look at everything Velody lives on: does each part answer, how fast, and is there room left.

Every part is asked for a small piece of its real work where that disturbs nobody, over the address and by the code its
users go through. Ends with 1 when something is down that the boss would notice.
"""
from __future__ import annotations

import base64
import json
import shutil
import subprocess
import sys
import threading
import time
import unicodedata
import urllib.error
import urllib.request
from pathlib import Path
from urllib.parse import urlsplit

BACKEND = Path(__file__).resolve().parents[2] / "backend"
sys.path[:0] = [str(BACKEND / "stage"), str(BACKEND)]

import job_queue
import model_choice
from common import DATA, MATERIALS, RECORDINGS, SONGS, STAGE_URL
from models import stream_model

PATIENCE = 20  # seconds until silence counts as no answer
LOW_DISK = 20e9
HOME = Path.home()
HOST = urlsplit(STAGE_URL).hostname  # where the phone finds this machine: a dead tailnet address shows up here too
TOKEN = (HOME / ".config/velody/gateway.token").read_text().strip()


def fetch(url: str, body: dict | None = None) -> bytes:
    req = urllib.request.Request(url, data=json.dumps(body).encode() if body else None, headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=PATIENCE) as r:
        return r.read()


def gateway() -> str:
    phones = json.loads(fetch(f"http://{HOST}:8121/health"))["sessions"]
    return f"전화기 {phones}대 연결됨" if phones else "연결된 전화기 없음"


def queue() -> str:
    status, row = job_queue.health()
    if status == 503 and row.get("error") == "degraded":
        raise RuntimeError("디스크가 가득 참" if row.get("reason") == "disk_full" else "데이터베이스가 깨짐")
    count = row.get("unfinished")
    if status != 200 or row.get("status") != "ok" or type(count) is not int or count < 0:
        raise RuntimeError("대기열 상태를 확인할 수 없음")
    return f"끝나지 않은 일 {count}개"


def stage() -> str:
    fetch(f"{STAGE_URL}/?app=1&token={TOKEN}")
    return ""


def painter() -> str:
    queue = json.loads(fetch("http://127.0.0.1:8188/queue"))
    waiting = len(queue["queue_running"]) + len(queue["queue_pending"])
    return f"{waiting}장 그리는 중" if waiting else "쉬는 중"


def answers(url: str):
    """Any answer at all shows that the server lives."""
    def probe() -> str:
        try:
            fetch(url)
        except urllib.error.HTTPError as exc:
            if exc.code not in (404, 501):
                raise
        return ""
    return probe


def songs() -> str:
    state = json.loads(subprocess.run(["acemusic", "ps", "--json"], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=PATIENCE, check=True).stdout)
    if state.get("readiness") != "ready":
        raise RuntimeError(state.get("readiness") or "꺼져 있음")
    return "부르는 중" if state["busy"] else "쉬는 중"


def speech() -> str:
    url = json.loads(fetch("http://127.0.0.1:18765/synth", {"text": time.strftime("지금은 %H시 %M분 %S초예요.")}))["url"]  # never said before
    fetch("http://127.0.0.1:18765" + url)
    return "한마디 만드는 시간"


def transcription() -> str:
    voice = base64.b64encode((HOME / ".local/share/velody/voice/ref.wav").read_bytes()).decode()
    heard = json.loads(fetch("http://127.0.0.1:8130/transcribe", {"audio_wav_b64": voice}))
    if not heard["text"]:
        raise RuntimeError("아무 말도 알아듣지 못함")
    return f"{heard['duration_s']:.0f}초짜리 말을 받아 적는 시간"


def senses() -> str:
    """Whether it can tell what two texts have in common; and without the Bible no passage comes on the screen."""
    import senses as line

    one, same, other = line.mean(["회의에서 정한 가격", "미팅 때 결정한 금액", "강아지 산책"], within=PATIENCE)
    if one @ same <= one @ other:
        raise RuntimeError("뜻을 가려내지 못함")
    if not (HOME / ".local/share/velody/bible-krv.json").is_file():
        raise RuntimeError("성경이 없음: tools/senses/install.sh")
    return ""


def model(slot: str):
    def first_word() -> str:
        chosen, enough = model_choice.current()[slot], threading.Event()
        stream_model(chosen, "Answer with one word.", "Say yes.", lambda _: enough.set(), enough, 16)
        if not enough.is_set():
            raise RuntimeError(f"{model_choice.readable(chosen)}: 빈 대답")
        return f"{model_choice.readable(chosen)}, 첫마디까지"
    return first_word


# name, probe, what the boss notices when it is down (empty: nothing breaks, Velody has another way)
PARTS = [
    ("전화기 연결", gateway, "벨로디가 대답하지 않습니다"),
    ("작업 대기열", queue, "맡긴 일의 상태를 확인할 수 없습니다"),
    ("화면", stage, "화면이 비어 있습니다"),
    ("그림", painter, "그림이 나오지 않습니다"),
    ("살아 있는 삽화", answers("http://127.0.0.1:8192/health"), ""),
    ("3D 만들기", answers("http://127.0.0.1:8189/system_stats"), ""),
    ("노래", songs, "새 노래를 부르지 못합니다"),
    ("목소리", speech, "준비된 말을 하지 못합니다"),
    ("받아쓰기", transcription, "말을 글로 옮기지 못합니다"),
    ("소리와 기억", senses, ""),
    ("대화 지원 모델", model("support"), "대화 지원이 카드를 보여 주지 못합니다"),
    ("카드 모델", model("cards"), "대화 지원 카드를 쓰지 못합니다"),
    ("생각 모델", model("mind"), "질문에 답하지 못합니다"),
    ("화면 모델", model("screen"), "화면을 그리지 못합니다"),
]


def cell(text: str, width: int) -> str:
    """Hangul takes two columns in a terminal."""
    return text + " " * (width - sum(2 if unicodedata.east_asian_width(c) in "WF" else 1 for c in text))


def ask_all() -> dict[str, tuple[bool, float, str]]:
    """Asks every part at once; one that stays silent costs PATIENCE, not more."""
    answers: dict[str, tuple[bool, float, str]] = {}

    def ask(name: str, probe) -> None:
        t0 = time.monotonic()
        try:
            ok, note = True, probe()
        except Exception as exc:  # noqa: BLE001 - whatever goes wrong in a part is what we came to report
            ok, note = False, str(exc)[:70]
        answers[name] = ok, time.monotonic() - t0, note

    threads = [threading.Thread(target=ask, args=(name, probe), daemon=True) for name, probe, _ in PARTS]
    for t in threads:
        t.start()
    deadline = time.monotonic() + PATIENCE
    for t in threads:
        t.join(max(0.0, deadline - time.monotonic()))
    return {name: answers.get(name, (False, PATIENCE, "대답 없음")) for name, _, _ in PARTS}


def size(folder: Path) -> str:
    total = sum(f.stat().st_size for f in folder.rglob("*") if f.is_file())
    return f"{total / 1e9:.1f} GB" if total >= 1e9 else f"{total / 1e6:.0f} MB"


def main() -> int:
    answers, broken = ask_all(), False
    for name, _, loss in PARTS:
        ok, took, note = answers[name]
        speed = (f"{took * 1000:.0f} ms" if took < 1 else f"{took:.1f} s") if ok else "멈춤"
        print(("●" if ok else "✕" if loss else "○"), cell(name, 13), cell(speed, 9), note if ok else " · ".join(filter(None, (loss, note))))
        broken |= not ok and bool(loss)
    print()
    gpus = subprocess.run(["nvidia-smi", "--query-gpu=index,memory.used,memory.total,utilization.gpu", "--format=csv,noheader,nounits"], stdin=subprocess.DEVNULL,
                          capture_output=True, text=True, check=True, timeout=PATIENCE).stdout
    for line in gpus.splitlines():
        index, used, total, load = map(int, line.split(","))
        print(" ", cell(f"GPU {index}", 13), f"{used / 1024:.0f} / {total / 1024:.0f} GB, {load}% 사용 중")
    disk = shutil.disk_usage(DATA)
    full = disk.free < LOW_DISK
    print("✕" if full else " ", cell("디스크", 13), f"{disk.free / 1e9:.0f} GB 남음")
    for name, folder in (("그림과 자료", MATERIALS), ("화면 기록", RECORDINGS), ("노래", SONGS)):
        print(" ", cell(name, 13), size(folder))
    return int(broken or full)


if __name__ == "__main__":
    sys.exit(main())
