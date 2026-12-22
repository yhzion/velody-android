package io.github.yhzion.velody

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ServiceGateTest {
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
    }
}
