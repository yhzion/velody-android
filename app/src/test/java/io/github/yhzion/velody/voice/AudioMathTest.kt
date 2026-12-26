package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.sqrt
import kotlin.random.Random

class AudioMathTest {
    @Test
    fun pcm16FloatConversion() {
        assertEquals(-1f, AudioMath.pcm16ToFloat(Short.MIN_VALUE), 0f)
        assertEquals(0f, AudioMath.pcm16ToFloat(0), 0f)
        assertEquals(0.5f, AudioMath.pcm16ToFloat(16384), 0f)
        assertEquals(32767, AudioMath.floatToPcm16(2f).toInt())
        assertEquals(-32767, AudioMath.floatToPcm16(-2f).toInt())
        assertEquals(0, AudioMath.floatToPcm16(0f).toInt())
        assertEquals(16384, AudioMath.floatToPcm16(0.5f).toInt())
    }

    @Test
    fun rmsAndDbLevel() {
        assertEquals(0f, AudioMath.rms(ShortArray(100)), 0f)
        val half = ShortArray(100) { 16384 }
        assertEquals(0.5f, AudioMath.rms(half), 1e-4f)
        assertEquals(0.5f, AudioMath.rms(AudioMath.pcm16ToFloats(half)), 1e-4f)
        assertEquals(0f, AudioMath.rms(FloatArray(0)), 0f)

        assertEquals(0f, AudioMath.dbLevel(0f), 0f)
        assertEquals(0f, AudioMath.dbLevel(1e-3f), 0.02f)
        assertEquals(1f, AudioMath.dbLevel(0.31622776f), 0.01f) // -10 dB
        assertEquals(0.5f, AudioMath.dbLevel(Math.pow(10.0, -35.0 / 20.0).toFloat()), 0.01f) // -35 dB
        assertEquals(1f, AudioMath.dbLevel(1f), 0f) // clamped above -10 dB
        assertEquals(0f, AudioMath.dbLevel(-1f), 0f)

        val tone = ShortArray(240) { 16384 }
        assertEquals(AudioMath.dbLevel(0.5f), AudioMath.level(tone), 1e-4f)
    }

    /** The floating-point sum that the integer sum in [AudioMath.rms] must reproduce bit for bit. */
    private fun scalarRms(samples: ShortArray, offset: Int, count: Int): Float {
        if (count <= 0) return 0f
        var sum = 0.0
        for (i in 0 until count) {
            val v = samples[offset + i] / 32768.0
            sum += v * v
        }
        return sqrt(sum / count).toFloat()
    }

    private fun assertSameRmsBits(signal: String, sampleAt: (Int) -> Int) {
        for (count in intArrayOf(1, 2, 3, 480, 960, 2400, 3200)) {
            for (offset in intArrayOf(0, 1, 37)) {
                // Samples outside the span differ from the signal, so reading them changes the result.
                val samples = ShortArray(offset + count + 5) { 12345 }
                for (i in 0 until count) samples[offset + i] = sampleAt(i).toShort()
                assertEquals(
                    "$signal, offset $offset, count $count",
                    scalarRms(samples, offset, count).toRawBits(),
                    AudioMath.rms(samples, offset, count).toRawBits(),
                )
            }
        }
    }

    @Test
    fun pcm16RmsMatchesFloatingPointSumBitForBit() {
        val random = Random(20261226)
        assertSameRmsBits("silence") { 0 }
        assertSameRmsBits("one step") { i -> if (i % 2 == 0) 1 else -1 }
        assertSameRmsBits("negative full scale") { -32768 }
        assertSameRmsBits("positive full scale") { 32767 }
        assertSameRmsBits("alternating full scale") { i -> if (i % 2 == 0) -32768 else 32767 }
        assertSameRmsBits("single peak") { i -> if (i == 0) -32768 else 0 }
        assertSameRmsBits("quiet noise") { random.nextInt(-40, 41) }
        assertSameRmsBits("full range noise") { random.nextInt(-32768, 32768) }
    }

    @Test
    fun pcm16RmsHandlesEmptyAndInvalidSpans() {
        val samples = shortArrayOf(100, 200, Short.MIN_VALUE)
        assertEquals(0f, AudioMath.rms(samples, 0, 0), 0f)
        assertEquals(0f, AudioMath.rms(samples, 1, -1), 0f)
        assertEquals(0f, AudioMath.rms(samples, samples.size), 0f)
        assertEquals(0f, AudioMath.rms(samples, 99, 0), 0f)
        assertEquals(1f, AudioMath.rms(samples, 2), 0f)
        assertThrows(IndexOutOfBoundsException::class.java) { AudioMath.rms(samples, 1, 3) }
        assertThrows(IndexOutOfBoundsException::class.java) { AudioMath.rms(samples, -1, 2) }
        assertThrows(IndexOutOfBoundsException::class.java) { AudioMath.rms(samples, Int.MAX_VALUE, 2) }
    }

