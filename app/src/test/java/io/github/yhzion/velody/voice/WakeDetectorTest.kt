package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.PI
import kotlin.math.roundToInt
import kotlin.math.sin

class WakeDetectorTest {
    // Synthetic two-formant sweeps, not examples of Korean speech. The confuser changes just 60 ms.
    private fun phrase(
        middle: Int = 760,
        shift: Int = 0,
        lengths: IntArray = intArrayOf(8, 10, 3, 9, 9, 9),
    ): ShortArray {
        val frequencies = intArrayOf(410, 1410, middle, 1770, 550, 1110)
        val pcm = ShortArray(lengths.sum() * 480)
        var offset = 0
        for (part in frequencies.indices) {
            val f = frequencies[part] + shift
            val length = lengths[part] * 480
            for (i in 0 until length) {
                val u = i.toDouble() / length
                val t = 2 * PI * i / 24_000
                val envelope = 0.25 + 0.75 * sin(PI * u)
                val first = sin(t * (f - 60 + 70 * u))
                val second = sin(t * (1.7 * f + 270 - 50 * u))
                pcm[offset++] = (envelope * (8500 * first + 3900 * second)).roundToInt().toShort()
            }
        }
        return pcm
    }

    private val keyword = phrase()
    private val near = phrase(middle = 2250)
    private val other = phrase(shift = 2400)
    private val pause = ShortArray(18 * 480)

    private fun detector() = WakeDetector(listOf(keyword), listOf(near))

    // Reuse a read buffer with a stale tail and boundaries unrelated to analysis frames.
    private fun hits(detector: WakeDetector, pcm: ShortArray): Int {
        val chunk = ShortArray(1024)
        val sizes = intArrayOf(1, 219, 953, 640, 83)
        var offset = 0
        var reads = 0
        var found = 0
        while (offset < pcm.size) {
            val n = minOf(sizes[reads++ % sizes.size], pcm.size - offset)
            pcm.copyInto(chunk, 0, offset, offset + n)
            if (detector.accept(chunk, n)) found++
            offset += n
        }
        return found
    }

    @Test
    fun explicitNegativeRejectsAnOtherwiseCloseMatchAndTiesFailClosed() {
        val distantOnly = WakeDetector(listOf(keyword), listOf(other))
        assertEquals(1, hits(distantOnly, pause + near + pause))
        val detector = detector()
        assertEquals(0, hits(detector, pause + near + pause))
        assertEquals(1, hits(detector, keyword + pause))
        val ambiguous = WakeDetector(listOf(keyword), listOf(keyword))
        assertEquals(0, hits(ambiguous, pause + keyword + pause))
    }

    @Test
    fun matchesUnevenPacingWithLowerGainAndAnUnalignedOnset() {
        val slow = phrase(lengths = intArrayOf(13, 6, 5, 13, 5, 12))
        for (i in slow.indices) slow[i] = (slow[i] / 3).toShort()
        val detector = WakeDetector(listOf(keyword), listOf(other))
        assertEquals(1, hits(detector, pause + ShortArray(137) + slow + pause))
    }

    @Test
    fun needsAnEndpointAndDoesNotRetriggerUntilRearmed() {
        val detector = detector()
        assertEquals(0, hits(detector, ShortArray(48_000)))
        assertFalse(detector.accept(keyword, keyword.size))
        assertFalse(detector.accept(pause, 1920))
        assertEquals(1, hits(detector, pause))
        assertEquals(0, hits(detector, keyword + pause))
        assertEquals(0, hits(detector, ShortArray(48_000)))
        assertEquals(1, hits(detector, keyword + pause))
    }

    @Test
    fun resetDropsPartialSpeechAndClearsRefractoryState() {
        val detector = detector()
        assertFalse(detector.accept(pause + keyword, pause.size + keyword.size - 91))
        detector.reset()
        assertEquals(0, hits(detector, pause))
        assertEquals(1, hits(detector, keyword + pause))
        detector.reset()
        assertEquals(1, hits(detector, pause + keyword + pause))
    }

    @Test
    fun rejectsUnrelatedSpeechFragmentsAndAnOverlongRunEndingInTheKeyword() {
        val detector = WakeDetector(listOf(keyword), listOf(near.copyOf(8 * 480)))
        assertEquals(0, hits(detector, pause + other + pause))
        assertEquals(0, hits(detector, keyword.copyOf(keyword.size / 2) + pause))
        val continuous = ShortArray(5 * keyword.size) { keyword[it % keyword.size] }
        assertEquals(0, hits(detector, continuous + pause))
        assertEquals(1, hits(detector, keyword + pause))
    }

    @Test
    fun packagedMatricesPreserveClassBoundariesAndDetection() {
        val data = WakeDetector.compile(listOf(other, keyword), listOf(near))
        val loaded = WakeDetector.load(data)
        assertEquals(0, hits(loaded, pause + near + pause))
        assertEquals(1, hits(loaded, keyword + pause))
        loaded.reset()
        assertTrue(loaded.accept(pause + other + pause, other.size + 2 * pause.size))
        assertThrows(IllegalArgumentException::class.java) { WakeDetector.load(data.copyOf(data.size - 1)) }
        assertThrows(IllegalArgumentException::class.java) { WakeDetector.load(data + 0.toByte()) }
    }

    @Test
    fun rejectsSilentReferencesMissingConfusersAndInvalidReadLengths() {
        assertThrows(IllegalArgumentException::class.java) { WakeDetector.compile(listOf(pause), listOf(near)) }
        assertThrows(IllegalArgumentException::class.java) { WakeDetector(listOf(keyword), emptyList()) }
        val detector = detector()
        assertThrows(IllegalArgumentException::class.java) { detector.accept(keyword, keyword.size + 1) }
        assertThrows(IllegalArgumentException::class.java) { detector.accept(keyword, -1) }
    }
}
