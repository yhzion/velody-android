package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class CallModeTest {
    /** The phone's audio manager, counted. */
    private class Phone : CallMode.Port {
        var on = false
        var modes = 0 // how often the call audio mode was set
        var routes = 0
        var left = 0
        var suspended = 0

        override fun enter() {
            on = true
            modes++
            routes++
        }

        override fun reroute() {
            routes++
        }

        override fun leave() {
            on = false
            left++
        }

        override fun suspend() {
            on = false
            suspended++
        }
    }

    @Test
    fun `the call audio mode is set once per conversation, however much Velody speaks and listens`() {
        val phone = Phone()
        val call = CallMode(phone)
        call.enter() // the conversation opens
        repeat(50) {
            call.enter() // Velody starts to speak
            call.outputChanged().let { } // nothing below: the route is asked for only by this
        }
        assertTrue(call.on)
        assertTrue(phone.on)
        assertEquals(1, phone.modes)
        assertEquals(51, phone.routes)
        call.leave() // the conversation ends
        call.leave()
        assertFalse(call.on)
        assertEquals(1, phone.left)
    }

    @Test
    fun `the route changes only when an output device changes, and only while the conversation is open`() {
        val phone = Phone()
        val call = CallMode(phone)
        call.outputChanged() // a headset is plugged in while idle: no conversation, nothing to route
        assertEquals(0, phone.routes)
        call.enter()
        assertEquals(1, phone.routes)
        call.outputChanged() // the headset goes
        call.outputChanged() // the boss picks the speaker
        assertEquals(3, phone.routes)
        assertEquals(1, phone.modes)
        call.leave()
        call.outputChanged()
        assertEquals(3, phone.routes)
    }

    @Test
    fun `a phone call suspends the call mode without leaving it, and it comes back without entering twice`() {
        val phone = Phone()
        val call = CallMode(phone)
        call.suspend()
        assertEquals(0, phone.suspended)
        call.enter()
        call.suspend() // a phone call takes the audio mode
        call.suspend()
        call.leave() // the conversation ends during the call: nothing is put back over the call's own mode
        assertEquals(1, phone.suspended)
        assertEquals(1, phone.modes)
        assertEquals(0, phone.left)
        call.enter() // a new conversation after the call
        assertEquals(2, phone.modes)
    }
}
