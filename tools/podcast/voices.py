"""Speaks a script with several voices of Libra-TTS into one WAV file, keeping each line in a folder of its own, so that a line
that was spoken is never spoken again. A process of its own, run with the Python of the TTS server (``backend/podcast.py``).

    echo '[["sam", "안녕하세요."]]' | python voices.py out.wav parts/
"""

from __future__ import annotations

import hashlib
import json
import os
import sys
import wave

import numpy as np

# The revision the TTS server speaks with (tts-serve/engines/libra.py), so that Velody sounds here as everywhere.
MODEL = os.path.expanduser("~/.cache/huggingface/hub/models--Ekam--Libra-TTS/snapshots/a29b9e64155bffd08966f180502ca412cb358c92")
STYLE, PACE, SEED = "documentary", "fast", 1234
PAUSE_S, TURN_S = 0.15, 0.45  # between two lines of one voice, and where the other takes over


def whole_line(path: str) -> tuple[int, bytes] | None:
    """(rate, frames) of a line that is there whole."""
    try:
        with wave.open(path, "rb") as file:
            frames = file.readframes(file.getnframes())
            if frames and len(frames) == 2 * file.getnframes():
                return file.getframerate(), frames
    except (OSError, EOFError, wave.Error):
        pass
    return None


def main(out: str, parts: str) -> None:
    lines = json.load(sys.stdin)
    os.makedirs(parts, 0o700, exist_ok=True)
    model = None
    with wave.open(out, "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        last = None
        for voice, text in lines:
            name = hashlib.sha256(json.dumps([MODEL, STYLE, PACE, SEED, voice, text]).encode()).hexdigest()
            path = os.path.join(parts, f"{name}.wav")
            if (line := whole_line(path)) is None:
                if model is None:
                    from libra_tts import LibraTTS

                    model = LibraTTS(MODEL, backend="cuda", compile=False)  # compiling takes longer than it saves on one script
                audio = model.synthesize(text, voice=voice, lang="ko", style=STYLE, pace=PACE, seed=SEED)
                line = model.sample_rate, (np.clip(audio, -1.0, 1.0) * 32767).astype("<i2").tobytes()
                with wave.open(path + ".part", "wb") as piece:
                    piece.setnchannels(1)
                    piece.setsampwidth(2)
                    piece.setframerate(line[0])
                    piece.writeframes(line[1])
                with open(path + ".part", "rb") as piece:
                    os.fsync(piece.fileno())
                os.replace(path + ".part", path)
                folder = os.open(parts, os.O_RDONLY)
                try:
                    os.fsync(folder)
                finally:
                    os.close(folder)
            rate, frames = line
            if last is None:
                file.setframerate(rate)
            else:
                file.writeframes(bytes(2 * int(rate * (PAUSE_S if voice == last else TURN_S))))
            last = voice
            file.writeframes(frames)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
