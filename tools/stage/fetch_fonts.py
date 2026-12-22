"""Self-hosts the stage's fonts: Korean and display families from Google Fonts (all OFL), cut into unicode-range subsets.

Writes fonts.css, files/*.woff2 and catalog.json (what the model may choose from) to ~/.local/share/velody/stage/fonts.
Does nothing when everything in CATALOG is already there.
"""
from __future__ import annotations

import concurrent.futures as cf
import hashlib
import json
import re
import sys
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "backend/stage"))

from common import BROWSER, DATA

FONTS = DATA / "fonts"
CATALOG = [
  # family, category, mood (Korean, for the director prompt)
  ("Noto Sans KR", "sans", "정돈된 본문, 중립적이고 단정함"),
  ("IBM Plex Sans KR", "sans", "기술적이고 지적인 인터페이스"),
  ("Gothic A1", "sans", "모던하고 깔끔한 헤드라인"),
  ("Orbit", "sans", "미래적이고 기하학적인 SF 느낌"),
  ("Gowun Dodum", "sans", "부드럽고 따뜻한 둥근 고딕"),
  ("Black Han Sans", "display", "굵고 강렬한 임팩트, 포스터"),
  ("Do Hyeon", "display", "각지고 힘있는 레트로 간판"),
  ("Jua", "display", "통통하고 귀여운 둥근 제목"),
  ("Gugi", "display", "장식적이고 독특한 레트로 게임"),
  ("Bagel Fat One", "display", "두툼하고 팝한 굵은 제목"),
  ("Dongle", "display", "말랑하고 귀여운 좁은 글꼴"),
  ("Gasoek One", "display", "아주 굵고 거친 스트리트, 힙합"),
  ("Moirai One", "display", "실험적이고 몽환적인 디스플레이"),
  ("Sunflower", "display", "가볍고 산뜻한 감성 제목"),
  ("Black And White Picture", "display", "흑백영화 같은 빈티지"),
  ("Yeon Sung", "display", "레트로 붓 간판 느낌"),
  ("Noto Serif KR", "serif", "격조있는 명조, 문학적"),
  ("Gowun Batang", "serif", "따뜻하고 서정적인 바탕"),
  ("Song Myung", "serif", "고전적이고 단아한 명조"),
  ("Hahmlet", "serif", "현대적이고 우아한 세리프"),
  ("Nanum Myeongjo", "serif", "차분하고 진지한 명조"),
  ("Diphylleia", "serif", "섬세하고 투명한 감성 세리프"),
  ("Nanum Pen Script", "hand", "손글씨 메모, 친근함"),
  ("Nanum Brush Script", "hand", "붓 손글씨, 거칠고 감성적"),
  ("Gaegu", "hand", "귀여운 일기장 손글씨"),
  ("Hi Melody", "hand", "발랄한 노래 가사 손글씨"),
  ("East Sea Dokdo", "hand", "거친 붓 터치, 강한 감정"),
  ("Poor Story", "hand", "삐뚤빼뚤 장난스러움"),
  ("Single Day", "hand", "동화 같은 장식 손글씨"),
  ("Kirang Haerang", "hand", "만화 말풍선 같은 장난기"),
  ("Cute Font", "hand", "작고 귀여운 낙서"),
  ("Gamja Flower", "hand", "수줍고 사랑스러운 손글씨"),
  ("Nanum Gothic Coding", "mono", "터미널, 코드, 데이터"),
  ("Bebas Neue", "latin", "영문 전용: 높고 좁은 포스터 대문자"),
  ("Anton", "latin", "영문 전용: 굵은 압축 헤드라인"),
  ("Syne", "latin", "영문 전용: 아트하고 개성있는 그로테스크"),
  ("Space Grotesk", "latin", "영문 전용: 테크 그로테스크"),
  ("Unbounded", "latin", "영문 전용: 넓고 둥근 미래적 디스플레이"),
  ("Instrument Serif", "latin", "영문 전용: 우아한 에디토리얼 세리프"),
  ("Playfair Display", "latin", "영문 전용: 고급 패션 세리프"),
  ("Monoton", "latin", "영문 전용: 네온 줄무늬 레트로"),
  ("Rubik Mono One", "latin", "영문 전용: 굵은 모노 대문자"),
]


def get(url: str) -> bytes:
    with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": BROWSER}), timeout=60) as r:
        return r.read()


def put(path: Path, data: bytes) -> None:
    """A stage server may be reading: a file is either the old one or the whole new one."""
    part = path.with_name(path.name + ".part")
    part.write_bytes(data)
    part.replace(path)


def complete() -> bool:
    try:
        have = {(f["family"], f["category"], f["mood"]) for f in json.loads((FONTS / "catalog.json").read_text())}
        files = re.findall(r"url\((files/[^)]+)\)", (FONTS / "fonts.css").read_text())
    except FileNotFoundError:
        return False
    return have == set(CATALOG) and all((FONTS / f).is_file() for f in files)


def main() -> None:
    if complete():
        print(f"fonts: all {len(CATALOG)} families are in {FONTS}")
        return
    (FONTS / "files").mkdir(parents=True, exist_ok=True)
    meta = json.loads(get("https://fonts.google.com/metadata/fonts").decode().lstrip(")]}'\n"))
    families = {f["family"]: f for f in meta["familyMetadataList"]}
    sheets, catalog, files = [], [], {}

    def local(m: re.Match) -> str:
        name = hashlib.sha1(m[1].encode()).hexdigest()[:16] + ".woff2"
        files[name] = m[1]
        return f"url(files/{name})"

    for name, category, mood in CATALOG:
        f = families[name]
        weights = sorted({int(k.rstrip("i")) for k in f["fonts"] if not k.endswith("i")})
        axis = next((a for a in f.get("axes", []) if a["tag"] == "wght"), None)
        if axis:
            weights = [int(axis["min"]), int(axis["max"])]
        spec = f"{name.replace(' ', '+')}:wght@{('..' if axis else ';').join(map(str, weights))}"
        css = get(f"https://fonts.googleapis.com/css2?family={spec}&display=swap").decode()
        sheets.append(f"/* {name} */\n" + re.sub(r"url\((https://fonts\.gstatic\.com/[^)]+)\)", local, css))
        catalog.append({"family": name, "category": category, "mood": mood, "weights": weights, "variable": bool(axis)})

    missing = {name: url for name, url in files.items() if not (FONTS / "files" / name).is_file()}
    with cf.ThreadPoolExecutor(32) as pool:
        list(pool.map(lambda item: put(FONTS / "files" / item[0], get(item[1])), missing.items()))
    put(FONTS / "fonts.css", "\n".join(sheets).encode())
    put(FONTS / "catalog.json", json.dumps(catalog, ensure_ascii=False, indent=1).encode())
    print(f"fonts: {len(catalog)} families, {len(files)} files ({len(missing)} new) in {FONTS}")


if __name__ == "__main__":
    main()