    @Test
    fun pcm16LittleEndianBytes() {
        val samples = shortArrayOf(1, -1, 0x0102, Short.MIN_VALUE, 32767)
        val bytes = AudioMath.shortBytes(samples)
        assertEquals(samples.size * 2, bytes.size)
        assertEquals(1.toByte(), bytes[0])
        assertEquals(0.toByte(), bytes[1])
        assertEquals((-1).toByte(), bytes[2])
        assertEquals((-1).toByte(), bytes[3])
        assertEquals(2.toByte(), bytes[4])
        assertEquals(1.toByte(), bytes[5])
        assertEquals(0.toByte(), bytes[6])
        assertEquals((-128).toByte(), bytes[7])
        assertTrue(samples.contentEquals(AudioMath.bytesToShorts(bytes)))
        // odd trailing byte is ignored
        assertTrue(shortArrayOf(1).contentEquals(AudioMath.bytesToShorts(byteArrayOf(1, 0, 9))))
    }

    @Test
    fun levelSmootherAttacksFastAndReleasesSlow() {
        val s = AudioMath.LevelSmoother(attack = 0.5f, release = 0.08f)
        assertEquals(0f, s.value, 0f)
        assertEquals(0.25f, s.next(0.5f), 1e-6f) // attack moves half way
        assertEquals(0.25f + (0.5f - 0.25f) * 0.5f, s.next(0.5f), 1e-6f)
        val before = s.value
        val after = s.next(0f)
        assertEquals(before * (1f - 0.08f), after, 1e-6f) // release moves only 8%
        assertTrue((after - before) < (0.25f - 0f))

        val instant = AudioMath.LevelSmoother(attack = 1f, release = 1f)
        assertEquals(1f, instant.next(5f), 0f)
        s.reset()
        assertEquals(0f, s.value, 0f)
        assertEquals(0f, s.next(-1f), 0f)
    }

    @Test
    fun waveformHistoryKeepsLast32BinsChronologically() {
        val w = AudioMath.WaveformHistory()
        assertEquals(32, w.snapshot().size)
        assertTrue(w.snapshot().all { it == 0f })

        w.push(0.4f)
        val one = w.snapshot()
        assertEquals(0.4f, one[31], 0f)
        assertEquals(0f, one[30], 0f)

        for (i in 0 until 32) w.push(i / 31f)
        val full = w.snapshot()
        assertEquals(32, full.size)
        for (i in 0 until 32) assertEquals(i / 31f, full[i], 1e-6f)

        w.push(0.75f)
        val shifted = w.snapshot()
        assertEquals(full[1], shifted[0], 0f)
        assertEquals(full[31], shifted[30], 0f)
        assertEquals(0.75f, shifted[31], 0f)

        w.push(9f)
        assertEquals(1f, w.snapshot()[31], 0f)
        w.push(-3f)
        assertEquals(0f, w.snapshot()[31], 0f)

        w.reset()
        assertTrue(w.snapshot().all { it == 0f })
    }

    @Test
    fun chunkerSlicesArbitraryReadsInto3200SampleChunks() {
        val emitted = ArrayList<ShortArray>()
        val chunker = AudioMath.Chunker()
        val src = ShortArray(7000) { (it % 30000).toShort() }
        chunker.push(src, 0, 1000) { emitted.add(it) }
        chunker.push(src, 1000, 1000) { emitted.add(it) }
        assertTrue(emitted.isEmpty())
        assertEquals(2000, chunker.buffered)
        chunker.push(src, 2000, 1500) { emitted.add(it) }
        assertEquals(1, emitted.size)
        assertEquals(3200, emitted[0].size)
        assertEquals(300, chunker.buffered)
        for (i in 0 until 3200) assertEquals(src[i], emitted[0][i])

        chunker.push(src, 3500, 3000) { emitted.add(it) }
        assertEquals(2, emitted.size)
        assertEquals(3200, emitted[1].size)
        assertEquals(100, chunker.buffered)
        for (i in 0 until 3200) assertEquals(src[3200 + i], emitted[1][i])

        chunker.push(src, 6500, 500) { emitted.add(it) }
        assertEquals(2, emitted.size)
        assertEquals(600, chunker.buffered)
        chunker.flush { emitted.add(it) }
        assertEquals(3, emitted.size)
        assertEquals(600, emitted[2].size)
        assertEquals(0, chunker.buffered)
        for (i in 0 until 600) assertEquals(src[6400 + i], emitted[2][i])

        val big = ShortArray(7000) { (it + 1000).toShort() }
        emitted.clear()
        chunker.push(big) { emitted.add(it) }
        assertEquals(2, emitted.size)
        assertEquals(3200, emitted[0].size)
        assertEquals(3200, emitted[1].size)
        assertEquals(600, chunker.buffered)
        assertEquals(big[6399], emitted[1][3199])
    }

