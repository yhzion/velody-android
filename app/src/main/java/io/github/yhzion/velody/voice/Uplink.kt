package io.github.yhzion.velody.voice

/**
 * When Velody's own voice sounds in the room. The phone cannot say when a Bluetooth loudspeaker really plays a sample, so
 * this is the widest span it can take: half the track's buffer at the earliest, all of it plus [tailMs] at the latest.
 */
internal class HerVoice(private val bufferMs: Long, private val tailMs: () -> Long = { TAIL_MS }) {
    private var from = 0L
    private var until = 0L

    /** A voiced block was handed to the audio track at [now]. */
    @Synchronized
    fun played(now: Long) {
        val begins = now + bufferMs / 2
        if (begins > until) from = begins
        until = now + bufferMs + tailMs()
    }

    /** Whether any of what the microphone recorded from [start] to [end] can hold her voice. */
    @Synchronized
    fun sounds(start: Long, end: Long): Boolean = start < until && end > from

    companion object {
        /** The mixer and the Bluetooth link (up to 350 ms) and the room's own echo (150 ms). */
        const val TAIL_MS = 500L

        /** A computer that plays the phone's sound: the line to it, what it keeps in hand (up to 400 ms) and the room's echo. */
        fun elsewhereTail(delayMs: Long?) = (delayMs ?: 500L) + 400L

        /** Quieter than this she says nothing. */
        const val VOICED_RMS = 0.004f
    }
}

/**
 * What the gateway hears of a conversation, and whether the boss is speaking over music.
 *
 * With [open] sound (a loudspeaker in the room, no echo canceller) the microphone carries the music and her voice as well.
 * Her voice is replaced by silence. While music plays only what stands out from it passes: the gateway finds the end of a
 * sentence by the quiet after it, and steady music never lets it come. Everywhere else the sound passes as it is.
 * As much sound leaves as came in, because the gateway's clock runs on it.
 */
internal class Uplink(private val open: Boolean) {
    // Only [open] sound leaves as the gate's frames; elsewhere the gate just tells whether he speaks.
    private val gate = EnergyGate(hangTimeMs = 300, retainAudio = open)
    private val silence = ShortArray(AudioMath.SAMPLE_RATE / 10)
    private var music = 0f
    private var learning = 0 // samples until the gate knows how loud the music is
    private var sinceSpeech = RELEASE_SAMPLES
    private var owed = 0 // samples that came in and did not leave yet; negative after a pre-roll

    /** The boss speaks over music, or did within the last [RELEASE_SAMPLES]. */
    @Volatile
    var speaking = false
        private set

    /** [loudness]: 0 without music, 1 at full volume, less while it is lowered. Returns whether he can be heard: not while
     * silence takes the place of her voice. */
    fun push(samples: ShortArray, count: Int, loudness: Float, herVoice: Boolean, send: (ShortArray, Int) -> Unit): Boolean {
        if (loudness != music) musicChanged(loudness)
        if (open && herVoice) {
            quiet(count)
            sendSilence(count, send)
            return false
        }
        if (music == 0f) {
            send(samples, count)
            return true
        }
        val heard = gate.process(samples, 0, count)
        if (learning > 0) {
            learning -= count
            send(samples, count)
            return true
        }
        if (gate.isOpen) {
            sinceSpeech = 0
            speaking = true
        } else {
            quiet(count)
        }
        if (!open) {
            send(samples, count)
            return true
        }
        owed += count
        for (frame in heard) {
            send(frame, frame.size)
            owed -= frame.size
        }
        if (owed > 0) {
            sendSilence(owed, send)
            owed = 0
        }
        return true
    }

    /** He was not heard for a while: what the gate knew of the music is old, and nobody speaks. */
    fun restart() = musicChanged(0f)

    private fun musicChanged(loudness: Float) {
        when {
            loudness == 0f || music == 0f -> {
                gate.reset()
                learning = LEARN_SAMPLES
                sinceSpeech = RELEASE_SAMPLES
                speaking = false
                owed = 0
            }
            // The volume was changed by Velody herself: the music in the microphone follows, and must not pass for speech.
            open -> gate.scale(loudness / music)
        }
        music = loudness
    }

    private fun quiet(count: Int) {
        sinceSpeech = minOf(sinceSpeech + count, RELEASE_SAMPLES)
        if (sinceSpeech == RELEASE_SAMPLES) speaking = false
    }

    private fun sendSilence(count: Int, send: (ShortArray, Int) -> Unit) {
        var left = count
        while (left > 0) {
            val n = minOf(left, silence.size)
            send(silence, n)
            left -= n
        }
    }

    private companion object {
        const val LEARN_SAMPLES = AudioMath.SAMPLE_RATE * 2

        /** The music stays low this long after his last word, or it would swell in every pause. */
        const val RELEASE_SAMPLES = AudioMath.SAMPLE_RATE * 3 / 2
    }
}
