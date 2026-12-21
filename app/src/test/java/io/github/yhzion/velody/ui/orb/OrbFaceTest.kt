package io.github.yhzion.velody.ui.orb

import kotlin.math.PI
import kotlin.math.sqrt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class OrbFaceTest {
    @Test
    fun `blink schedule fires every 3 to 6 seconds within a minute loop`() {
        val onsets = orbBlinkOnsets()
        assertTrue(onsets.size >= 10)
        for (i in onsets.indices) {
            val next = if (i + 1 < onsets.size) onsets[i + 1] else onsets[0] + 60f
            val gap = next - onsets[i]
            assertTrue("blink gap $gap outside 3..6", gap in 3.0f..6.0f)
        }
    }

    @Test
    fun `blink openness is open most of the time and dips on each blink`() {
        val onsets = orbBlinkOnsets()
        assertTrue(blinkOpenness(0f) > 0.99f)
        for (onset in onsets) {
            val mid = onset + 0.09f
            assertTrue("expected blink at $onset", blinkOpenness(mid) < 0.2f)
            assertTrue("open away from blink", blinkOpenness(onset + 0.4f) > 0.99f)
        }
        for (i in 0..600) {
            val v = blinkOpenness(i * 0.1f)
            assertTrue(v in 0.05f..1f)
        }
    }

    @Test
    fun `gaze saccades stay bounded and move between segments`() {
        val out = FloatArray(2)
        gazeOffset(0.5f, out)
        val x0 = out[0]
        val y0 = out[1]
        assertTrue(x0 in -1f..1f && y0 in -1f..1f)
        gazeOffset(0.8f, out)
        assertEquals("gaze holds mid-segment", x0, out[0], 1e-4f)
        assertEquals(y0, out[1], 1e-4f)
        var moved = false
        for (k in 1..8) {
            gazeOffset(0.5f + k * 1.9f, out)
            assertTrue(out[0] in -1f..1f && out[1] in -1f..1f)
            if (kotlin.math.abs(out[0] - x0) > 0.02f || kotlin.math.abs(out[1] - y0) > 0.02f) moved = true
        }
        assertTrue("gaze should reach other saccade targets", moved)
    }

    @Test
    fun `mouth opens with voice level when speaking and stays closed otherwise`() {
        assertEquals(0f, mouthOpening(false, 0.8f, 0.3f), 1e-5f)
        val quiet = mouthOpening(true, 0.1f, 1.2f)
        val loud = mouthOpening(true, 0.9f, 1.2f)
        assertTrue(loud > quiet)
        assertTrue(loud <= 1f)
        assertTrue(quiet >= 0f)
        var lo = 1f
        var hi = 0f
        for (i in 0..40) {
            val v = mouthOpening(true, 0.6f, i * 0.05f)
            lo = kotlin.math.min(lo, v)
            hi = kotlin.math.max(hi, v)
            assertTrue(v in 0f..1f)
        }
        assertTrue("mouth should flutter slightly", hi - lo > 0.02f)
    }

    @Test
    fun `confetti sparkles spread outward and fade out`() {
        val out = FloatArray(4)
        val out2 = FloatArray(4)
        confettiParticle(3, 0.1f, out)
        val early = sqrt(out[0] * out[0] + out[1] * out[1])
        val earlyAlpha = out[3]
        confettiParticle(3, 0.6f, out)
        val late = sqrt(out[0] * out[0] + out[1] * out[1])
        val lateAlpha = out[3]
        assertTrue("sparkles move outward: $early -> $late", late > early)
        assertTrue(lateAlpha < earlyAlpha)
        confettiParticle(3, 0.6f, out2)
        assertEquals(out[0], out2[0], 1e-6f)
        assertTrue(out[2] > 0f)
        confettiParticle(3, 1f, out)
        assertEquals(0f, out[3], 1e-6f)
        confettiParticle(3, 1.5f, out)
        assertEquals(0f, out[3], 1e-6f)
        assertFalse(out[3].isNaN())
    }
}
