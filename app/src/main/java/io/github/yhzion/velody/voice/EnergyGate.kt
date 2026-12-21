package io.github.yhzion.velody.voice

/**
 * Wake-listening gate: while closed it keeps the last 300 ms of audio as pre-roll and stays silent.
 * When a 20 ms frame exceeds an adaptive noise floor threshold it opens, emits the pre-roll and
 * voiced audio, then keeps streaming for 800 ms of hang time after speech stops.
 */
class EnergyGate(
    val sampleRate: Int = AudioMath.SAMPLE_RATE,
    val frameMs: Int = 20,
    val preRollMs: Int = AudioMath.PRE_ROLL_MS,
    val hangTimeMs: Int = AudioMath.HANG_TIME_MS,
    val thresholdRatio: Float = 3.0f,
    val minThreshold: Float = 0.004f,
    private val floorAdapt: Float = 0.05f,
    private val floorInitial: Float = 0.002f,
) {
    val frameSamples: Int = sampleRate * frameMs / 1000
    private val preRollFrames: Int = (preRollMs / frameMs).coerceAtLeast(0)
    private val hangFrames: Int = hangTimeMs / frameMs

    private val frame = ShortArray(frameSamples)
    private var frameCount = 0
    private val preRoll = ArrayDeque<ShortArray>(preRollFrames + 1)
    private var noiseFloor = floorInitial
    private var open = false
    private var silenceFrames = 0

    val isOpen: Boolean get() = open
    val noiseFloorLevel: Float get() = noiseFloor

    fun process(samples: ShortArray, offset: Int = 0, count: Int = samples.size - offset): List<ShortArray> {
        val out = ArrayList<ShortArray>()
        var pos = 0
        while (pos < count) {
            val take = minOf(frameSamples - frameCount, count - pos)
            System.arraycopy(samples, offset + pos, frame, frameCount, take)
            frameCount += take
            pos += take
            if (frameCount == frameSamples) {
                handleFrame(frame.copyOf(), out)
                frameCount = 0
            }
        }
        return out
    }

    private fun handleFrame(current: ShortArray, out: MutableList<ShortArray>) {
        val rms = AudioMath.rms(current)
        val threshold = maxOf(noiseFloor * thresholdRatio, minThreshold)
        val voiced = rms > threshold

        if (!open) {
            if (voiced) {
                if (preRollFrames > 0) out.addAll(preRoll)
                out.add(current)
                open = true
                silenceFrames = 0
                preRoll.clear()
            } else {
                adaptFloor(rms)
                pushPreRoll(current)
            }
            return
        }

        if (voiced) {
            silenceFrames = 0
            out.add(current)
        } else {
            silenceFrames++
            if (silenceFrames <= hangFrames) {
                out.add(current)
            } else {
                open = false
                silenceFrames = 0
                adaptFloor(rms)
                pushPreRoll(current)
            }
        }
    }

    private fun adaptFloor(rms: Float) {
        noiseFloor += (rms - noiseFloor) * floorAdapt
    }

    private fun pushPreRoll(frameCopy: ShortArray) {
        if (preRollFrames <= 0) return
        if (preRoll.size == preRollFrames) preRoll.removeFirst()
        preRoll.addLast(frameCopy)
    }

    fun reset() {
        frameCount = 0
        preRoll.clear()
        noiseFloor = floorInitial
        open = false
        silenceFrames = 0
    }
}
