package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class EnergyGateTest {
    // 1 sample per ms so a 20 ms frame is 20 samples; pre-roll 300 ms = 15 frames, hang 800 ms = 40 frames.
    private fun gate(): EnergyGate = EnergyGate(
        sampleRate = 1000,
        frameMs = 20,
        preRollMs = 300,
        hangTimeMs = 800,
        thresholdRatio = 3f,
        minThreshold = 0.004f,
        floorInitial = 0.002f,
    )

    private fun frame(amplitude: Float): ShortArray =
        ShortArray(20) { (amplitude * 32767f).toInt().toShort() }

    private fun tagged(v: Int): ShortArray = ShortArray(20) { v.toShort() }

    @Test
    fun silenceProducesNoOutput() {
        val g = gate()
        for (i in 0 until 50) {
            assertTrue(g.process(ShortArray(20)).isEmpty())
        }
        assertFalse(g.isOpen)
    }

    @Test
    fun triggerEmitsPreRollThenVoicedFrame() {
        val g = gate()
        val history = (0 until 15).map { tagged(it) }
        for (f in history) assertTrue(g.process(f).isEmpty())

        val voiced = frame(0.5f)
        val out = g.process(voiced)
        assertEquals(16, out.size)
        for (i in 0 until 15) assertTrue(history[i].contentEquals(out[i]))
        assertTrue(voiced.contentEquals(out[15]))
        assertTrue(g.isOpen)
    }

    @Test
    fun preRollKeepsOnlyTheLast300Ms() {
        val g = gate()
        for (i in 0 until 20) assertTrue(g.process(tagged(i)).isEmpty())
        val out = g.process(frame(0.5f))
        assertEquals(16, out.size)
        // frames 0..4 fell out of the 15-frame pre-roll
        assertTrue(tagged(5).contentEquals(out[0]))
        assertTrue(tagged(19).contentEquals(out[14]))
    }

    @Test
    fun hangTimeStreams800MsAfterSpeechStopsThenCloses() {
        val g = gate()
        val trigger = g.process(frame(0.5f))
        assertEquals(1, trigger.size) // no history yet -> just the voiced frame
        assertTrue(g.isOpen)

        var silentFramesEmitted = 0
        for (i in 0 until 40) {
            val out = g.process(ShortArray(20))
            assertEquals("silent frame $i", 1, out.size)
            silentFramesEmitted++
            assertTrue(g.isOpen)
        }
        assertEquals(40, silentFramesEmitted)
        val after = g.process(ShortArray(20))
        assertTrue(after.isEmpty())
        assertFalse(g.isOpen)
    }

    @Test
    fun voicedFrameResetsHangCounter() {
        val g = gate()
        g.process(frame(0.5f))
        for (i in 0 until 30) assertEquals(1, g.process(ShortArray(20)).size)
        // speech resumes during hang time
        assertEquals(1, g.process(frame(0.5f)).size)
        assertTrue(g.isOpen)
        for (i in 0 until 40) assertEquals(1, g.process(ShortArray(20)).size)
        assertEquals(0, g.process(ShortArray(20)).size)
        assertFalse(g.isOpen)
    }

    @Test
    fun thresholdAdaptsRelativeToNoiseFloor() {
        val g = gate()
        // quiet background noise below the initial threshold slowly raises the floor
        val noise = frame(0.003f)
        for (i in 0 until 300) assertTrue(g.process(noise).isEmpty())
        assertEquals(0.003f, g.noiseFloorLevel, 0.0006f)
        assertFalse(g.isOpen)

        // 0.006 amplitude is above the initial static threshold (0.004) but below floor*3 (~0.009)
        for (i in 0 until 10) assertTrue(g.process(frame(0.006f)).isEmpty())
        assertFalse(g.isOpen)

        // 0.02 amplitude clearly exceeds floor*3 -> opens
        val out = g.process(frame(0.02f))
        assertTrue(g.isOpen)
        assertEquals(16, out.size)
    }

    @Test
    fun steadyNoiseBecomesItsOwnFloorAndStopsStreaming() {
        val g = gate()
        val hum = frame(0.08f)
        val streamed = (0 until 200).count { g.process(hum).isNotEmpty() }
        assertFalse("steady noise is silenced once it is the floor", g.isOpen)
        assertTrue("but not before the two-second window knows about it", streamed >= 100)
        assertTrue(streamed < 150)
        assertEquals(0.08f, g.noiseFloorLevel, 0.01f)
        assertTrue("a voice well above the hum is still heard", g.process(frame(0.5f)).isNotEmpty())
        assertTrue(g.isOpen)
    }

    @Test
    fun handlesArbitraryReadSizes() {
        val g = EnergyGate(
            sampleRate = 1000,
            frameMs = 20,
            preRollMs = 0,
            hangTimeMs = 0,
            minThreshold = 0.004f,
            floorInitial = 0.002f,
        )
        val voiced = frame(0.5f)
        val firstChunk = voiced.copyOfRange(0, 7)
        val secondChunk = voiced.copyOfRange(7, 20)
        assertTrue(g.process(firstChunk).isEmpty())
        assertFalse(g.isOpen)
        val out = g.process(secondChunk)
        assertEquals(1, out.size)
        assertTrue(voiced.contentEquals(out[0]))
        assertTrue(g.isOpen)

        // hangTime 0 -> the very next silent frame closes without being emitted
        assertTrue(g.process(ShortArray(20)).isEmpty())
        assertFalse(g.isOpen)
    }

    @Test
    fun resetClosesAndClearsPreRoll() {
        val g = gate()
        g.process(frame(0.5f))
        assertTrue(g.isOpen)
        g.reset()
        assertFalse(g.isOpen)
        assertEquals(0.002f, g.noiseFloorLevel, 0f)
        // no stale pre-roll: next trigger returns only the voiced frame
        val voiced = frame(0.5f)
        val out = g.process(voiced)
        assertEquals(1, out.size)
        assertTrue(voiced.contentEquals(out[0]))
    }

    @Test
    fun aGateThatOnlyDecidesOpensAndClosesLikeOneThatKeepsTheSound() {
        val keeps = EnergyGate(sampleRate = 1000)
        val decides = EnergyGate(sampleRate = 1000, retainAudio = false)
        val readSizes = intArrayOf(7, 20, 33, 1, 47)
        val emitted = ArrayList<Short>()
        val states = ArrayList<Boolean>()
        var reads = 0

        fun feed(stream: ShortArray) {
            var pos = 0
            while (pos < stream.size) {
                val n = minOf(readSizes[reads++ % readSizes.size], stream.size - pos)
                for (f in keeps.process(stream, pos, n)) emitted.addAll(f.asList())
                assertTrue(decides.process(stream, pos, n).isEmpty())
                pos += n
                assertEquals("open after read $reads", keeps.isOpen, decides.isOpen)
                assertEquals("floor after read $reads", keeps.noiseFloorLevel, decides.noiseFloorLevel, 0f)
                if (states.lastOrNull() != keeps.isOpen) states.add(keeps.isOpen)
            }
        }

        // Frames 30-39 and 100-104 of 165 are loud; no two neighbouring frames hold the same samples.
        val talk = ShortArray(165 * 20) { i ->
            val loud = i / 20 in 30..39 || i / 20 in 100..104
            ((if (loud) 16_000 else 0) + i % 97).toShort()
        }
        feed(talk)
        assertEquals(listOf(false, true, false, true, false), states)
        // each time 15 frames of pre-roll, the loud frames and 40 frames of hang time
        assertEquals(talk.slice(15 * 20 until 80 * 20) + talk.slice(85 * 20 until 145 * 20), emitted.toList())

        fun hum(amplitude: Float, frames: Int) = ShortArray(frames * 20) { (amplitude * 32767f).toInt().toShort() }
        feed(hum(0.003f, 100))
        keeps.scale(4f)
        decides.scale(4f)
        feed(hum(0.012f, 10))
        assertFalse("the floor followed the louder hum", decides.isOpen)
        feed(hum(0.5f, 1))
        assertTrue(decides.isOpen)

        feed(ShortArray(7)) // reset in the middle of a frame
        keeps.reset()
        decides.reset()
        assertFalse(decides.isOpen)
        feed(hum(0.5f, 1))
        assertTrue(decides.isOpen)
    }
}
