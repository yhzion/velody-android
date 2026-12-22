"""What a recording does over time: beats, bars, sections, energy and the voice in it. Runs inside align.py's process."""
from __future__ import annotations

import numpy as np
import torch
from beat_this.inference import Audio2Beats

RATE = 44100
FPS = 30  # of every envelope that the stage samples
HOP = RATE // FPS


class Pulse:
    """Beats and bars as heard by a trained listener (Beat This!, 20 ms steps), not guessed from loudness."""

    def __init__(self):
        self.listen = Audio2Beats(checkpoint_path="final0", device="cuda", float16=True)

    def __call__(self, mono: np.ndarray) -> tuple[list[float], list[int]]:
        beats, bars = self.listen(mono, RATE)
        if len(beats) < 4:
            return [], []
        period = float(np.median(np.diff(beats)))
        full = [float(beats[0])]
        for b in beats[1:]:
            gap = b - full[-1]
            n = round(gap / period)
            if 2 <= n <= 4 and abs(gap / n - period) < 0.12 * period:  # a silent beat is still a beat
                full += [full[-1] + gap / n * k for k in range(1, n)]
            full.append(float(b))
        at = np.array(full)
        return [round(b, 3) for b in full], sorted({int(np.abs(at - d).argmin()) for d in bars})


def envelopes(mix: torch.Tensor) -> tuple[dict[str, np.ndarray], torch.Tensor]:
    """Loudness per band at FPS steps, each centred on its own moment, plus the spectrogram they come from."""
    mono = mix.mean(0)
    spec = torch.stft(mono, 2048, HOP, window=torch.hann_window(2048, device=mono.device), return_complex=True).abs()
    hz = torch.linspace(0, RATE / 2, spec.shape[0], device=mono.device)
    out = {name: spec[(hz >= lo) & (hz < hi)].mean(0) for name, lo, hi in
           (("bass", 20, 150), ("mid", 150, 2000), ("high", 2000, 9000))}
    out["rms"] = (spec ** 2).sum(0).sqrt()
    log = torch.log1p(spec * 4)
    out["onset"] = torch.nn.functional.pad((log[:, 1:] - log[:, :-1]).clamp(min=0).mean(0), (1, 0))
    return {k: level(v.cpu().numpy()) for k, v in out.items()}, spec


def level(x: np.ndarray) -> np.ndarray:
    """0 is silence, 1 is as loud as this song gets."""
    return np.clip(x / (np.percentile(x, 98) + 1e-9), 0, 1.5)


def loudness(wave: torch.Tensor, hop: int) -> np.ndarray:
    n = wave.shape[0] // hop
    return level((wave[: n * hop].reshape(n, hop) ** 2).mean(1).sqrt().cpu().numpy())


def sections(spec: torch.Tensor, energy: np.ndarray, voice: np.ndarray, beats: list[float], bars: list[int], duration: float) -> list[float]:
    """Where the song turns into something else: the bars at which harmony, colour, loudness and voice change together."""
    grid = [beats[i] for i in bars] if len(bars) >= 8 else beats[::4]
    if len(grid) < 8:
        grid = list(np.arange(0, duration, 2.0))
    edges = np.array([0.0, *[g for g in grid if 0.5 < g < duration - 1], duration])
    frames = np.clip((edges * FPS).astype(int), 0, spec.shape[1] - 1)
    hz = np.linspace(0, RATE / 2, spec.shape[0])
    chroma = np.where((hz > 80) & (hz < 4000), np.round(12 * np.log2(np.maximum(hz, 1) / 440)) % 12, -1)
    bands = np.digitize(hz, np.geomspace(60, 14000, 17))
    fold = np.stack([chroma == k for k in range(12)] + [bands == k for k in range(1, 17)]).astype(np.float32)
    fold /= np.maximum(fold.sum(1, keepdims=True), 1)
    colour = (torch.from_numpy(fold).to(spec.device) @ spec).cpu().numpy()
    colour[:12] /= colour[:12].sum(0) + 1e-9
    colour[12:] = np.log1p(colour[12:])
    rows = np.concatenate([colour, energy[None], voice[None]])
    x = np.stack([rows[:, a: max(b, a + 1)].mean(1) for a, b in zip(frames, frames[1:])])
    x = (x - x.mean(0)) / (x.std(0) + 1e-6) * np.array([0.6] * 12 + [0.5] * 16 + [2.5, 2.0])

    def turn(i: int, reach: int = 4) -> float:
        return float(np.linalg.norm(x[max(0, i - reach): i].mean(0) - x[i: i + reach].mean(0)))

    novelty = np.array([0.0] + [turn(i) for i in range(1, len(x))])
    cuts = [0.0]
    limit = novelty[1:].mean() + 0.35 * novelty[1:].std()
    for i in np.argsort(-novelty):
        t = edges[i]
        peak = novelty[i] >= novelty[max(0, i - 2): i + 3].max()
        if peak and novelty[i] > limit and all(abs(t - c) >= 7 for c in cuts) and duration - t >= 5:
            cuts.append(float(t))
    cuts.sort()
    while (wide := max(range(len(cuts)), key=lambda k: (cuts + [duration])[k + 1] - cuts[k])) is not None:
        a, b = cuts[wide], (cuts + [duration])[wide + 1]
        inside = [i for i in range(1, len(x)) if a + 8 <= edges[i] <= b - 8]
        if b - a <= 34 or not inside:
            return [round(c, 3) for c in cuts]
        cuts.insert(wide + 1, float(edges[max(inside, key=lambda i: novelty[i])]))


def measure(mix: torch.Tensor, voice: torch.Tensor, pulse: Pulse) -> dict:
    """Everything the stage needs to move with this recording."""
    duration = mix.shape[1] / RATE
    beats, bars = pulse(mix.mean(0).cpu().numpy())
    env, spec = envelopes(mix)
    env["vocal"] = loudness(voice, HOP)
    wide = np.ones(FPS * 3) / (FPS * 3)
    env["energy"] = np.convolve(env["rms"], wide, "same") / (np.convolve(np.ones_like(env["rms"]), wide, "same") + 1e-9)
    n = min(len(v) for v in env.values())
    cuts = sections(spec[:, :n], env["energy"][:n], env["vocal"][:n], beats, bars, duration)
    return {"tempo": round(60 / float(np.median(np.diff(beats))), 2) if len(beats) > 1 else 0, "beats": beats, "downbeats": bars,
            "downbeatPhase": int(np.bincount([b % 4 for b in bars]).argmax()) if bars else 0, "fps": FPS,
            **{k: [round(float(q), 3) for q in v[:n]] for k, v in env.items()}, "sections": cuts, "duration": round(duration, 3)}
