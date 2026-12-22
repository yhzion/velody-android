package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class InteractionMachineTest {
    private val tap = InteractionMachine.Event.OrbTap
    private val long = InteractionMachine.Event.OrbLongPress

    private fun connected(): InteractionMachine {
        val m = InteractionMachine()
        m.onEvent(InteractionMachine.Event.Connected)
        return m
    }

    @Test
    fun idleTapRequestsTapAndStreamsFull() {
        val m = connected()
        assertEquals(Mode.IDLE, m.mode)
        // Idle Velody keeps the microphone closed: another app can use it.
        assertEquals(CaptureMode.OFF, m.capturePolicy())
        val t = m.onEvent(tap)
        assertEquals(Mode.TAP, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
        assertEquals(Mode.TAP, m.mode)
    }

    @Test
    fun idleLongPressRequestsContinuous() {
        val m = connected()
        val t = m.onEvent(long)
        assertEquals(Mode.CONTINUOUS, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
    }

    @Test
    fun tapLongPressEscalatesToContinuous() {
        val m = connected()
        m.onEvent(tap)
        val t = m.onEvent(long)
        assertEquals(Mode.CONTINUOUS, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
    }

    @Test
    fun continuousLongPressStaysContinuousWithoutSetMode() {
        val m = connected()
        m.onEvent(long)
        val t = m.onEvent(long)
        assertEquals(Mode.CONTINUOUS, t.mode)
        assertFalse(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
    }

    @Test
    fun continuousTapRequestsTap() {
        val m = connected()
        m.onEvent(long)
        val t = m.onEvent(tap)
        assertEquals(Mode.TAP, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
        assertEquals(Mode.TAP, m.mode)
    }

    @Test
    fun tapTapCancelsToIdle() {
        val m = connected()
        m.onEvent(tap)
        val t = m.onEvent(tap)
        assertEquals(Mode.IDLE, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.OFF, t.capture)
        assertEquals(Mode.IDLE, m.mode)
    }

    @Test
    fun serverModeIsAuthoritative() {
        val m = connected()
        m.onEvent(tap)
        val toContinuous = m.onEvent(InteractionMachine.Event.ServerMode(Mode.CONTINUOUS, "wake_phrase"))
        assertEquals(Mode.CONTINUOUS, toContinuous.mode)
        assertFalse(toContinuous.sendSetMode)
        assertEquals(CaptureMode.FULL, toContinuous.capture)
        assertEquals("wake_phrase", toContinuous.reason)

        val toIdle = m.onEvent(InteractionMachine.Event.ServerMode(Mode.IDLE, "stop_phrase"))
        assertEquals(Mode.IDLE, toIdle.mode)
        assertFalse(toIdle.sendSetMode)
        assertEquals(CaptureMode.OFF, toIdle.capture)
        assertEquals(Mode.IDLE, m.mode)
    }

    @Test
    fun serverModeIdleClosesTheMicrophone() {
        val m = connected()
        m.onEvent(tap)
        val t = m.onEvent(InteractionMachine.Event.ServerMode(Mode.IDLE, "tap_idle"))
        assertEquals(Mode.IDLE, t.mode)
        assertFalse(t.sendSetMode)
        assertEquals(CaptureMode.OFF, t.capture)
    }

    @Test
    fun aLongPressFromIdleOpensTheMicrophone() {
        val m = connected()
        assertEquals(CaptureMode.OFF, m.capturePolicy())
        val long = m.onEvent(long)
        assertEquals(Mode.CONTINUOUS, long.mode)
        assertTrue(long.sendSetMode)
        assertEquals(CaptureMode.FULL, long.capture)
    }

    @Test
    fun serverModeFromIdleKeepsTheMicrophoneClosedUntilThePersonTapsTheOrb() {
        val m = connected()
        // A report or a workstation message moves the server to tap while the person did nothing on the phone.
        val report = m.onEvent(InteractionMachine.Event.ServerMode(Mode.TAP, "report"))
        assertEquals(Mode.TAP, report.mode)
        assertFalse(report.sendSetMode)
        assertEquals(CaptureMode.OFF, report.capture)
        assertFalse(m.listening)

        // The tap opens the microphone and tells the server, which is already in tap.
        val t = m.onEvent(tap)
        assertEquals(Mode.TAP, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals("orb_tap", t.reason)
        assertEquals(CaptureMode.FULL, t.capture)
        assertTrue(m.listening)

        // The server ends the mode: the microphone closes, and the next server tap keeps it closed.
        val idle = m.onEvent(InteractionMachine.Event.ServerMode(Mode.IDLE, "turn_end"))
        assertEquals(CaptureMode.OFF, idle.capture)
        assertFalse(m.listening)
        val again = m.onEvent(InteractionMachine.Event.ServerMode(Mode.TAP, "operator"))
        assertEquals(CaptureMode.OFF, again.capture)
    }

    @Test
    fun aLongPressAfterAServerTapOpensTheMicrophone() {
        val m = connected()
        m.onEvent(InteractionMachine.Event.ServerMode(Mode.TAP, "report"))
        val t = m.onEvent(long)
        assertEquals(Mode.CONTINUOUS, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals("orb_long_press", t.reason)
        assertEquals(CaptureMode.FULL, t.capture)
    }

    @Test
    fun disconnectingClosesTheMicrophoneUntilTheServerIsBack() {
        val m = connected()
        m.onEvent(tap)
        assertEquals(CaptureMode.FULL, m.capturePolicy())

        // The server drops the link: nothing would carry the sound, so the microphone closes at once.
        val disconnected = m.onEvent(InteractionMachine.Event.Disconnected)
        assertFalse(m.connected)
        assertEquals(Mode.TAP, disconnected.mode)
        assertFalse(disconnected.sendSetMode)
        assertEquals(CaptureMode.OFF, disconnected.capture)

        // The person's conversation is still on when the server is back.
        val back = m.onEvent(InteractionMachine.Event.Connected)
        assertTrue(m.connected)
        assertEquals(Mode.TAP, back.mode)
        assertFalse(back.sendSetMode)
        assertEquals(CaptureMode.FULL, back.capture)
    }

    @Test
    fun aTapBeforeTheConnectionOpensTheMicrophoneOnceConnected() {
        val m = InteractionMachine()
        val t = m.onEvent(tap)
        assertEquals(Mode.TAP, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.OFF, t.capture)
        val back = m.onEvent(InteractionMachine.Event.Connected)
        assertEquals(CaptureMode.FULL, back.capture)
    }
}
