package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Test

class PcmJitterBufferTest {
    private fun frame(start: Int, size: Int = 4800): ShortArray = ShortArray(size) { (start + it).toShort() }

    @Test
    fun `partial polls reproduce the stream exactly once`() {
        val buffer = PcmJitterBuffer(startFrames = 1)
        buffer.offer(frame(0))
        buffer.offer(frame(4800))

        val out = ShortArray(2000)
        val heard = ArrayList<Short>()
        while (true) {
            val n = buffer.poll(out, waitMs = 0L)
            if (n == 0) break
            heard += out.take(n)
        }

        assertEquals((0 until 9600).map { it.toShort() }, heard)
        assertEquals(0, buffer.backlogSamples())
    }

    @Test
    fun `playback waits for the start frames and drops the oldest audio beyond the backlog`() {
        val buffer = PcmJitterBuffer(maxBacklogSamples = 6000, startFrames = 2)
        buffer.offer(frame(0, 2400))
        assertEquals(0, buffer.poll(ShortArray(2400), waitMs = 0L))

        buffer.offer(frame(2400, 2400))
        buffer.offer(frame(4800, 2400))
        assertEquals(6000, buffer.backlogSamples())

        val out = ShortArray(6000)
        val n = buffer.poll(out, waitMs = 0L)
        // 7200 offered samples with a 6000 backlog: the first 1200 samples are gone.
        assertEquals((1200 until 7200).map { it.toShort() }, out.take(n))
    }
}
