package io.github.yhzion.velody.voice

import kotlin.math.PI
import kotlin.math.sin
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class UplinkTest {
    private val block = AudioMath.SAMPLE_RATE / 10

    /** What the gateway got of each pushed 100 ms. */
    private class Sent {
        val samples = ArrayList<Short>()

        fun loud(from: Int = 0): Boolean = samples.drop(from).any { it.toInt() != 0 }
    }

    private fun tone(rms: Double): ShortArray =
        ShortArray(block) { (sin(2 * PI * 440 * it / AudioMath.SAMPLE_RATE) * rms * 1.414 * 32767).toInt().toShort() }

    /** [seconds] of music at [music] loudness as the microphone hears it, with his voice at [voice]. */
    private fun Uplink.hear(seconds: Double, music: Float, voice: Double = 0.0, hers: Boolean = false, at: Double = 0.02): Sent {
        val sent = Sent()
        repeat((seconds * 10).toInt()) {
            push(tone(at * music + voice), block, music, hers) { s, n -> for (i in 0 until n) sent.samples.add(s[i]) }
        }
        return sent
    }

    @Test
    fun `steady music from a loudspeaker does not reach the gateway but his words over it do`() {
        val uplink = Uplink(open = true)
        uplink.hear(2.0, 1f)
        assertFalse("the music alone", uplink.hear(2.0, 1f).loud())
        assertFalse(uplink.speaking)
        assertTrue("his voice over it", uplink.hear(1.0, 1f, voice = 0.1).loud())
        assertTrue(uplink.speaking)
        val after = uplink.hear(2.0, 1f)
        assertFalse("and then the quiet that ends his sentence", after.loud(from = block * 4))
        assertFalse(uplink.speaking)
    }

    @Test
    fun `music that Velody makes louder again is not taken for his voice`() {
        val uplink = Uplink(open = true)
        uplink.hear(3.0, 0.15f)
        assertFalse(uplink.hear(2.0, 1f).loud())
        assertFalse(uplink.speaking)
    }

    @Test
    fun `as much sound leaves as came in, whatever the gate does`() {
        val uplink = Uplink(open = true)
        val sent = listOf(uplink.hear(2.0, 1f), uplink.hear(1.0, 1f, voice = 0.1), uplink.hear(2.0, 1f), uplink.hear(1.0, 1f, 0.1, hers = true), uplink.hear(1.0, 0f))
        assertEquals(7 * AudioMath.SAMPLE_RATE, sent.sumOf { it.samples.size })
    }

    @Test
    fun `her voice from the loudspeaker is silence for the gateway, with music and without`() {
        val uplink = Uplink(open = true)
        assertFalse(uplink.hear(1.0, 0f, voice = 0.1, hers = true).loud())
        assertTrue("he is heard as he is once she is quiet", uplink.hear(0.1, 0f, voice = 0.1).loud())
        uplink.hear(2.0, 1f)
        assertFalse(uplink.hear(1.0, 1f, voice = 0.1, hers = true).loud())
        assertFalse("she is not him", uplink.speaking)
    }

    @Test
    fun `with a canceller or a headset everything passes, and he still lowers the music`() {
        val uplink = Uplink(open = false)
        uplink.hear(2.0, 1f, at = 0.002)
        assertTrue(uplink.hear(1.0, 1f, at = 0.002, hers = true).loud())
        assertFalse(uplink.speaking)
        uplink.hear(0.5, 1f, voice = 0.1, at = 0.002)
        assertTrue(uplink.speaking)
    }

    @Test
    fun `where everything passes he is found speaking just as over a loudspeaker, whatever the read sizes`() {
        val loudspeaker = Uplink(open = true)
        val headset = Uplink(open = false)
        // 4 s of music, then twice 0.6 s of his voice over it and 2.5 s of music alone
        val stream = ShortArray(AudioMath.SAMPLE_RATE * 102 / 10) { i ->
            val ms = i * 1000L / AudioMath.SAMPLE_RATE
            val rms = if (ms in 4_000 until 4_600 || ms in 7_100 until 7_700) 0.12 else 0.02
            (sin(2 * PI * 440 * i / AudioMath.SAMPLE_RATE) * rms * 1.414 * 32767).toInt().toShort()
        }
        val readSizes = intArrayOf(1, 479, 700, block, 37)
        val read = ShortArray(block)
        val states = arrayListOf(false)
        var pos = 0
        var reads = 0
        while (pos < stream.size) {
            val n = minOf(readSizes[reads++ % readSizes.size], stream.size - pos)
            stream.copyInto(read, 0, pos, pos + n)
            loudspeaker.push(read, n, 1f, herVoice = false) { _, _ -> }
            var sends = 0
            assertTrue(
                headset.push(read, n, 1f, herVoice = false) { samples, count ->
                    sends++
                    assertSame("the recorded sound itself is sent", read, samples)
                    assertEquals(n, count)
                },
            )
            assertEquals("each read is sent once", 1, sends)
            pos += n
            assertEquals("speaking after read $reads", loudspeaker.speaking, headset.speaking)
            if (states.last() != headset.speaking) states.add(headset.speaking)
        }
        assertEquals(listOf(false, true, false, true, false), states)
    }

    @Test
    fun `her voice sounds from half the buffer until the Bluetooth link and the room are quiet`() {
        val hers = HerVoice(bufferMs = 400)
        assertFalse(hers.sounds(0, 100))
        hers.played(1_000)
        assertFalse("his last words before she is heard are his", hers.sounds(1_000, 1_100))
        assertTrue(hers.sounds(1_200, 1_300))
        hers.played(1_300) // a short pause in what she says changes nothing
        assertTrue(hers.sounds(1_900, 2_000))
        assertTrue(hers.sounds(2_100, 2_200))
        assertFalse(hers.sounds(2_200, 2_300))
    }
}