    @Test
    fun jitterBufferStartsAfterTwoFramesAndDropsOldestBacklog() {
        val jb = PcmJitterBuffer(maxBacklogSamples = 1000, startFrames = 2)
        val frameA = ShortArray(400) { 1 }
        val frameB = ShortArray(400) { 2 }
        val frameC = ShortArray(400) { 3 }

        jb.offer(frameA)
        val out = ShortArray(400)
        assertEquals(0, jb.poll(out, waitMs = 0))
        assertFalse(jb.isStarted())

        jb.offer(frameB)
        assertTrue(jb.isStarted())
        assertEquals(400, jb.poll(out, waitMs = 0))
        assertEquals(1, out[0].toInt())
        assertEquals(400, jb.poll(out, waitMs = 0))
        assertEquals(2, out[0].toInt())

        // drains to empty -> resets prebuffer state
        assertEquals(0, jb.poll(out, waitMs = 0))
        assertFalse(jb.isStarted())

        // 3 * 400 = 1200 > 1000 backlog -> oldest 200 samples dropped
        jb.offer(frameA)
        jb.offer(frameB)
        jb.offer(frameC)
        assertEquals(1000, jb.backlogSamples())
        val got = ShortArray(1000)
        val n = jb.poll(got, waitMs = 0)
        assertEquals(1000, n)
        assertEquals(1, got[0].toInt())
        assertEquals(1, got[199].toInt())
        assertEquals(2, got[200].toInt())
        assertEquals(2, got[599].toInt())
        assertEquals(3, got[600].toInt())
        assertEquals(3, got[999].toInt())
    }

    @Test
    fun jitterBufferWaitsForTwoFramesAfterUnderrunAndClears() {
        val jb = PcmJitterBuffer(maxBacklogSamples = 1000, startFrames = 2)
        val out = ShortArray(1000)
        jb.offer(ShortArray(300) { 5 })
        assertEquals(0, jb.poll(out, waitMs = 0))
        jb.offer(ShortArray(300) { 6 })
        assertEquals(600, jb.poll(out, waitMs = 0))
        assertEquals(0, jb.poll(out, waitMs = 0))
        jb.offer(ShortArray(300) { 7 })
        assertEquals(0, jb.poll(out, waitMs = 0)) // needs 2 frames again
        jb.clear()
        jb.offer(ShortArray(300) { 8 })
        jb.offer(ShortArray(300) { 9 })
        assertEquals(600, jb.backlogSamples())
        assertEquals(600, jb.poll(out, waitMs = 0))
        assertEquals(8, out[0].toInt())
    }

    @Test
    fun mediaUrlResolution() {
        assertEquals("http://h:8121/media/1", resolveMediaUrl("/media/1", "http://h:8121"))
        assertEquals("http://h:8121/media/1", resolveMediaUrl("media/1", "http://h:8121/"))
        assertEquals("https://cdn.example/a.mp3", resolveMediaUrl("https://cdn.example/a.mp3", "http://h:8121"))
        assertEquals(null, resolveMediaUrl(null, "http://h:8121"))
        assertEquals(null, resolveMediaUrl("  ", "http://h:8121"))
    }

    @Test
    fun voiceEndpointUrlAndBackoff() {
        assertEquals(
            "ws://100.97.34.29:8121/v1/voice?token=abc",
            VoiceEndpoint.buildUrl("100.97.34.29", "abc"),
        )
        val withHttp = VoiceEndpoint.buildUrl("http://100.97.34.29:8121/", "t")
        assertEquals("ws://100.97.34.29:8121/v1/voice?token=t", withHttp)
        val explicitPort = VoiceEndpoint.buildUrl("10.0.0.2:9000", "t")
        assertEquals("ws://10.0.0.2:9000/v1/voice?token=t", explicitPort)
        val encoded = VoiceEndpoint.buildUrl("host", "a b/c")
        assertTrue(encoded != null && (encoded.contains("token=a%20b%2Fc") || encoded.contains("token=a+b%2Fc")))

        assertEquals("http://100.97.34.29:8121", VoiceEndpoint.httpBase("100.97.34.29"))
        assertEquals(1000L, VoiceEndpoint.backoffMs(0))
        assertEquals(2000L, VoiceEndpoint.backoffMs(1))
        assertEquals(5000L, VoiceEndpoint.backoffMs(2))
        assertEquals(10000L, VoiceEndpoint.backoffMs(3))
        assertEquals(10000L, VoiceEndpoint.backoffMs(12))
    }

}
