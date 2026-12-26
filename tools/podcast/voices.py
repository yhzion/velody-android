"""Speaks a script with several voices of Libra-TTS into one WAV file. A process of its own, run with the Python of the TTS server
(``backend/podcast.py``), so that the model holds the graphics card only while an episode is made.

    echo '[["sam", "안녕하세요."], ["sofia", "반가워요."]]' | python voices.py out.wav
"""

from __future__ import annotations

import json
import os
import sys
import wave

import numpy as np
from libra_tts import LibraTTS

# The revision the TTS server speaks with (tts-serve/engines/libra.py), so that Velody sounds here as everywhere.
MODEL = os.path.expanduser("~/.cache/huggingface/hub/models--Ekam--Libra-TTS/snapshots/a29b9e64155bffd08966f180502ca412cb358c92")
STYLE, PACE, SEED = "documentary", "fast", 1234
PAUSE_S, TURN_S = 0.15, 0.45  # between two lines of one voice, and where the other takes over


def main(out: str) -> None:
    lines = json.load(sys.stdin)
    model = LibraTTS(MODEL, backend="cuda", compile=False)  # compiling takes longer than it saves on one script
    rate = model.sample_rate
    with wave.open(out, "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(rate)
        last = None
        for voice, text in lines:
            if last is not None:
                file.writeframes(bytes(2 * int(rate * (PAUSE_S if voice == last else TURN_S))))
            last = voice
            audio = model.synthesize(text, voice=voice, lang="ko", style=STYLE, pace=PACE, seed=SEED)
            file.writeframes((np.clip(audio, -1.0, 1.0) * 32767).astype("<i2").tobytes())


if __name__ == "__main__":
    main(sys.argv[1])
