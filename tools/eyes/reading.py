"""What is read out of the models' pictures without a model: the lane lines of a mask, and the colour of a traffic light."""
from __future__ import annotations

import numpy as np

ROWS = 28  # of the lower part of the picture, where the road is
FOOT = 0.45  # of the height: above it there is sky, and the lines there are too thin to place
NEAR = 0.06  # of the width: a line goes on in the next row this close to where it was
SHORTEST = 4  # points of a line that is one
LIGHTS = (("red", (0, 18), (335, 361)), ("yellow", (18, 70)), ("green", (80, 200)))


def lane_lines(mask: np.ndarray) -> list[list[tuple[int, int]]]:
    """[(u, v), ...] of every line in ``mask`` (rows x columns, True on a marking), from the bottom up."""
    height, width = mask.shape
    lines: list[list[tuple[int, int]]] = []
    step = max(1, int(height * (1 - FOOT)) // ROWS)
    for v in range(height - 1, int(height * FOOT), -step):
        columns = np.flatnonzero(mask[v])
        if not columns.size:
            continue
        for run in np.split(columns, np.flatnonzero(np.diff(columns) > 3) + 1):
            u = int(run.mean())
            # where the line would be here, going on as it went
            ahead = [(abs(u - (line[-1][0] * 2 - line[-2][0] if len(line) > 1 else line[-1][0])), line) for line in lines if 0 < line[-1][1] - v <= 2 * step]
            gap, line = min(ahead, key=lambda a: a[0], default=(width, None))
            if line is not None and gap < width * NEAR:
                line.append((u, v))
            else:
                lines.append([(u, v)])
    return [line for line in lines if len(line) >= SHORTEST]


def light_colour(picture: np.ndarray) -> str:
    """"red", "yellow" or "green" of the lamp that burns in the RGB cut-out of a traffic light; "" when none can be told."""
    rgb = picture.astype(np.float32) / 255
    high, low = rgb.max(-1), rgb.min(-1)
    spread = high - low
    burns = (high > 0.6) & (spread > 0.45 * high)
    if burns.sum() < max(4, burns.size * 0.02):
        return ""
    r, g, b = (rgb[..., n][burns] for n in range(3))
    top, range_ = high[burns], spread[burns]
    hue = np.where(top == r, (g - b) / range_ % 6, np.where(top == g, (b - r) / range_ + 2, (r - g) / range_ + 4)) * 60
    counts = {name: int(sum(((hue >= a) & (hue < z)).sum() for a, z in spans)) for name, *spans in LIGHTS}
    name = max(counts, key=counts.get)
    return name if counts[name] else ""
