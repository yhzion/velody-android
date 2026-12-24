package io.github.yhzion.velody.voice

import io.github.yhzion.velody.voice.InteractionMachine.Event
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class InteractionMachineTest {
    private val m = InteractionMachine().apply { onEvent(Event.Connected) }

    private fun assertAsks(mode: Mode, capture: CaptureMode, reason: String, t: InteractionMachine.Transition) =
        assertEquals(InteractionMachine.Transition(mode, true, capture, reason), t)

    private fun assertQuiet(mode: Mode, capture: CaptureMode, t: InteractionMachine.Transition) {
        assertEquals(mode, t.mode)
        assertEquals(capture, t.capture)
        assertFalse("nothing is asked of the gateway", t.sendSetMode)
    }

    @Test
    fun itBeginsMutedAndTheMicrophoneIsClosed() {
        assertEquals(Mode.IDLE, m.mode)
        assertEquals(CaptureMode.OFF, m.capturePolicy())
    }

    @Test
    fun mutedHeIsHeardOnlyWhileHeHoldsTheScreen() {
        assertAsks(Mode.TAP, CaptureMode.FULL, "orb_hold", m.onEvent(Event.Hold))
        assertTrue(m.talking)
        assertQuiet(Mode.TAP, CaptureMode.MUTED, m.onEvent(Event.Release))
        assertFalse(m.talking)
        assertAsks(Mode.TAP, CaptureMode.FULL, "orb_hold", m.onEvent(Event.Hold)) // into her answer, or for more
        m.onEvent(Event.Release)
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.ServerMode(Mode.IDLE, "turn_end")))
    }

    @Test
    fun unmutedTheConversationIsContinuousAndHoldingTheScreenChangesNothing() {
        assertAsks(Mode.CONTINUOUS, CaptureMode.FULL, "orb_unmute", m.onEvent(Event.MuteToggle))
        assertQuiet(Mode.CONTINUOUS, CaptureMode.FULL, m.onEvent(Event.Hold))
        assertFalse(m.talking)
        assertQuiet(Mode.CONTINUOUS, CaptureMode.FULL, m.onEvent(Event.Release))
    }

    @Test
    fun mutingLetsWhatIsUnderWayGoOnWithoutHisVoice() {
        m.onEvent(Event.MuteToggle)
        assertAsks(Mode.TAP, CaptureMode.MUTED, "mute", m.onEvent(Event.MuteToggle))
        assertAsks("unmuted again before she has finished", m.onEvent(Event.MuteToggle))
    }

    private fun assertAsks(why: String, t: InteractionMachine.Transition) {
        assertEquals(why, Mode.CONTINUOUS, t.mode)
        assertEquals(why, CaptureMode.FULL, t.capture)
        assertTrue(why, t.sendSetMode)
    }

    @Test
    fun aTouchEndsAnExchangeAndLeavesEverythingElseAsItIs() {
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.OrbTap))
        m.onEvent(Event.Hold)
        m.onEvent(Event.Release)
        assertAsks(Mode.IDLE, CaptureMode.OFF, "orb_tap_cancel", m.onEvent(Event.OrbTap))
        m.onEvent(Event.MuteToggle)
        assertAsks(Mode.CONTINUOUS, CaptureMode.FULL, "orb_tap", m.onEvent(Event.OrbTap))
    }

    @Test
    fun anExchangeTheGatewayOpensDoesNotHearHimUntilHeHoldsTheScreen() {
        assertQuiet(Mode.TAP, CaptureMode.MUTED, m.onEvent(Event.ServerMode(Mode.TAP, "report")))
        assertEquals(CaptureMode.FULL, m.onEvent(Event.Hold).capture)
    }

    @Test
    fun theEndOfTheLastExchangeThatCrossesANewHoldDoesNotLoseIt() {
        m.onEvent(Event.Hold)
        m.onEvent(Event.ServerMode(Mode.IDLE, "turn_end")) // sent before the gateway knew of the hold
        val t = m.onEvent(Event.ServerMode(Mode.TAP, "orb_hold")) // its answer to the hold
        assertQuiet(Mode.TAP, CaptureMode.FULL, t)
        assertTrue(m.talking)
    }

    @Test
    fun serverModeIsAuthoritative() {
        m.onEvent(Event.MuteToggle)
        val t = m.onEvent(Event.ServerMode(Mode.IDLE, "stop_phrase"))
        assertQuiet(Mode.IDLE, CaptureMode.OFF, t)
        assertEquals("stop_phrase", t.reason)
    }

    @Test
    fun theLinkTakesAnExchangeWithItButNotAContinuousConversation() {
        m.onEvent(Event.Hold)
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.Disconnected))
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.Hold)) // nobody would hear him
        m.onEvent(Event.MuteToggle)
        assertEquals("it is there again with the link", Mode.CONTINUOUS, m.onEvent(Event.Connected).mode)
        assertEquals(Mode.CONTINUOUS, m.onEvent(Event.Disconnected).mode)
        assertEquals("without the link there is nothing to finish", Mode.IDLE, m.onEvent(Event.MuteToggle).mode)
    }

    @Test
    fun theCallAudioModeEndsWithTheLinkAndComesBackWithIt() {
        assertEquals("no link, no conversation", CaptureMode.OFF, m.captureWhile(Connection.CONNECTING, CaptureMode.FULL))
        assertEquals(CaptureMode.OFF, m.captureWhile(Connection.OFFLINE, CaptureMode.MUTED))
        assertEquals(CaptureMode.FULL, m.captureWhile(Connection.ONLINE, CaptureMode.FULL))
        assertEquals(CaptureMode.MUTED, m.captureWhile(Connection.ONLINE, CaptureMode.MUTED))
    }
}
