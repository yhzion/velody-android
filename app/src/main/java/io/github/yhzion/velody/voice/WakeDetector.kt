package io.github.yhzion.velody.voice

import kotlin.math.sqrt

/** Hears whether he calls, in what the phone's microphone gives while Velody waits. */
internal interface WakeEar {
    /** Takes the first [count] samples, 24 kHz mono, and tells whether a call has just been heard. */
    fun accept(samples: ShortArray, count: Int): Boolean

    /** What comes next has nothing to do with what came before, and nothing of that is kept. */
    fun reset()
}

/** A model that knows the call. */
internal interface CallSpotter {
    /** Forgets everything and hears from here. */
    fun begin()

    /** 24 kHz mono within -1..1. True once the call was in what came since [begin]. */
    fun hear(samples: FloatArray): Boolean

    fun end()
}

/**
 * Lets the [spotter] hear one utterance at a time, afresh and at an even level: in one long stream and as recorded it
 * missed most of the calls from across a room. While nothing stands out of the room the model rests.
 */
internal class WakeDetector(private val spotter: CallSpotter) : WakeEar {
    private val frame = FloatArray(FRAME)
    private var filled = 0

    // The last 2.4 s. Not known yet is not quiet: steady noise at the start is no speech.
    private val levels = FloatArray(120) { Float.POSITIVE_INFINITY }
    private var nextLevel = 0

    /** One bit for each of the last 40 frames, the newest lowest: did it stand out of the room? */
    private var loud = 0L
    private var loudest = LEAST_LEVEL

    // How an utterance begins is heard too, although it stands out only later.
    private val before = FloatArray(BEFORE * FRAME)
    private var kept = 0
    private var nextKept = 0
    private var hearing = false

    override fun accept(samples: ShortArray, count: Int): Boolean {
        require(count in 0..samples.size)
        var call = false
        for (i in 0 until count) {
            frame[filled++] = AudioMath.pcm16ToFloat(samples[i])
            if (filled == FRAME) {
                filled = 0
                if (frameHeard()) call = true
            }
        }
        return call
    }

    override fun reset() {
        rest()
        frame.fill(0f)
        filled = 0
        levels.fill(Float.POSITIVE_INFINITY)
        nextLevel = 0
        loud = 0
        loudest = LEAST_LEVEL
        before.fill(0f)
        kept = 0
        nextKept = 0
    }

    private fun rest() {
        if (hearing) spotter.end()
        hearing = false
    }

    private fun frameHeard(): Boolean {
        var power = 0f
        for (x in frame) power += x * x
        val level = sqrt(power / FRAME)
        val standsOut = level >= LEAST_SPEECH && levels.count { it * ABOVE_ROOM < level } >= levels.size / 10
        levels[nextLevel] = level
        nextLevel = (nextLevel + 1) % levels.size
        loud = (loud shl 1 or (if (standsOut) 1 else 0)) and LAST_40
        // Turned up by the loudest of the last seconds, so that a pause within the call stays a pause.
        loudest = maxOf(level, loudest * FADE, LEAST_LEVEL)
        val gain = minOf(EVEN_LEVEL / loudest, MOST_GAIN)
        for (i in frame.indices) frame[i] = (frame[i] * gain).coerceIn(-1f, 1f)
        val call = heard(standsOut)
        frame.copyInto(before, nextKept * FRAME)
        nextKept = (nextKept + 1) % BEFORE
        kept = minOf(kept + 1, BEFORE)
        return call
    }

    private fun heard(standsOut: Boolean): Boolean {
        var call = false
        if (!hearing) {
            if (!standsOut || (loud and LAST_10).countOneBits() < SPEECH_FRAMES) return false
            hearing = true
            spotter.begin()
            spotter.hear(LEAD)
            for (i in 0 until kept) {
                val from = (nextKept - kept + i + BEFORE) % BEFORE * FRAME
                if (spotter.hear(before.copyOfRange(from, from + FRAME))) call = true
            }
        }
        if (spotter.hear(frame)) call = true
        if (!call && loud.countOneBits() < SPEECH_FRAMES) {
            call = spotter.hear(PAUSE) // the model answers only after a pause
            rest()
        } else if (call) {
            rest()
            loud = 0
            kept = 0 // or what he goes on to say would begin with the same call
        }
        return call
    }

    // Chosen on recordings of one voice at 30 cm, 1 m and 2 m and on two hours of public Korean speech.
    private companion object {
        const val FRAME = AudioMath.SAMPLE_RATE / 50
        const val LEAST_SPEECH = 80f / 32768
        const val ABOVE_ROOM = 3f
        const val SPEECH_FRAMES = 4
        const val LAST_10 = (1L shl 10) - 1
        const val LAST_40 = (1L shl 40) - 1
        const val BEFORE = 30
        const val EVEN_LEVEL = 0.12f
        const val LEAST_LEVEL = 0.003f
        const val MOST_GAIN = 30f
        const val FADE = 0.995f
        val LEAD = FloatArray(AudioMath.SAMPLE_RATE / 5)
        val PAUSE = FloatArray(AudioMath.SAMPLE_RATE)
    }
}
