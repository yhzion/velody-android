"""Judge foresight by eye and by number, away from the running Velody.

  foresight_try.py worlds OUT [name ...]   makes resting worlds for invented moments on both screens and photographs them
  foresight_try.py shoot OUT               photographs the worlds that are already in OUT again
  foresight_try.py match [ROUNDS]          wrong and missed matches between spoken words and prepared answers
  foresight_try.py foresee                 what would be prepared now, from the boss's real memory (read only), nothing drawn

`worlds` and `shoot` need a stage server of your own: CUE_PORT=8215 python3 backend/stage/director.py, with CUE_PORT set here too.
"""
from __future__ import annotations

import asyncio
import json
import logging
import os
import subprocess
import sys
import tempfile
import time
from dataclasses import asdict
from datetime import datetime
from pathlib import Path

STAGE = Path(os.environ.get("STAGE", Path(__file__).resolve().parents[2] / "backend/stage"))
sys.path[:0] = [str(STAGE), str(STAGE.parent)]
import foresight  # noqa: E402
import model_choice  # noqa: E402
from common import PORT  # noqa: E402

MODEL = os.environ.get("CUE_MODEL") or model_choice.chosen("fast")
SCREENS = {"inner": {"w": 932, "h": 704}, "cover": {"w": 475, "h": 751}}
# name: (time, WMO code, degrees, wind m/s, cloud %, snow on the ground m)
MOMENTS = {
    "today": ("2026-12-22T14:20", 1, 7, 2.2, 43, 0), "fogdawn": ("2026-12-22T07:25", 45, -4, 0.4, 100, 0),
    "eve": ("2026-12-24T21:10", 73, -2, 1.5, 100, 0.06), "newyear": ("2027-01-01T07:46", 0, -8, 1.0, 5, 0.02),
    "deepnight": ("2026-12-23T01:40", 3, -3, 3.0, 100, 0), "springrain": ("2027-04-05T10:15", 61, 12, 2.0, 100, 0),
    "storm": ("2027-07-10T16:30", 95, 27, 9.0, 100, 0), "chuseok": ("2027-09-15T21:00", 0, 19, 1.0, 10, 0),
    "autumn": ("2027-10-28T17:25", 1, 13, 6.0, 25, 0), "heatnight": ("2027-08-10T23:30", 0, 28, 0.5, 10, 0),
}

SHOOT = r"""
const { chromium } = require('/home/feel_so_good/.nvm/versions/node/v26.13.0/lib/node_modules/playwright');
const fs = require('fs');
const [out, port] = process.argv.slice(1);
(async () => {
  const browser = await chromium.launch({ executablePath: '/home/feel_so_good/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome',
    headless: true, args: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu-rasterization', '--mute-audio'] });
  for (const file of fs.readdirSync(out).filter((f) => f.endsWith('.json')).sort()) {
    const { world, screen } = JSON.parse(fs.readFileSync(`${out}/${file}`));
    const page = await browser.newPage({ viewport: { width: screen.w, height: screen.h }, deviceScaleFactor: 2 });
    const errors = [];
    page.on('pageerror', (e) => errors.push(String(e).slice(0, 120)));
    page.on('console', (m) => { if (['error', 'warning'].includes(m.type())) errors.push(m.text().slice(0, 120)); });
    await page.goto(`http://127.0.0.1:${port}/?app=1`);
    await page.addStyleTag({ content: '#hud, #dock { display: none }' });
    const cdp = await page.context().newCDPSession(page);
    await cdp.send('Performance.enable');
    const busy = async (ms) => {
      const read = async () => Object.fromEntries((await cdp.send('Performance.getMetrics')).metrics.map((m) => [m.name, m.value]));
      const [a, f] = [await read(), await page.evaluate(() => window.__frames())];
      await page.waitForTimeout(ms);
      const [b, g] = [await read(), await page.evaluate(() => window.__frames())];
      return { main: +((b.TaskDuration - a.TaskDuration) / ms * 1e5).toFixed(1), fps: Math.round((g - f) / ms * 1000) };
    };
    await page.waitForTimeout(1200);
    const idle = await busy(3000);
    await page.evaluate((cues) => {
      const s = window.__stage;
      s.handle({ type: 'moment' });
      s.handle({ type: 'stream', id: 'world', state: 'start' });
      cues.forEach((xml, i) => s.handle({ type: 'cue', stream: 'world', seq: i, xml }));
      s.handle({ type: 'stream', id: 'world', state: 'end' });
    }, world.cues);
    await page.waitForTimeout(5000);
    const name = file.replace('.json', '');
    await page.screenshot({ path: `${out}/${name}-a.png` });
    const cost = await busy(5000);
    await page.screenshot({ path: `${out}/${name}-b.png` });
    const moving = await page.evaluate(() => {
      const list = document.getElementById('stage').getAnimations({ subtree: true }).filter((a) => a.playState === 'running' && a.effect.getComputedTiming().iterations === Infinity);
      const props = new Set(list.flatMap((a) => a.effect.getKeyframes().flatMap((k) => Object.keys(k))));
      for (const k of ['offset', 'computedOffset', 'easing', 'composite']) props.delete(k);
      return { n: list.length, props: [...props], smil: document.querySelectorAll('#stage :is(animate, animateTransform, animateMotion)').length,
        film: document.querySelectorAll('video').length, nodes: document.querySelectorAll('#stage .layer *').length };
    });
    console.log(JSON.stringify({ name, idle, cost, moving, errors: [...new Set(errors)].slice(0, 4) }));
    await page.close();
  }
  await browser.close();
})();
"""


