package io.github.yhzion.velody.voice

/**
 * Finds his voice in what the microphone records: over music from a loudspeaker only what stands out from it is passed on
 * ([Uplink]), and one recorder takes over from another where he pauses ([MicRelay]). While closed it keeps the last 300 ms
 * of audio as pre-roll and stays silent. When a 20 ms frame exceeds a noise floor threshold it opens, emits the pre-roll
 * and voiced audio, then keeps streaming for the hang time after speech stops. The floor is the quiet fifth of the last two
 * seconds: steady noise (a fan, traffic, a song) becomes its own floor, while the pauses between words keep the floor low
 * while he speaks. With [retainAudio] false it only decides: [isOpen] and the floor are the same, but no sound is kept and
 * [process] returns nothing.
 */
class EnergyGate(
    val sampleRate: Int = AudioMath.SAMPLE_RATE,
    val frameMs: Int = 20,
    val preRollMs: Int = AudioMath.PRE_ROLL_MS,
    val hangTimeMs: Int = AudioMath.HANG_TIME_MS,
    val thresholdRatio: Float = 3.0f,
    val minThreshold: Float = 0.004f,
    private val windowMs: Int = 2000,
    private val floorInitial: Float = 0.002f,
    private val retainAudio: Boolean = true,
) {
    val frameSamples: Int = sampleRate * frameMs / 1000
    private val preRollFrames: Int = (preRollMs / frameMs).coerceAtLeast(0)
    private val hangFrames: Int = hangTimeMs / frameMs

    private val frame = ShortArray(frameSamples)
    private var frameCount = 0
    private val preRoll = ArrayDeque<ShortArray>(if (retainAudio) preRollFrames + 1 else 0)
    private val window = (windowMs / frameMs).coerceAtLeast(3)
    private val levels = FloatArray(window)
    private val scratch = FloatArray(window)
    private var levelCount = 0
    private var levelNext = 0
    private var open = false
    private var silenceFrames = 0

    val isOpen: Boolean get() = open

    /** Quiet fifth of the recent input (history shorter than the window counts as quiet). */
    val noiseFloorLevel: Float
        get() {
            if (levelCount == 0) return floorInitial
            System.arraycopy(levels, 0, scratch, 0, levelCount)
            scratch.fill(floorInitial, levelCount, window)
            java.util.Arrays.sort(scratch, 0, window)
            return maxOf(scratch[(0.2f * (window - 1)).toInt()], floorInitial)
        }

    fun process(samples: ShortArray, offset: Int = 0, count: Int = samples.size - offset): List<ShortArray> {
        val out = if (retainAudio) ArrayList<ShortArray>() else null
        var pos = 0
        while (pos < count) {
            val take = minOf(frameSamples - frameCount, count - pos)
            System.arraycopy(samples, offset + pos, frame, frameCount, take)
            frameCount += take
            pos += take
            if (frameCount == frameSamples) {
                handleFrame(out)
                frameCount = 0
            }
        }
        return out ?: emptyList()
    }

    /** Decides on the full [frame], and adds what is to be heard to [out] unless this gate only decides. */
    private fun handleFrame(out: MutableList<ShortArray>?) {
        val rms = AudioMath.rms(frame)
        levels[levelNext] = rms
        levelNext = (levelNext + 1) % window
        if (levelCount < window) levelCount++
        val threshold = maxOf(noiseFloorLevel * thresholdRatio, minThreshold)

        if (rms > threshold) {
            open = true
            silenceFrames = 0
        } else if (open && ++silenceFrames > hangFrames) {
            open = false
            silenceFrames = 0
        }

        if (out == null) return
        val current = frame.copyOf()
        if (open) {
            // Holds something only when the gate has just opened.
            out.addAll(preRoll)
            preRoll.clear()
            out.add(current)
        } else {
            pushPreRoll(current)
        }
    }

    private fun pushPreRoll(frameCopy: ShortArray) {
        if (preRollFrames <= 0) return
        if (preRoll.size == preRollFrames) preRoll.removeFirst()
        preRoll.addLast(frameCopy)
    }

    /** The sound that makes up the floor was made [factor] times as loud at its source. */
    fun scale(factor: Float) {
        for (i in 0 until levelCount) levels[i] *= factor
    }

    fun reset() {
        frameCount = 0
        preRoll.clear()
        levelCount = 0
        levelNext = 0
        open = false
        silenceFrames = 0
    }
}
