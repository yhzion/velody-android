package io.github.yhzion.velody

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ServiceGateTest {
    @Test
    fun `only the current command can allow a dispatch and stopping revokes it`() {
        val gate = ServiceGate()
        gate.open()
        val old = checkNotNull(gate.request)
        assertFalse(gate.close())
        gate.open()
        val next = checkNotNull(gate.request)
        assertTrue(gate.enter(old.id))
        assertFalse(old.ready)
        assertFalse(next.ready)
        gate.failed(old.id)
        assertTrue(gate.enter(next.id))
        assertTrue(next.ready)
        assertTrue(gate.close())
        assertFalse(next.ready)
    }

    @Test
    fun `a refused update leaves an existing service stoppable but cannot give out its grant`() {
        val gate = ServiceGate()
        gate.open()
        val running = checkNotNull(gate.request)
        gate.enter()
        assertTrue(running.ready)
        val wasShown = gate.open()
        val update = checkNotNull(gate.request)
        gate.refused(wasShown)
        assertFalse(running.ready)
        assertFalse(update.ready)
        assertTrue(gate.close())
    }

    @Test
    fun `late promotion makes a timed out start stoppable but does not give permission`() {
        val gate = ServiceGate()
        gate.open()
        val start = checkNotNull(gate.request)
        start.expire()
        assertTrue(gate.enter(start.id))
        assertFalse(start.ready)
        assertTrue(gate.close())
    }

    @Test
    fun `a service called off while it is still starting is never stopped from outside`() {
        val gate = ServiceGate()
        gate.open()
        assertFalse("two quick taps", gate.close())
        assertFalse("it leaves by itself", gate.enter())

        gate.open()
        assertTrue(gate.enter())
        assertTrue("once it is there it can be stopped", gate.close())

        gate.open()
        assertFalse("the next one is starting again", gate.close())
        gate.open()
        assertTrue("wanted again before it came", gate.enter())
        assertTrue(gate.close())

        gate.open()
        assertTrue(gate.enter())
        assertTrue("it is there and gets another purpose", gate.open())
        assertFalse("that start is still on its way", gate.close())
        assertFalse(gate.enter())

        gate.open()
        assertTrue(gate.enter())
        gate.refused(gate.open())
        assertTrue("the start was not taken: it can be stopped as before", gate.close())
    }
}
