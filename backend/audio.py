"""PCM format shared by the phone, transcription and speech output."""

import numpy as np

SAMPLE_RATE = 24_000
FRAME_SAMPLES = 3200
FRAME_SECONDS = FRAME_SAMPLES / SAMPLE_RATE


def pcm16_to_f32(data: bytes) -> np.ndarray:
    return np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768.0


def f32_to_pcm16(audio: np.ndarray) -> bytes:
    return (np.clip(audio, -1.0, 1.0) * 32767.0).astype("<i2").tobytes()


class FrameAssembler:
    """Collect float32 audio and hand it out in whole frames."""

    def __init__(self, frame_samples: int = FRAME_SAMPLES):
        self.frame_samples = frame_samples
        self._pending = np.zeros(0, dtype=np.float32)

    @property
    def pending(self) -> int:
        return int(self._pending.shape[0])

    def push(self, pcm: np.ndarray) -> list[np.ndarray]:
        self._pending = np.concatenate([self._pending, np.asarray(pcm, dtype=np.float32).reshape(-1)])
        count = self._pending.shape[0] // self.frame_samples
        frames = [self._pending[i * self.frame_samples : (i + 1) * self.frame_samples].copy() for i in range(count)]
        self._pending = self._pending[count * self.frame_samples :]
        return frames