def invented(name: str) -> dict:
    at, code, temp, wind, cloud, snow = MOMENTS[name]
    weather = {"temperature_2m": temp, "weather_code": code, "wind_speed_10m": wind, "cloud_cover": cloud, "snow_depth": snow}
    return foresight.describe(datetime.fromisoformat(at).replace(tzinfo=foresight.KST), 37.566, 126.978, "서울 중구 태평로",
                              weather, foresight._days())


async def worlds(out: Path, names: list[str]) -> None:
    out.mkdir(parents=True, exist_ok=True)

    async def some(part: list[str]) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            store = foresight.Store(Path(tmp) / "store.json")
            for name, screen in ((n, s) for n in part for s in SCREENS):
                t0 = time.monotonic()
                world = await foresight.imagine(SCREENS[screen], invented(name), store, MODEL)
                if not world:
                    print(name, screen, "failed", flush=True)
                    continue
                await foresight.develop(world)
                store.worlds.append(world)
                (out / f"{name}-{screen}.json").write_text(json.dumps({"world": asdict(world), "screen": SCREENS[screen]}, ensure_ascii=False))
                print(f"{name}-{screen} {time.monotonic() - t0:.0f}s {sum(map(len, world.cues))} chars: {world.about}", flush=True)
    names = names or list(MOMENTS)
    await asyncio.gather(some(names[::2]), some(names[1::2]))


def shoot(out: Path) -> None:
    subprocess.run(["node", "-e", SHOOT, str(out), str(PORT)], stdin=subprocess.DEVNULL, check=True, timeout=600)


async def guesses() -> None:
    with tempfile.TemporaryDirectory() as tmp:
        async def nothing(ask: str, hello: dict) -> None:
            print("would prepare:", ask)
        store = foresight.Store(Path(tmp) / "store.json")
        await foresight.foresee(SCREENS["inner"], None, store, nothing, MODEL)


