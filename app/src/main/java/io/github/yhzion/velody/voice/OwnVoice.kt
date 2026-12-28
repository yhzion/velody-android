package io.github.yhzion.velody.voice

import java.nio.ByteBuffer

/** A few calls in his own voice, as the detector's features. The sound itself is never kept. */
internal class OwnVoice private constructor(val calls: List<ByteArray>) {
    /** How far a call may be from the nearest of these: as far as they are from each other, and a little more. */
    val limit: Float = (calls.indices.maxOf { i ->
        calls.indices.filter { it != i }.minOf { WakeDetector.distance(calls[i], calls[it]) }
    } * 1.2f).coerceIn(0.06f, FARTHEST)

    fun toBytes(): ByteArray {
        val out = ByteBuffer.allocate(4 + calls.sumOf { 1 + it.size })
        out.putInt(MAGIC)
        for (call in calls) {
            out.put((call.size / WakeDetector.DIM).toByte())
            out.put(call)
        }
        return out.array()
    }

    /**
     * Collects [CALLS] calls that sound alike. Whether they are 하이 벨로디 is not checked: the voices that need this most
     * are as far from the built-in calls as other phrases are.
     */
    class Lesson(private val detector: WakeDetector) {
        enum class Heard { GOOD, UNCLEAR, DIFFERENT, DONE }

        private val calls = ArrayList<ByteArray>()
        private var strange = 0
        val count get() = calls.size

        /** What the utterance that ended within this read was worth; null while there is none. */
        fun hear(samples: ShortArray, count: Int): Heard? {
            val call = detector.utterance(samples, count) ?: return null
            if (call.size / WakeDetector.DIM !in SHORTEST..LONGEST) return Heard.UNCLEAR
            if (calls.isNotEmpty() && calls.minOf { WakeDetector.distance(call, it) } >= FARTHEST) {
                // Perhaps the first one was the odd one out.
                if (++strange == 3) {
                    calls.clear()
                    strange = 0
                }
                return Heard.DIFFERENT
            }
            strange = 0
            calls.add(call)
            return if (calls.size == CALLS) Heard.DONE else Heard.GOOD
        }

        fun result(): OwnVoice {
            check(calls.size == CALLS)
            return OwnVoice(calls.toList())
        }
    }

    companion object {
        const val CALLS = 5
        private const val FARTHEST = 0.25f // other phrases in the same voice begin at about 0.28
        private const val SHORTEST = 20 // frames of 20 ms
        private const val LONGEST = 100
        private const val MAGIC = 0x564F5701 // VOW, format 1

        fun read(bytes: ByteArray): OwnVoice {
            val input = ByteBuffer.wrap(bytes)
            require(input.remaining() >= 4 && input.int == MAGIC)
            val calls = List(CALLS) {
                require(input.hasRemaining())
                val rows = input.get().toInt()
                require(rows in SHORTEST..LONGEST && input.remaining() >= rows * WakeDetector.DIM)
                ByteArray(rows * WakeDetector.DIM).also { input.get(it) }
            }
            require(!input.hasRemaining())
            return OwnVoice(calls)
        }
    }
}
