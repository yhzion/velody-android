package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Future
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit.SECONDS
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread

class PcmJitterBufferTest {
    private fun frame(start: Int, size: Int = 4800): ShortArray = ShortArray(size) { (start + it).toShort() }

    private fun pcm(range: IntRange): List<Short> = range.map { it.toShort() }

    /** Everything that is ready now. */
    private fun PcmJitterBuffer.drain(): List<Short> {
        val out = ShortArray(64)
        return out.take(poll(out, waitMs = 0L))
    }

    /** Runs [check] while `take` is under way on its own thread, and ends that thread whatever [check] finds. */
    private fun <R> whileTaking(buffer: PcmJitterBuffer, out: ShortArray, active: () -> Boolean, check: (Future<Int>) -> R): R {
        val over = AtomicBoolean(false)
        val taken = FutureTask<Int> { buffer.take(out) { !over.get() && active() } }
        val taker = thread(isDaemon = true) { taken.run() }
        try {
            return check(taken)
        } finally {
            over.set(true)
            buffer.wake()
            taker.join(SECONDS.toMillis(WAIT_S))
        }
    }

    private fun takeNow(buffer: PcmJitterBuffer, active: Boolean): List<Short> {
        val out = ShortArray(64)
        return out.take(whileTaking(buffer, out, { active }) { it.get(WAIT_S, SECONDS) })
    }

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

    @Test
    fun `overflow keeps trimming a partly heard frame where it was left`() {
        val buffer = PcmJitterBuffer(maxBacklogSamples = 10, startFrames = 2)
        buffer.offer(frame(0, 6))
        buffer.offer(frame(6, 4))
        assertEquals(2, buffer.poll(ShortArray(2), waitMs = 0L))

        buffer.offer(frame(10, 3)) // one too many: 2 goes
        assertEquals(10, buffer.backlogSamples())
        buffer.offer(frame(13, 2)) // two too many: 3 and 4 go, out of the same frame
        assertEquals(10, buffer.backlogSamples())

        assertEquals(pcm(5..14), buffer.drain())
        assertEquals(0, buffer.backlogSamples())
    }

    @Test
    fun `overflow that uses up a partly heard frame starts the next one at its first sample`() {
        val buffer = PcmJitterBuffer(maxBacklogSamples = 10, startFrames = 2)
        buffer.offer(frame(0, 4))
        buffer.offer(frame(4, 4))
        assertEquals(1, buffer.poll(ShortArray(1), waitMs = 0L))

        buffer.offer(frame(8, 6)) // three too many: exactly what was left of the first frame

        assertEquals(10, buffer.backlogSamples())
        assertEquals(pcm(4..13), buffer.drain())
    }

    @Test
    fun `overflow goes on from a partly heard frame into the next`() {
        val buffer = PcmJitterBuffer(maxBacklogSamples = 10, startFrames = 2)
        buffer.offer(frame(0, 4))
        buffer.offer(frame(4, 4))
        assertEquals(3, buffer.poll(ShortArray(3), waitMs = 0L))

        buffer.offer(frame(8, 7)) // two too many: 3, the rest of the first frame, and 4 of the second

        assertEquals(10, buffer.backlogSamples())
        assertEquals(pcm(5..14), buffer.drain())
    }

    @Test
    fun `a frame longer than the backlog replaces a partly heard queue and keeps its own end`() {
        val buffer = PcmJitterBuffer(maxBacklogSamples = 10, startFrames = 2)
        buffer.offer(frame(0, 4))
        buffer.offer(frame(4, 4))
        assertEquals(3, buffer.poll(ShortArray(3), waitMs = 0L))

        buffer.offer(frame(8, 12))

        assertEquals(10, buffer.backlogSamples())
        assertEquals(pcm(10..19), buffer.drain())
    }

