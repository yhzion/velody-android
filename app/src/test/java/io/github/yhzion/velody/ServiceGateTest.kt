package io.github.yhzion.velody

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ServiceGateTest {
    @Test
    fun `a swipe follows a notice update but not a new recording`() {
        val gate = ServiceGate()
        val first = gate.open(listening = true)
        val song = gate.open(listening = true)
        assertTrue(gate.sameRecording(first))
        gate.open(listening = false)
        val resumed = gate.open(listening = true)
        assertFalse(gate.sameRecording(song))
        assertTrue(gate.sameRecording(resumed))
        gate.close()
        gate.open(listening = true)
        assertFalse(gate.sameRecording(resumed))
    }

    @Test
    fun `a service called off while it is still starting is never stopped from outside`() {
        val gate = ServiceGate()
        val delayed = gate.open()
        assertFalse("two quick taps", gate.close())
        assertFalse("it leaves by itself", gate.enter(delayed))

        val started = gate.open()
        assertTrue(gate.enter(started))
        assertTrue("once it is there it can be stopped", gate.close())

        val cancelled = gate.open()
        assertFalse("the next one is starting again", gate.close())
        val fresh = gate.open()
        assertFalse("the previous request cannot take this one's place", gate.enter(cancelled))
        assertTrue(gate.enter(fresh))
        assertFalse("a stale start cannot unseat the new one", gate.enter(cancelled))
        assertTrue(gate.close())
    }

    @Test
    fun `refresh tickets expire when superseded or stopped`() {
        val gate = ServiceGate()
        val first = gate.open()
        assertNull(gate.active())
        assertTrue(gate.enter(first))
        assertEquals(first, gate.active())

        val latest = gate.open()
        assertEquals(latest, gate.active())
        assertTrue(gate.enter(latest))
        assertTrue(gate.close())
        assertNull(gate.active())
    }
}
