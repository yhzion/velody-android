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
        repeat(2) { m.onEvent(Event.ServerMode(Mode.TAP, "orb_hold")) } // the gateway answers both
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
        val crossing = m.onEvent(Event.ServerMode(Mode.IDLE, "turn_end")) // sent before the gateway knew of the hold
        assertQuiet(Mode.TAP, CaptureMode.FULL, crossing)
        assertTrue("not a word is lost until the answer comes", m.talking)
        val t = m.onEvent(Event.ServerMode(Mode.TAP, "orb_hold")) // its answer to the hold
        assertQuiet(Mode.TAP, CaptureMode.FULL, t)
        assertTrue(m.talking)
    }

    @Test
    fun theEndOfTheLastExchangeThatCrossesAShortHoldDoesNotTakeItsAnswer() {
        m.onEvent(Event.Hold)
        m.onEvent(Event.Release) // before the gateway's answer to the hold
        assertQuiet(Mode.TAP, CaptureMode.MUTED, m.onEvent(Event.ServerMode(Mode.IDLE, "turn_end")))
        assertQuiet(Mode.TAP, CaptureMode.MUTED, m.onEvent(Event.ServerMode(Mode.TAP, "orb_hold")))
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.ServerMode(Mode.IDLE, "turn_end")))
    }

    @Test
    fun afterItsAnswerWhatTheGatewayDoesByItselfCounts() {
        m.onEvent(Event.Hold)
        m.onEvent(Event.ServerMode(Mode.TAP, "orb_hold"))
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.ServerMode(Mode.IDLE, "stop_phrase")))
        assertTrue("his finger is still there, and the gateway must hear when it goes", m.held)
        assertFalse(m.talking)
        assertQuiet(Mode.TAP, CaptureMode.FULL, m.onEvent(Event.ServerMode(Mode.TAP, "report")))
        m.onEvent(Event.Release)
        assertFalse(m.held)
    }

    @Test
    fun ofAnUnmuteAndAMuteInQuickSuccessionTheLastOneCountsWhateverIsAnsweredFirst() {
        m.onEvent(Event.MuteToggle)
        m.onEvent(Event.MuteToggle)
        assertQuiet(Mode.TAP, CaptureMode.MUTED, m.onEvent(Event.ServerMode(Mode.CONTINUOUS, "orb_unmute")))
        assertQuiet(Mode.TAP, CaptureMode.MUTED, m.onEvent(Event.ServerMode(Mode.TAP, "mute")))
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.ServerMode(Mode.IDLE, "turn_end")))
    }

    @Test
    fun theAnswerToAnEarlierTouchOfTheSameKindIsNotTakenForTheLastOne() {
        repeat(4) { m.onEvent(Event.MuteToggle) } // on, off, on, off
        assertEquals("he is muted", CaptureMode.MUTED, m.capturePolicy())
        for ((mode, reason) in listOf(Mode.CONTINUOUS to "orb_unmute", Mode.TAP to "mute", Mode.CONTINUOUS to "orb_unmute", Mode.TAP to "mute")) {
            assertQuiet(Mode.TAP, CaptureMode.MUTED, m.onEvent(Event.ServerMode(mode, reason)))
        }
    }

    @Test
    fun aLinkThatDropsBeforeTheAnswerLeavesNothingToWaitFor() {
        m.onEvent(Event.Hold)
        m.onEvent(Event.Disconnected)
        m.onEvent(Event.Connected)
        assertQuiet(Mode.TAP, CaptureMode.MUTED, m.onEvent(Event.ServerMode(Mode.TAP, "report")))
        m.onEvent(Event.Disconnected)
        m.onEvent(Event.MuteToggle) // nobody is there to answer it
        m.onEvent(Event.Connected)
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.ServerMode(Mode.IDLE, "stop_phrase")))
    }

    @Test
    fun stoppingIsNotPutOffByAnAnswerThatIsStillToCome() {
        m.onEvent(Event.Hold)
        assertAsks(Mode.IDLE, CaptureMode.OFF, "service_stop", m.onEvent(Event.Stop))
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.ServerMode(Mode.TAP, "orb_hold")))
        assertQuiet(Mode.IDLE, CaptureMode.OFF, m.onEvent(Event.ServerMode(Mode.IDLE, "service_stop")))
        assertQuiet(Mode.TAP, CaptureMode.FULL, m.onEvent(Event.ServerMode(Mode.TAP, "report")))
    }

    @Test
    fun serverModeIsAuthoritative() {
        m.onEvent(Event.MuteToggle)
        m.onEvent(Event.ServerMode(Mode.CONTINUOUS, "orb_unmute"))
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