    @Test
    fun `clearing a partly heard frame leaves nothing behind for the next sound`() {
        val buffer = PcmJitterBuffer(startFrames = 2)
        buffer.offer(frame(0, 4))
        buffer.offer(frame(4, 4))
        assertEquals(3, buffer.poll(ShortArray(3), waitMs = 0L))

        buffer.clear()
        assertEquals(0, buffer.backlogSamples())
        assertFalse(buffer.isStarted())

        buffer.offer(frame(20, 4))
        assertEquals(emptyList<Short>(), buffer.drain()) // two frames are needed again
        buffer.offer(frame(24, 4))
        assertEquals(pcm(20..27), buffer.drain())
    }

    @Test
    fun `take waits through the first frame and returns both once the second is there`() {
        val buffer = PcmJitterBuffer(startFrames = 2)
        val lookedAtNone = CountDownLatch(1)
        val lookedAtOne = CountDownLatch(1)
        val active = {
            when (buffer.backlogSamples()) {
                0 -> lookedAtNone.countDown()
                4 -> lookedAtOne.countDown()
            }
            true
        }
        val out = ShortArray(64)

        whileTaking(buffer, out, active) { taken ->
            assertTrue(lookedAtNone.await(WAIT_S, SECONDS))
            buffer.offer(frame(0, 4))
            buffer.wake() // even woken, it has to go back to waiting
            assertTrue(lookedAtOne.await(WAIT_S, SECONDS))

            buffer.offer(frame(4, 4))
            assertEquals(8, taken.get(WAIT_S, SECONDS))
        }

        assertEquals(pcm(0..7), out.take(8))
        assertEquals(0, buffer.backlogSamples())
    }

    @Test
    fun `a stop between the look at active and the wait still ends take`() {
        val buffer = PcmJitterBuffer(startFrames = 2)
        buffer.offer(frame(0, 4))
        val running = AtomicBoolean(true)
        val stopper = Thread { buffer.wake() }.apply { isDaemon = true }
        val active = {
            val seen = running.getAndSet(false)
            if (seen) {
                // The stop comes right after the look. Its wake must be held up by the lock until take really waits;
                // if it gets through before that, it is lost and take never returns.
                stopper.start()
                val deadline = System.nanoTime() + SECONDS.toNanos(WAIT_S)
                while (stopper.state != Thread.State.WAITING && stopper.state != Thread.State.TERMINATED &&
                    System.nanoTime() < deadline
                ) {
                    Thread.yield()
                }
            }
            seen
        }

        whileTaking(buffer, ShortArray(64), active) { taken ->
            assertEquals(0, taken.get(WAIT_S, SECONDS))
        }
        stopper.join(SECONDS.toMillis(WAIT_S))
        assertFalse(stopper.isAlive)

        // The frame that was waiting still counts for the next session.
        buffer.offer(frame(4, 4))
        assertEquals(pcm(0..7), takeNow(buffer, active = true))
    }

    @Test
    fun `take after a stop leaves a queue that is ready to play for the next session`() {
        val buffer = PcmJitterBuffer(startFrames = 2)
        buffer.offer(frame(0, 4))
        buffer.offer(frame(4, 4))

        assertEquals(emptyList<Short>(), takeNow(buffer, active = false))
        assertEquals(8, buffer.backlogSamples())
        assertTrue(buffer.isStarted())

        assertEquals(pcm(0..7), takeNow(buffer, active = true))
    }

    @Test
    fun aPrivateTailCannotWaitForTheNextCastOrFinishWhileItsLastWriteIsInFlight() {
        val buffer = PcmJitterBuffer()
        buffer.offer(frame(1, 8))
        assertFalse(buffer.isStarted())
        assertFalse(buffer.drained())
        assertEquals(pcm(1..8), takeNow(buffer, true))
        assertFalse(buffer.drained())
        buffer.written()
        assertTrue(buffer.drained())
        buffer.offer(frame(91, 2))
        assertFalse(buffer.isStarted())
        buffer.offer(frame(93, 2))
        assertEquals(pcm(91..94), buffer.drain())
    }

    private companion object {
        /** Far more than any step needs; only a broken buffer waits this long. */
        const val WAIT_S = 5L
    }
}
