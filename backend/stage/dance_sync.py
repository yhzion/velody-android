"""Whether a dance is in time with its song.

Three proofs, none of which knows of the others:
- the sound of a video is laid over the recording (lay), then wave over wave in many places (refined): that tells the offset to a fraction of a
  millisecond, and whether the two drift apart. The pictures and the sound of a video may begin at different times (begins);
- two people who dance the same in two videos move at the same moments (between), and as in a mirror when one of the videos is one;
- dancers move with the music in a way that is the same for all songs (Ear): how hands, feet and hips speed up, brake and sink around a beat and
  an accent was learned from the dances that were kept before, so a dance that lies elsewhere than the sound shows. One song alone is told
  this way in most cases, not in all: "in time", "out of time", or "unclear".

    python3 backend/stage/dance_sync.py [folder of dances]     learns that way of moving anew, each song judged by what the others taught, shows
                                                               how well it tells a dance that was shifted on purpose, and keeps it (dance_sync.npz)"""
from __future__ import annotations

import base64
import subprocess
import sys
from pathlib import Path

import numpy as np

if __name__ == "__main__":
    sys.path[:0] = [str(Path(__file__).parents[1]), str(Path(__file__).parent)]

import skeleton

# ------------------------------------------------------------------ sound over sound

RATE, HOP = 11025, 110  # 100 steps a second
DRIFT_MS = 30.0  # by which picture and song may part from one end to the other


def wave(path: str | Path) -> np.ndarray:
    raw = subprocess.run(["ffmpeg", "-v", "error", "-i", str(path), "-ac", "1", "-ar", str(RATE), "-f", "f32le", "-"], stdin=subprocess.DEVNULL, capture_output=True, check=True, timeout=300).stdout
    return np.frombuffer(raw, np.float32)


def begins(path: str | Path, kind: str) -> float:
    """The second at which the sound ("a") or the pictures ("v") of a file begin; players keep to that, and who only decodes it does not hear of it."""
    said = subprocess.run(["ffprobe", "-v", "error", "-select_streams", f"{kind}:0", "-show_entries", "stream=start_time", "-of", "csv=p=0", str(path)], stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=60).stdout.split()
    try:
        return float(said[0])
    except (IndexError, ValueError):
        return 0.0


