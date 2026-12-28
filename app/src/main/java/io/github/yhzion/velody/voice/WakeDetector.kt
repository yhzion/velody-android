package io.github.yhzion.velody.voice

import java.nio.ByteBuffer
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.ln
import kotlin.math.roundToInt
import kotlin.math.sin
import kotlin.math.sqrt

/** Single-stream, on-device 하이 벨로디 spotter. Only the unfinished 20 ms analysis window spans reads. */
internal class WakeDetector private constructor(
    private val positiveCount: Int,
    private val templates: Array<ByteArray>,
) {
    constructor(positive: List<ShortArray>, negative: List<ShortArray>) :
        this(positive.size, extract(positive, negative))

    private val frame = Frame()
    private val levels = DoubleArray(120) { Double.POSITIVE_INFINITY }
    private var nextLevel = 0
    private val utterance = ByteArray(MAX_FRAMES * DIM)
    private var voiced = 0
    private var elapsed = 0
    private var quiet = 0
    private var inhibited = 0
    private val rowA = IntArray(MAX_FRAMES + 1)
    private val rowB = IntArray(MAX_FRAMES + 1)

    /** His own calls, if he has taught them: they count beside the built-in ones. */
    var own: OwnVoice? = null

    /** Consumes the entire valid prefix of a 24 kHz mono PCM16 read, even on a hit. */
    fun accept(samples: ShortArray, count: Int): Boolean {
        var hit = false
        feed(samples, count) { matches().also { if (it) hit = true } }
        return hit
    }

    /** For learning a voice: the features of an utterance that ended within this read, instead of a match. */
    fun utterance(samples: ShortArray, count: Int): ByteArray? {
        var heard: ByteArray? = null
        feed(samples, count) {
            heard = utterance.copyOf(voiced * DIM)
            false
        }
        return heard
    }

    /** [ended] is asked at the end of every utterance that is long enough; true holds the detector for a while. */
    private inline fun feed(samples: ShortArray, count: Int, ended: () -> Boolean) {
        require(count in 0..samples.size)
        var offset = 0
        while (offset < count) {
            val n = minOf(SAMPLES - frame.size, count - offset)
            frame.append(samples, offset, n)
            offset += n
            if (frame.size == SAMPLES) {
                if (utteranceEnded()) discard(if (voiced >= MIN_FRAMES && ended()) REFRACTORY else 0)
                frame.clear()
            }
        }
    }

    fun reset() {
        frame.clear()
        levels.fill(Double.POSITIVE_INFINITY) // not known yet, which is not quiet: steady noise at the start is no speech
        nextLevel = 0
        discard(0)
    }

    private fun discard(hold: Int) {
        utterance.fill(0, 0, voiced * DIM)
        voiced = 0
        elapsed = 0
        quiet = 0
        inhibited = hold
    }

    private fun utteranceEnded(): Boolean {
        val rms = frame.rms
        // Test against the recent quiet decile without sorting or storing audio.
        val speech = rms >= MIN_RMS && levels.count { it * 2.6 < rms } >= levels.size / 10
        levels[nextLevel] = rms
        nextLevel = (nextLevel + 1) % levels.size
        if (inhibited > 0) {
            // Never start matching halfway through speech that began during the hold.
            inhibited = maxOf(inhibited - 1, if (speech) END_FRAMES else 0)
            return false
        }
        if (!speech && voiced == 0) return false
        elapsed++
        if (speech) {
            if (elapsed > MAX_FRAMES) {
                discard(END_FRAMES)
            } else {
                quiet = 0
                frame.mfcc(utterance, voiced * DIM)
                voiced++
            }
            return false
        }
        return ++quiet >= END_FRAMES
    }

    private fun matches(): Boolean {
        own?.let { if (it.calls.any { call -> distance(utterance, voiced, call, rowA, rowB) < it.limit }) return true }
        var best = Float.POSITIVE_INFINITY
        for (i in 0 until positiveCount) best = minOf(best, distance(utterance, voiced, templates[i], rowA, rowB))
        if (best >= MAX_DISTANCE) return false
        for (i in positiveCount until templates.size) {
            if (best >= NEGATIVE_RATIO * distance(utterance, voiced, templates[i], rowA, rowB)) return false
        }
        return true
    }

    companion object {
        /** Endpoint-to-endpoint DTW of the first [n] frames of [a] with [reference], in a band about the relative-time
         * diagonal. Diagonals consume two frames, insertions/deletions one, so every path has the same normalization weight. */
        private fun distance(a: ByteArray, n: Int, reference: ByteArray, rowA: IntArray, rowB: IntArray): Float {
            val m = reference.size / DIM
            if (minOf(n, m) * 5 < maxOf(n, m) * 3) return Float.POSITIVE_INFINITY
            val radius = maxOf(2, m / 5)
            var prev = rowA
            var curr = rowB
            prev.fill(INF, 0, m + 1)
            prev[0] = 0
            for (i in 1..n) {
                curr.fill(INF, 0, m + 1)
                val center = i * m / n
                val from = (i - 1) * DIM
                for (j in maxOf(1, center - radius)..minOf(m, center + radius)) {
                    val b = (j - 1) * DIM
                    var cost = 0
                    for (k in 0 until DIM) {
                        val delta = a[from + k] - reference[b + k]
                        cost += delta * delta
                    }
                    val stretch = minOf(prev[j], curr[j - 1]) + STRETCH_COST
                    curr[j] = cost + minOf(prev[j - 1] + cost, stretch)
                }
                val tmp = prev
                prev = curr
                curr = tmp
            }
            return prev[m].toFloat() / ((n + m) * SCALE * SCALE)
        }

        internal fun distance(a: ByteArray, b: ByteArray): Float =
            distance(a, a.size / DIM, b, IntArray(MAX_FRAMES + 1), IntArray(MAX_FRAMES + 1))

        private const val RATE = 24_000
        private const val SAMPLES = RATE / 50
        private const val MIN_RMS = 100.0
        private const val MIN_FRAMES = 12
        private const val MAX_FRAMES = 150
        private const val END_FRAMES = 12
        private const val REFRACTORY = 60
        private const val MAX_DISTANCE = 0.40f
        private const val NEGATIVE_RATIO = 0.90f
        private const val STRETCH_COST = 400 // ~0.025 in unit-vector squared distance
        private const val INF = Int.MAX_VALUE / 2
        const val DIM = 12
        private const val SCALE = 127
        private const val MAGIC = 0x56574B01 // VWK, feature format 1
        private const val MAX_PER_CLASS = 512

        private fun extract(positive: List<ShortArray>, negative: List<ShortArray>): Array<ByteArray> {
            require(positive.size in 1..MAX_PER_CLASS && negative.size in 1..MAX_PER_CLASS)
            val frame = Frame()
            val matrix = ByteArray(MAX_FRAMES * DIM)
            return Array(positive.size + negative.size) { i ->
                val pcm = if (i < positive.size) positive[i] else negative[i - positive.size]
                var rows = 0
                for (start in pcm.indices step SAMPLES) {
                    frame.append(pcm, start, minOf(SAMPLES, pcm.size - start))
                    if (frame.rms >= MIN_RMS) {
                        require(rows < MAX_FRAMES) { "Wake reference too long" }
                        frame.mfcc(matrix, rows * DIM)
                        rows++
                    }
                    frame.clear()
                }
                require(rows >= minRows(i, positive.size)) { "Insufficient speech in wake reference" }
                matrix.copyOf(rows * DIM)
            }
        }

        // Confusers can be isolated fragments of the phrase.
        private fun minRows(index: Int, positives: Int) = if (index < positives) MIN_FRAMES else 3

        /** Version, class counts, then length-prefixed signed-byte MFCC matrices. No PCM. */
        fun compile(positive: List<ShortArray>, negative: List<ShortArray>): ByteArray {
            val matrices = extract(positive, negative)
            val out = ByteBuffer.allocate(8 + matrices.sumOf { 1 + it.size })
            out.putInt(MAGIC)
            out.putShort(positive.size.toShort())
            out.putShort(negative.size.toShort())
            for (matrix in matrices) {
                out.put((matrix.size / DIM).toByte())
                out.put(matrix)
            }
            return out.array()
        }

        fun load(data: ByteArray): WakeDetector {
            val input = ByteBuffer.wrap(data)
            require(input.remaining() >= 8 && input.int == MAGIC)
            val positive = input.short.toInt()
            val negative = input.short.toInt()
            require(positive in 1..MAX_PER_CLASS && negative in 1..MAX_PER_CLASS)
            val matrices = Array(positive + negative) { i ->
                require(input.hasRemaining())
                val rows = input.get().toInt() and 0xff
                require(rows in minRows(i, positive)..MAX_FRAMES && input.remaining() >= rows * DIM)
                ByteArray(rows * DIM).also { input.get(it) }
            }
            require(!input.hasRemaining())
            return WakeDetector(positive, matrices)
        }

        private const val FFT_BITS = 9
        private const val N = 1 shl FFT_BITS
        private const val BANDS = 24
        private val order = IntArray(SAMPLES) { Integer.reverse(it) ushr (32 - FFT_BITS) }
        private val window = DoubleArray(SAMPLES) { 0.5 - 0.5 * cos(2 * PI * it / (SAMPLES - 1)) }
        private val cosine = DoubleArray(N / 2) { cos(2 * PI * it / N) }
        private val sine = DoubleArray(N / 2) { -sin(2 * PI * it / N) }
        // Equally spaced in mel from 100 to 7600 Hz.
        private val edges = IntArray(BANDS + 2) {
            val hz = 800.0 * exp(ln(8300.0 / 800.0) * it / (BANDS + 1)) - 700.0
            (hz * N / RATE).roundToInt()
        }
        private val dct = Array(DIM) { k ->
            DoubleArray(BANDS) { b -> cos(PI * (k + 1) * (b + 0.5) / BANDS) }
        }
    }

    /** Pre-emphasize and window directly into bit-reversed FFT scratch. */
    private class Frame {
        private val real = DoubleArray(N)
        private val imag = DoubleArray(N)
        private val mel = DoubleArray(BANDS)
        private val cepstrum = DoubleArray(DIM)
        private var last = 0.0
        private var sum = 0.0
        private var squares = 0.0
        var size = 0
            private set
        val rms get() = sqrt((squares - sum * sum / SAMPLES) / SAMPLES)

        fun append(pcm: ShortArray, offset: Int, count: Int) {
            for (i in offset until offset + count) {
                val x = pcm[i].toDouble()
                sum += x
                squares += x * x
                real[order[size]] = (x - 0.96 * last) * window[size]
                last = x
                size++
            }
        }

        fun clear() {
            real.fill(0.0)
            imag.fill(0.0)
            mel.fill(0.0)
            cepstrum.fill(0.0)
            last = 0.0
            sum = 0.0
            squares = 0.0
            size = 0
        }

        fun mfcc(out: ByteArray, offset: Int) {
            // Zero-pad the last partial reference exactly as if followed by silence.
            if (size < SAMPLES) real[order[size]] = -0.96 * last * window[size]
            powerSpectrum()
            var peak = 1e-12
            for (b in 0 until BANDS) {
                val lo = edges[b]
                val mid = edges[b + 1]
                val hi = edges[b + 2]
                var left = 0.0
                var right = 0.0
                for (i in lo until mid) left += real[i] * (i - lo)
                for (i in mid until hi) right += real[i] * (hi - i)
                mel[b] = left / (mid - lo) + right / (hi - mid)
                peak = maxOf(peak, mel[b])
            }
            for (b in mel.indices) mel[b] = ln(maxOf(mel[b], peak * 1e-4))
            // Omit C0 (gain), downweight spectral tilt, then normalize each vector to unit length.
            var norm = 1e-12
            for (k in cepstrum.indices) {
                var c = 0.0
                for (b in mel.indices) c += mel[b] * dct[k][b]
                if (k == 0) c *= 0.5
                cepstrum[k] = c
                norm += c * c
            }
            val scale = SCALE / sqrt(norm)
            for (k in cepstrum.indices) out[offset + k] = (cepstrum[k] * scale).roundToInt().toByte()
        }

        private fun powerSpectrum() {
            var half = 1
            while (half < N) {
                val stride = N / (2 * half)
                for (start in 0 until N step 2 * half) {
                    for (k in 0 until half) {
                        val a = start + k
                        val b = a + half
                        val c = cosine[k * stride]
                        val s = sine[k * stride]
                        val re = c * real[b] - s * imag[b]
                        val im = s * real[b] + c * imag[b]
                        real[b] = real[a] - re
                        imag[b] = imag[a] - im
                        real[a] += re
                        imag[a] += im
                    }
                }
                half *= 2
            }
            for (i in 0..N / 2) real[i] = real[i] * real[i] + imag[i] * imag[i]
        }
    }
}