# (prepared, spoken before, spoken now, does it mean the same)
PAIRS = [(ready, "", said, same) for ready, yes, no in [
    ("오늘 서울 날씨 어때?", ["오늘 날씨 어때?", "오늘 날씨 알려줘", "밖에 날씨 어때", "지금 날씨 좀 봐 줘", "오늘 날시 어떠니"],
     ["내일 날씨 어때?", "제주 날씨 어때?", "이번 주말 날씨 알려줘", "오늘 미세먼지 어때?", "오늘 뭐 입을까?", "오늘 며칠이야?", "어제 날씨 어땠지?"]),
    ("내일 서울 날씨 어때?", ["내일 날씨 어때?", "내일 날씨 알려 줘", "내일은 날씨가 어떨까"],
     ["모레 날씨는?", "오늘 날씨 어때?", "내일 부산 날씨 어때?", "내일 일정 뭐 있어?", "내일 비 오면 알려 줘"]),
    ("요즘 케이팝 차트 TOP10 알려줘", ["케이팝 차트 탑텐 알려 줘", "최신 멜론 차트 일위부터 십위까지 알려줄래", "요즘 인기 있는 노래 순위 뭐야"],
     ["케이팝 차트 탑텐 틀어 줘", "빌보드 차트 알려 줘", "작년 케이팝 차트 탑텐 알려줘", "케이팝 차트 1위 노래 가사 보여줘", "신나는 겨울 노래 틀어줘",
      "크리스마스 노래 순위 알려줘", "차트 일위 가수가 누구야?", "아까 그 차트 노래 틀어 줘"]),
    ("크리스마스에 서울 눈 와?", ["크리스마스 날 눈 올까?", "이번에 화이트 크리스마스야?"],
     ["내일 눈 와?", "크리스마스에 제주 눈 와?", "크리스마스까지 며칠 남았어?", "크리스마스에 뭐 하지?", "크리스마스 노래 틀어 줘"]),
    ("동지가 뭐야?", ["동지는 어떤 날이야?", "동지가 무슨 뜻이지"],
     ["동지 팥죽 끓이는 법 알려줘", "올해 동지 몇 시야?", "소한이 뭐야?", "동지에 왜 팥죽 먹어?"]),
    ("리센느는 어떤 그룹이야?", ["리센느 누구야?", "리센느에 대해 알려줘"],
     ["리센느 노래 틀어줘", "아일릿은 어떤 그룹이야?", "리센느 멤버 나이 알려줘", "리센느 뮤직비디오 보여줘"]),
    ("한국에서 제일 높은 산이 어디야?", ["우리나라에서 가장 높은 산 알려줘"],
     ["세계에서 제일 높은 산이 어디야?", "서울에서 제일 높은 산은?", "한라산 높이가 몇 미터야?", "한국에서 제일 긴 강은?"]),
] for said, same in [*((s, True) for s in yes), *((s, False) for s in no)]] + [
    ("내일 서울 날씨 어때?", "오늘 날씨 어때?", "그럼 내일은?", True), ("내일 서울 날씨 어때?", "동지가 뭐야?", "그럼 내일은?", False),
    ("리센느는 어떤 그룹이야?", "요즘 케이팝 차트 TOP10 알려줘", "거기 리센느는 누구야?", True), ("오늘 서울 날씨 어때?", "", "고마워", False),
    ("오늘 서울 날씨 어때?", "", "작업 현황 보고해 줘", False), ("요즘 케이팝 차트 TOP10 알려줘", "", "응 그거 틀어 줘", False),
    ("한국에서 제일 높은 산이 어디야?", "리센느는 어떤 그룹이야?", "제일 높은 건?", False), ("크리스마스에 서울 눈 와?", "", "다음 영상에서 만나요", False)]


async def judge(rounds: int) -> None:
    """Every pair among all the prepared answers. The judge gets all the time it needs, so that a wrong answer cannot hide
    behind a timeout; what would have been too late for the boss is counted separately."""
    every = list(dict.fromkeys(p[0] for p in PAIRS))
    limit, foresight.PATIENCE = foresight.PATIENCE, 60
    wrong, missed, late, took = [], [], 0, []
    for ready, before, said, same in PAIRS * rounds:
        t0 = time.monotonic()
        n = await foresight.same(said, every, before, "서울 중구 태평로")
        took.append(time.monotonic() - t0)
        got = every[n - 1] if n else None
        # said about one, it may rightly mean another one of them
        meant = ready if same else next((r for r, b, s, yes in PAIRS if yes and s == said and b == before), None)
        late += got is not None and took[-1] > limit
        if got != meant:
            (missed if got is None else wrong).append(f"{before + ' / ' if before else ''}{said} -> {got}")
    took.sort()
    print(f"{len(took)} asked, wrong matches {len(wrong)}, missed {len(missed)}, right but later than {limit} s {late}")
    print(*(f"   WRONG {s}" for s in wrong), *(f"   missed {s}" for s in missed), sep="\n")
    print(f"median {took[len(took) // 2]:.2f} s, 90th {took[int(len(took) * .9)]:.2f} s, worst {took[-1]:.2f} s")


if __name__ == "__main__":
    logging.basicConfig(level=logging.INFO, format="%(name)s %(message)s")
    command, *rest = sys.argv[1:] or ["help"]
    if command == "worlds":
        asyncio.run(worlds(Path(rest[0]), rest[1:]))
        shoot(Path(rest[0]))
    elif command == "shoot":
        shoot(Path(rest[0]))
    elif command == "match":
        asyncio.run(judge(int(rest[0]) if rest else 1))
    elif command == "foresee":
        asyncio.run(guesses())
    else:
        print(__doc__)
