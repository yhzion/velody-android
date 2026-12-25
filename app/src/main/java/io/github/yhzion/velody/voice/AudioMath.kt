package io.github.yhzion.velody.voice

import kotlin.math.log10
import kotlin.math.roundToInt
import kotlin.math.sqrt

/** Pure PCM/level/waveform math shared by capture, playback and tests. */
object AudioMath {
    const val SAMPLE_RATE = 24_000
    const val CHUNK_SAMPLES = 3200
    const val PRE_ROLL_MS = 300
    const val HANG_TIME_MS = 800
    private const val DB_FLOOR = -60f
    private const val DB_CEIL = -10f

    /** Up to here a sum of squared 16-bit samples (each at most 2^30) stays within 2^53, exact in a Double. */
    private const val MAX_EXACT_RMS_SAMPLES = 1 shl 23
    private const val PCM16_SQUARE_SCALE = 32768.0 * 32768.0

    fun pcm16ToFloat(sample: Short): Float = sample / 32768f

    fun floatToPcm16(value: Float): Short =
        (value.coerceIn(-1f, 1f) * 32767f).roundToInt().coerceIn(-32768, 32767).toShort()

    fun pcm16ToFloats(samples: ShortArray, offset: Int = 0, count: Int = samples.size - offset): FloatArray {
        val out = FloatArray(count)
        for (i in 0 until count) out[i] = pcm16ToFloat(samples[offset + i])
        return out
    }

    fun rms(samples: FloatArray): Float {
        if (samples.isEmpty()) return 0f
        var sum = 0.0
        for (v in samples) sum += v.toDouble() * v.toDouble()
        return sqrt(sum / samples.size).toFloat()
    }

    fun rms(samples: ShortArray, offset: Int = 0, count: Int = samples.size - offset): Float {
        if (count <= 0) return 0f
        if (count > MAX_EXACT_RMS_SAMPLES) return rmsOfLongSpan(samples, offset, count)
        // Same bits as summing the squares of normalized samples: neither sum rounds at this length.
        var sum = 0L
        for (i in 0 until count) {
            val v = samples[offset + i].toInt()
            sum += (v * v).toLong()
        }
        return sqrt(sum.toDouble() / PCM16_SQUARE_SCALE / count).toFloat()
    }

    private fun rmsOfLongSpan(samples: ShortArray, offset: Int, count: Int): Float {
        var sum = 0.0
        for (i in 0 until count) {
            val v = samples[offset + i] / 32768.0
            sum += v * v
        }
        return sqrt(sum / count).toFloat()
    }

    /** Maps linear RMS amplitude to 0..1 on a dB scale: -60 dB -> 0, -10 dB -> 1. */
    fun dbLevel(rms: Float): Float {
        if (rms <= 1e-6f) return 0f
        val db = 20f * log10(rms)
        return ((db - DB_FLOOR) / (DB_CEIL - DB_FLOOR)).coerceIn(0f, 1f)
    }

    fun level(samples: ShortArray, offset: Int = 0, count: Int = samples.size - offset): Float =
        dbLevel(rms(samples, offset, count))

    /** PCM16 little-endian bytes from samples. */
    fun shortBytes(samples: ShortArray, offset: Int = 0, count: Int = samples.size - offset): ByteArray {
        val out = ByteArray(count * 2)
        for (i in 0 until count) {
            val v = samples[offset + i].toInt()
            out[i * 2] = (v and 0xFF).toByte()
            out[i * 2 + 1] = ((v shr 8) and 0xFF).toByte()
        }
        return out
    }

    /** Decodes PCM16 little-endian bytes into samples. Odd trailing byte is ignored. */
    fun bytesToShorts(bytes: ByteArray, length: Int = bytes.size): ShortArray {
        val n = length.coerceAtMost(bytes.size) / 2
        val out = ShortArray(n)
        for (i in 0 until n) {
            val lo = bytes[i * 2].toInt() and 0xFF
            val hi = bytes[i * 2 + 1].toInt()
            out[i] = ((hi shl 8) or lo).toShort()
        }
        return out
    }

    /** Attack fast, release slow smoothing for a 0..1 level. */
    class LevelSmoother(
        private val attack: Float = 0.5f,
        private val release: Float = 0.08f,
    ) {
        var value: Float = 0f
            private set

        fun next(target: Float): Float {
            val t = target.coerceIn(0f, 1f)
            val coef = if (t > value) attack else release
            value += (t - value) * coef
            return value
        }

        fun reset() {
            value = 0f
        }
    }

    /** Rolling history of [bins] magnitudes 0..1, oldest at index 0, newest at the last index. */
    class WaveformHistory(val bins: Int = 32) {
        private val ring = FloatArray(bins)

        @Synchronized
        fun push(magnitude: Float) {
            if (bins <= 1) {
                ring[0] = magnitude.coerceIn(0f, 1f)
                return
            }
            System.arraycopy(ring, 1, ring, 0, bins - 1)
            ring[bins - 1] = magnitude.coerceIn(0f, 1f)
        }

        @Synchronized
        fun snapshot(): FloatArray = ring.copyOf()

        @Synchronized
        fun reset() = ring.fill(0f)
    }

    /** Slices arbitrary sample reads into fixed-size chunks. */
    class Chunker(private val chunkSamples: Int = CHUNK_SAMPLES) {
        private val pending = ShortArray(chunkSamples)
        private var pendingCount = 0

        val buffered: Int get() = pendingCount

        fun push(
            samples: ShortArray,
            offset: Int = 0,
            count: Int = samples.size - offset,
            emit: (ShortArray) -> Unit,
        ) {
            var pos = 0
            while (pos < count) {
                val take = minOf(chunkSamples - pendingCount, count - pos)
                System.arraycopy(samples, offset + pos, pending, pendingCount, take)
                pendingCount += take
                pos += take
                if (pendingCount == chunkSamples) {
                    emit(pending.copyOf())
                    pendingCount = 0
                }
            }
        }

        fun flush(emit: (ShortArray) -> Unit) {
            if (pendingCount > 0) emit(pending.copyOf(pendingCount))
            pendingCount = 0
        }
    }
}
