"""Looks for cuts in the film of a song: how much one picture differs from the one before it, all along the film. taketest.mjs asks the camera whether the take is
one; this asks the pictures, which also jump when something stands before the lens at once or a sky becomes another.
  python3 tools/stage/cuts.py <film.mp4> [--from seconds of the song at which the film begins] [--most 0.12]"""
import argparse
import re
import subprocess
import sys

args = argparse.ArgumentParser()
args.add_argument("film"), args.add_argument("--from", dest="start", type=float, default=0.0), args.add_argument("--most", type=float, default=0.12)
a = args.parse_args()
said = subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-i", a.film, "-an", "-vf", "scale=320:-2,select='gte(scene,0)',metadata=print:file=-", "-f", "null", "-"], stdin=subprocess.DEVNULL, capture_output=True, text=True, check=True, timeout=600).stdout
steps = [(float(score), float(t) + a.start) for t, score in re.findall(r"pts_time:([\d.]+).*?scene_score=([\d.]+)", said, re.S)][1:]
order = sorted(steps, reverse=True)
print(f"{len(steps)} steps, median {order[len(order) // 2][0]:.4f}, 99 % below {order[len(order) // 100][0]:.3f}; the largest: " + ", ".join(f"{score:.3f} at {t:.2f} s" for score, t in order[:8]))
if cuts := [(score, t) for score, t in order if score > a.most]:
    sys.exit(f"{len(cuts)} steps above {a.most}")
print("no cut")
