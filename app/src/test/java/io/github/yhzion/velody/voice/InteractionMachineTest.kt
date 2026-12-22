package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class InteractionMachineTest {
    private val tap = InteractionMachine.Event.OrbTap
    private val long = InteractionMachine.Event.OrbLongPress

    @Test
    fun idleTapRequestsTapAndStreamsFull() {
        val m = InteractionMachine(wakeEnabled = true)
        assertEquals(Mode.IDLE, m.mode)
        assertEquals(CaptureMode.GATED, m.capturePolicy())
        val t = m.onEvent(tap)
        assertEquals(Mode.TAP, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
        assertEquals(Mode.TAP, m.mode)
    }

    @Test
    fun idleLongPressRequestsContinuous() {
        val m = InteractionMachine(wakeEnabled = true)
        val t = m.onEvent(long)
        assertEquals(Mode.CONTINUOUS, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
    }

    @Test
    fun tapLongPressEscalatesToContinuous() {
        val m = InteractionMachine(wakeEnabled = true)
        m.onEvent(tap)
        val t = m.onEvent(long)
        assertEquals(Mode.CONTINUOUS, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
    }

    @Test
    fun continuousLongPressStaysContinuousWithoutSetMode() {
        val m = InteractionMachine(wakeEnabled = true)
        m.onEvent(long)
        val t = m.onEvent(long)
        assertEquals(Mode.CONTINUOUS, t.mode)
        assertFalse(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
    }

    @Test
    fun continuousTapRequestsTap() {
        val m = InteractionMachine(wakeEnabled = true)
        m.onEvent(long)
        val t = m.onEvent(tap)
        assertEquals(Mode.TAP, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.FULL, t.capture)
        assertEquals(Mode.TAP, m.mode)
    }

    @Test
    fun tapTapCancelsToIdle() {
        val m = InteractionMachine(wakeEnabled = true)
        m.onEvent(tap)
        val t = m.onEvent(tap)
        assertEquals(Mode.IDLE, t.mode)
        assertTrue(t.sendSetMode)
        assertEquals(CaptureMode.GATED, t.capture)
        assertEquals(Mode.IDLE, m.mode)
    }

    @Test
    fun tapTapWithWakeOffStopsCapture() {
        val m = InteractionMachine(wakeEnabled = false)
        val started = m.onEvent(tap)
        assertEquals(Mode.TAP, started.mode)
        assertEquals(CaptureMode.FULL, started.capture)
        val cancelled = m.onEvent(tap)
        assertEquals(Mode.IDLE, cancelled.mode)
        assertTrue(cancelled.sendSetMode)
        assertEquals(CaptureMode.OFF, cancelled.capture)
    }

    @Test
    fun serverModeIsAuthoritative() {
        val m = InteractionMachine(wakeEnabled = true)
        m.onEvent(tap)
        val toContinuous = m.onEvent(InteractionMachine.Event.ServerMode(Mode.CONTINUOUS, "wake_phrase"))
        assertEquals(Mode.CONTINUOUS, toContinuous.mode)
        assertFalse(toContinuous.sendSetMode)
        assertEquals(CaptureMode.FULL, toContinuous.capture)
        assertEquals("wake_phrase", toContinuous.reason)

        val toIdle = m.onEvent(InteractionMachine.Event.ServerMode(Mode.IDLE, "stop_phrase"))
        assertEquals(Mode.IDLE, toIdle.mode)
        assertFalse(toIdle.sendSetMode)
        assertEquals(CaptureMode.GATED, toIdle.capture)
        assertEquals(Mode.IDLE, m.mode)
    }

    @Test
    fun serverModeIdleReturnsTapExchangeToWakeListening() {
        val m = InteractionMachine(wakeEnabled = true)
        m.onEvent(tap)
        val t = m.onEvent(InteractionMachine.Event.ServerMode(Mode.IDLE, "tap_idle"))
        assertEquals(Mode.IDLE, t.mode)
        assertFalse(t.sendSetMode)
        assertEquals(CaptureMode.GATED, t.capture)
    }

    @Test
    fun wakeToggleChangesIdleCaptureOnly() {
        val m = InteractionMachine(wakeEnabled = true)
        val off = m.onEvent(InteractionMachine.Event.WakeToggle(false))
        assertEquals(Mode.IDLE, off.mode)
        assertFalse(off.sendSetMode)
        assertEquals(CaptureMode.OFF, off.capture)
        assertFalse(m.wakeEnabled)

        val on = m.onEvent(InteractionMachine.Event.WakeToggle(true))
        assertEquals(Mode.IDLE, on.mode)
        assertFalse(on.sendSetMode)
        assertEquals(CaptureMode.GATED, on.capture)

        m.onEvent(tap)
        val tapOff = m.onEvent(InteractionMachine.Event.WakeToggle(false))
        assertEquals(Mode.TAP, tapOff.mode)
        assertFalse(tapOff.sendSetMode)
        assertEquals(CaptureMode.FULL, tapOff.capture)
    }

    @Test
    fun wakeDisabledAtStartStartsWithoutCapture() {
        val m = InteractionMachine(wakeEnabled = false)
        assertEquals(CaptureMode.OFF, m.capturePolicy())
        val long = m.onEvent(long)
        assertEquals(Mode.CONTINUOUS, long.mode)
        assertTrue(long.sendSetMode)
        assertEquals(CaptureMode.FULL, long.capture)
    }

    @Test
    fun connectedAndDisconnectedKeepMode() {
        val m = InteractionMachine()
        m.onEvent(tap)
        val connected = m.onEvent(InteractionMachine.Event.Connected)
        assertTrue(m.connected)
        assertEquals(Mode.TAP, connected.mode)
        assertFalse(connected.sendSetMode)
        assertEquals(CaptureMode.FULL, connected.capture)

        val disconnected = m.onEvent(InteractionMachine.Event.Disconnected)
        assertFalse(m.connected)
        assertEquals(Mode.TAP, disconnected.mode)
        assertFalse(disconnected.sendSetMode)
        assertEquals(CaptureMode.FULL, disconnected.capture)
    }

    @Test
    fun theCallAudioModeEndsWithTheLinkAndComesBackWithIt() {
        val m = InteractionMachine(wakeEnabled = true)
        assertEquals("no link, no conversation", CaptureMode.OFF, m.captureWhile(Connection.CONNECTING, CaptureMode.FULL))
        assertEquals(CaptureMode.OFF, m.captureWhile(Connection.OFFLINE, CaptureMode.GATED))
        assertEquals(CaptureMode.FULL, m.captureWhile(Connection.ONLINE, CaptureMode.FULL))
        assertEquals(CaptureMode.GATED, m.captureWhile(Connection.ONLINE, CaptureMode.GATED))
    }
}