def bands(x: np.ndarray) -> np.ndarray:
    """When something begins to sound, in 24 bands."""
    n = 1024
    if len(x) < RATE * 10:
        raise ValueError("a recording without sound")
    f = np.lib.stride_tricks.sliding_window_view(np.pad(x, n // 2), n)[::HOP] * np.hanning(n).astype(np.float32)
    m = np.abs(np.fft.rfft(f, axis=1))
    e = np.unique(np.geomspace(4, n // 2, 25).astype(int))
    b = np.log1p(20 * np.stack([m[:, a:c].sum(1) for a, c in zip(e, e[1:])], 1))
    d = np.maximum(0, np.diff(b, axis=0, prepend=b[:1]))
    return ((d - d.mean(0)) / (d.std(0) + 1e-6)).astype(np.float32)


def over(a: np.ndarray, b: np.ndarray) -> tuple[int, float]:
    """How many steps later b's beginning lies in a, and how clearly."""
    n = 1 << int(np.ceil(np.log2(len(a) + len(b))))
    c = sum(np.fft.irfft(np.fft.rfft(a[:, k], n) * np.conj(np.fft.rfft(b[:, k], n)), n) for k in range(a.shape[1]))
    i = int(c.argmax())
    return (i if i < n // 2 + len(a) // 2 else i - n), float(c[i] / (np.linalg.norm(a) * np.linalg.norm(b) + 1e-9))


def lay(video: np.ndarray, song: np.ndarray) -> tuple[float, float, list[list[float]]]:
    """(offset, share of the song that lies there, its spans). A cut, another version or another speed shows as pieces that lie elsewhere."""
    per = RATE / HOP
    whole, _ = over(video, song)
    piece, hop = int(8 * per), int(4 * per)
    lies = []
    for s in range(0, len(song) - piece + 1, hop):
        a = s + whole
        near = video[max(0, a - 60): max(0, a + piece + 60)]
        if len(near) < piece * 0.9:
            lies.append(False)
            continue
        o, r = over(near, song[s: s + piece])
        lies.append(abs(o + max(0, a - 60) - a) <= 4 and r > 0.12)
    spans: list[list[float]] = []
    for k, there in enumerate(lies):
        if there:
            a, b = k * hop / per, (k * hop + piece) / per
            if spans and a <= spans[-1][1] + 8:  # what lies right on both sides lies right between them: a shout, a silence
                spans[-1][1] = b
            else:
                spans.append([a, b])
    if spans and spans[0][0] <= 8:
        spans[0][0] = max(0.0, -whole / per)
    if spans and len(song) / per - spans[-1][1] <= 8:
        spans[-1][1] = max(spans[-1][1], min(len(song), len(video) - whole) / per)
    return whole / per, sum(lies) / max(1, len(lies)), spans


def refined(video: np.ndarray, song: np.ndarray, offset: float, spans: list, long: float = 8.0, reach: float = 0.06) -> tuple[float, float, float]:
    """(offset, ms by which they part from the first to the last place, share of the places that say so), wave over wave. Where another
    recording of the song sounds the waves do not match: then the offset stays as it was, and nobody says anything."""
    n, r = int(long * RATE), int(reach * RATE)
    size = 1 << int(np.ceil(np.log2(2 * n + 2 * r)))
    f = np.fft.rfftfreq(size, 1 / RATE)
    band, found = (f > 80) & (f < 4000), []
    for a, z in spans:
        for at in np.arange(a, z - long + 0.01, max(4.0, sum(z - a for a, z in spans) / 24)):
            i, j = round(at * RATE), round((at + offset) * RATE) - r
            x, y = song[i: i + n], video[max(0, j): j + n + 2 * r]
            if j < 0 or len(x) < n or len(y) < n + 2 * r:
                continue
            g = np.conj(np.fft.rfft(x * np.hanning(n), size)) * np.fft.rfft(y, size)
            c = np.abs(np.fft.irfft(g / (np.abs(g) + 1e-9) * band, size)[: 2 * r + 1])
            found.append((at + long / 2, (int(c.argmax()) - r) / RATE * 1000))
    if len(found) < 3:
        return offset, 0.0, 0.0
    t, late = np.array(found).T
    i, j = np.triu_indices(len(t), 1)
    best = (0, 0.0, 0.0)
    for slope in ((late[j] - late[i]) / (t[j] - t[i])):  # the line on which most of them lie
        level = np.median(late - slope * t)
        best = max(best, (int((np.abs(late - slope * t - level) < 1.5).sum()), -abs(slope), level + slope * t.mean()))
    share = best[0] / len(t)
    if share < 0.4:
        return offset, 0.0, 0.0
    return offset + best[2] / 1000, abs(best[1]) * float(np.ptp(t)), round(share, 2)


def print_of(sound: np.ndarray) -> str:
    """The sound in few bytes, 50 steps a second in 12 bands, so that another recording can be laid over it later."""
    x = _halved(sound)
    return base64.b64encode(np.clip(np.round(x * 32), -127, 127).astype(np.int8).tobytes()).decode() + f":{x.shape[1]}"


def _halved(sound: np.ndarray) -> np.ndarray:
    x = sound[: len(sound) // 2 * 2].reshape(-1, 2, sound.shape[1]).mean(1)
    return x[:, : x.shape[1] // 2 * 2].reshape(len(x), -1, 2).mean(2)


def later(sound: np.ndarray, printed: str) -> float | None:
    """How many seconds later the same begins in this recording than in the printed one; None for another version."""
    text, wide = printed.rsplit(":", 1)
    steps, clear = over(_halved(sound), np.frombuffer(base64.b64decode(text), np.int8).reshape(-1, int(wide)).astype(np.float32))
    return steps * 2 * HOP / RATE if clear >= 0.2 else None


# ------------------------------------------------------------------ dancer beside dancer

FPS = 50  # of everything below
SIDES = ("elbow", "wrist", "knee", "ankle")


def _smooth(v: np.ndarray, n: int) -> np.ndarray:
    w = np.hanning(n + 2)[1:-1]
    q = np.pad(v, [(n // 2, n // 2)] + [(0, 0)] * (v.ndim - 1), mode="edge")
    return np.apply_along_axis(np.convolve, 0, q, w / w.sum(), "valid")


def _seen(body: dict, t: np.ndarray) -> np.ndarray:
    """Where the dancer is seen, half a second away from every hole."""
    i = np.clip(np.searchsorted(body["t"], t), 1, len(body["t"]) - 1)
    there = (body["t"][i] - body["t"][i - 1] < 0.2) & (t >= body["t"][0]) & (t <= body["t"][-1])
    return np.convolve(~there, np.ones(FPS + 1), "same") == 0


def between(one: dict, other: dict, reach: float = 0.4) -> dict | None:
    """How two bodies in the time of the same song go together: {"late_ms": by how much the other is later, "like": how much alike they move there,
    0 to 1, "unlike": the same when one of them is turned as in a mirror, "seconds"}; None when they are never seen at the same time."""
    begin, end = max(one["t"][0], other["t"][0]) - 1, min(one["t"][-1], other["t"][-1]) + 1
    if end - begin < 6:
        return None
    t = np.arange(begin, end, 1 / FPS)
    there = _seen(one, t) & _seen(other, t)
    if there.sum() < 4 * FPS:
        return None

    def moves(b: dict, mirrored: bool) -> np.ndarray:
        at = skeleton.places(b["turns"], b["way"], b.get("lengths"))
        v = np.concatenate([(at[f"{j}{s}"] - at["pelvis"])[:, :2] for j in SIDES for s in ("RL" if mirrored else "LR")], 1) * ([-1, 1] * 8 if mirrored else [1, 1] * 8)
        return np.gradient(_smooth(np.stack([np.interp(t, b["t"], v[:, c]) for c in range(16)], 1), 5), axis=0) * there[:, None]
    a, steps = moves(one, False), np.arange(-round(reach * FPS), round(reach * FPS) + 1)

    def fits(b: np.ndarray) -> np.ndarray:
        return np.array([(a * np.roll(b, -d, 0)).sum() for d in steps]) / max(1e-9, np.linalg.norm(a) * np.linalg.norm(b))
    same, turned = fits(moves(other, False)), fits(moves(other, True))
    c = same if same.max() >= turned.max() else turned
    k = int(np.clip(c.argmax(), 1, len(c) - 2))
    fine = 0.5 * (c[k - 1] - c[k + 1]) / min(-1e-9, c[k - 1] - 2 * c[k] + c[k + 1])
    return {"late_ms": round(float(steps[k] + fine) / FPS * 1000), "like": round(float(same.max()), 2), "unlike": round(float(turned.max()), 2), "seconds": round(float(there.sum() / FPS), 1)}


# ------------------------------------------------------------------ dancer and music

LEARNED = Path(__file__).with_name("dance_sync.npz")
LAGS = np.arange(-30, 31)  # steps of the music around a moment that tell how a dancer moves there
NEAR, FAR = 6, 16  # steps: a dance that lies up to 120 ms away is in time; it is looked for up to 320 ms, half a beat and more
SURE = 0.5  # by so much its place has to be clearer than every other one
PARTS = (("wristL", "wristR", "elbowL", "elbowR"), ("kneeL", "kneeR", "ankleL", "ankleR"), ("head", "pelvis", "neck"))


def _music(sound: np.ndarray, beats: dict) -> np.ndarray:
    """What sounds at every step, in six bands, and where beats, the halves between them and the ones lie."""
    t = np.arange(0, beats["duration"], 1 / FPS)
    b = np.array(beats["beats"], float)
    ones = b[[d for d in beats.get("downbeats") or [] if d < len(b)]]
    rows = [np.interp(t, np.arange(len(sound)) * HOP / RATE, np.convolve(q.mean(1), np.ones(3) / 3, "same")) for q in np.array_split(sound, 6, 1)]
    for places in (b, (b[1:] + b[:-1]) / 2, ones):
        hits = np.zeros(len(t))
        i = np.round(places * FPS).astype(int)
        np.add.at(hits, i[(i >= 0) & (i < len(t))], 1.0)
        rows.append(np.convolve(hits, np.exp(-0.5 * (np.arange(-4, 5) / 1.25) ** 2), "same"))
    x = np.stack(rows, 1)
    x = (x - x.mean(0)) / (x.std(0) + 1e-6)
    return np.concatenate([np.roll(x, d, 0) for d in LAGS], 1)


def _motion(body: dict, t: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """How the parts of the body speed up, brake, sink and rise at every step, and where that was seen."""
    at = skeleton.places(body["turns"], body["way"], body.get("lengths"))
    own = np.arange(body["t"][0], body["t"][-1], 1 / FPS)
    names = [j for part in PARTS for j in part]
    v = _smooth(np.stack([np.interp(own, body["t"], at[j][:, c]) for j in names for c in (0, 1)], 1), 5).reshape(len(own), -1, 2)
    go = np.gradient(v, 1 / FPS, axis=0)
    fast = np.linalg.norm(go, axis=2)
    more = np.gradient(fast, 1 / FPS, axis=0)
    down = [names.index(j) for j in ("pelvis", "neck", "head")]
    parts = [np.sqrt(np.maximum(0, q[:, [names.index(j) for j in part]])).sum(1) for q in (fast, -more, more) for part in PARTS]
    y = np.column_stack([*parts, go[:, down, 1], np.gradient(go[:, down, 1], 1 / FPS, axis=0), v[:, down, 1], go[:, :2, 1].sum(1), go[:, 4:6, 1].sum(1), np.abs(go[:, down[0], 0]), np.abs(go[:, down[2], 0])])
    y = np.stack([np.interp(t, own, c) for c in y.T], 1)
    there = _seen(body, t)
    y -= _smooth(y, 2 * FPS + 1)
    y = np.clip(y / (y[there].std(0) + 1e-9), -3, 3)
    return y * there[:, None], there


def _places(motion: np.ndarray, expected: np.ndarray) -> np.ndarray:
    """How well a dance fits its music if it is taken to be later by -300 to 300 steps; one is what chance gives."""
    n = 1 << int(np.ceil(np.log2(2 * len(motion))))
    c = np.fft.irfft((np.fft.rfft(motion, n, axis=0) * np.conj(np.fft.rfft(expected, n, axis=0))).sum(1), n)
    c = np.r_[c[-300:], c[:301]]
    return c / (np.sqrt((c[np.abs(np.arange(-300, 301)) > 50] ** 2).mean()) + 1e-9)


def _judged(places: np.ndarray, shifted: int = 0) -> dict:
    d = np.arange(-FAR, FAR + 1)
    z = places[300 + d - shifted]
    clear, k = float(z[np.abs(d) <= NEAR].max() - z[np.abs(d) > NEAR].max()), int(np.clip(z.argmax(), 1, 2 * FAR - 1))
    fine = 0.5 * (z[k - 1] - z[k + 1]) / min(-1e-9, z[k - 1] - 2 * z[k] + z[k + 1])
    return {"late_ms": round(float(d[k] + np.clip(fine, -1, 1)) / FPS * 1000), "clear": round(clear, 2), "says": "in time" if clear > SURE else "out of time" if clear < -SURE else "unclear"}


def heard(body: dict, sound: np.ndarray, beats: dict) -> dict:
    """What the music says of a dance: {"late_ms", "clear", "says": "in time", "out of time" or "unclear"}."""
    with np.load(LEARNED) as f:
        way = f["way"].astype(float)
    x = _music(sound, beats)
    y, there = _motion(body, np.arange(len(x)) / FPS)
    if there.sum() < 20 * FPS:
        return {"late_ms": 0, "clear": 0.0, "says": "unclear"}
    return _judged(_places(y, x @ way))


def learn(songs: list[tuple[str, dict, np.ndarray, dict]]) -> tuple[np.ndarray, dict[str, np.ndarray]]:
    """The way dancers move with music from (name, body, sound, beats) of every song, and how each fits by what the others taught."""
    seen = []
    for name, body, sound, beats in songs:
        x = _music(sound, beats)
        y, there = _motion(body, np.arange(len(x)) / FPS)
        seen.append((name, x, y, x[there].T @ x[there], x[there].T @ y[there], y.T @ y, there.sum()))
    xx, xy, yy, n = (sum(s[i] for s in seen) for i in (3, 4, 5, 6))
    apart = np.linalg.inv(yy / n + 0.1 * np.eye(len(yy)))  # what moves together counts once

    def way(xx: np.ndarray, xy: np.ndarray) -> np.ndarray:
        return np.linalg.solve(xx + 1e6 * np.eye(len(xx)), xy) @ apart
    return way(xx, xy), {s[0]: _places(s[2], s[1] @ way(xx - s[3], xy - s[4])) for s in seen}


def _kept(folder: Path) -> list[tuple[str, dict, np.ndarray, dict]]:
    import asyncio

    import songs
    from music import DEFAULT_CACHE_DIR

    async def measured() -> list:
        out = []
        for file in sorted(folder.glob("*.jsonl")):
            head, body = skeleton.read(file) or ({}, {})
            audio = DEFAULT_CACHE_DIR / f"{file.stem}.m4a"
            if head and audio.is_file():
                heard = [part async for part in songs.ear.hear(str(audio), None, transcribe=False)]
                out.append((head["song"]["title"], {**body, "lengths": head.get("lengths")}, bands(wave(audio)), heard[0]["beats"]))
        return out
    return asyncio.run(measured())


if __name__ == "__main__":
    from common import DATA
    way_, fits_ = learn(_kept(Path(sys.argv[1]) if len(sys.argv) > 1 else DATA / "dances"))
    for name_, z_ in fits_.items():
        print(f"{name_[:32]:34}", _judged(z_))
    for ms in (0, -200, -300, 200, 300):
        said_ = [_judged(z_, ms * FPS // 1000)["says"] for z_ in fits_.values()]
        print(f"shifted by {ms:4} ms:", ", ".join(f"{said_.count(s)} {s}" for s in ("in time", "unclear", "out of time")), f"of {len(said_)}")
    np.savez_compressed(LEARNED, way=(way_ / np.abs(way_).max()).astype(np.float16))
