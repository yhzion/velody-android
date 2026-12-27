package io.github.yhzion.velody.voice

import android.bluetooth.BluetoothClass.Device
import android.media.AudioDeviceInfo
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** When she is heard, and the words that stand in for her voice when she is not. */
class HerWordsTest {
    private val sco = AudioDeviceInfo.TYPE_BLUETOOTH_SCO
    private val a2dp = AudioDeviceInfo.TYPE_BLUETOOTH_A2DP
    private val le = AudioDeviceInfo.TYPE_BLE_HEADSET

    @Test
    fun sheIsHeardByModeRouteAndHeadset() {
        val worn = listOf(
            SoundDevice(sco, Device.AUDIO_VIDEO_WEARABLE_HEADSET),
            SoundDevice(a2dp, Device.AUDIO_VIDEO_HEADPHONES),
            SoundDevice(le), // an LE device often states no class
            SoundDevice(le, Device.Major.UNCATEGORIZED),
            SoundDevice(AudioDeviceInfo.TYPE_HEARING_AID),
        )
        val notWorn = listOf(
            null,
            SoundDevice(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER),
            SoundDevice(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE),
            SoundDevice(AudioDeviceInfo.TYPE_WIRED_HEADSET), // a Bluetooth headset is what the mode is for
            SoundDevice(sco), // unknown
            SoundDevice(a2dp),
            SoundDevice(a2dp, Device.AUDIO_VIDEO_LOUDSPEAKER),
            SoundDevice(sco, Device.AUDIO_VIDEO_CAR_AUDIO),
            SoundDevice(sco, Device.AUDIO_VIDEO_HANDSFREE),
            SoundDevice(a2dp, Device.AUDIO_VIDEO_VIDEO_DISPLAY_AND_LOUDSPEAKER),
            SoundDevice(le, Device.AUDIO_VIDEO_LOUDSPEAKER),
            SoundDevice(le, Device.AUDIO_VIDEO_CAR_AUDIO),
            SoundDevice(AudioDeviceInfo.TYPE_BLE_SPEAKER),
        )
        for (output in worn + notWorn) for (elsewhere in listOf(false, true)) {
            val says = "$output, elsewhere $elsewhere"
            assertTrue(says, sheIsHeard(VoiceMode.ALWAYS, elsewhere, output))
            assertFalse(says, sheIsHeard(VoiceMode.MUTED, elsewhere, output))
            assertEquals(says, !elsewhere && output in worn, sheIsHeard(VoiceMode.HEADSET, elsewhere, output))
        }
    }

    @Test
    fun theModesGoRound() {
        val from = generateSequence(VoiceMode.ALWAYS) { it.next() }.take(4).toList()
        assertEquals(listOf(VoiceMode.ALWAYS, VoiceMode.HEADSET, VoiceMode.MUTED, VoiceMode.ALWAYS), from)
    }

    @Test
    fun theWordsOfOneAnswerFollowEachOtherAlsoOverAPause() {
        val words = HerWords().said("날씨는 ", 60_000, speaking = true).said("맑아요. ", 100, speaking = true)
            // she pauses long while she still "speaks": the next sentence of a speech is being made
            .said("낮에는 ", 5_000, speaking = true)
            // and briefly stops doing so in the middle of an answer
            .pause().said("따뜻해요.", ANSWER_GAP_MS - 1, speaking = true)
        assertEquals("날씨는 맑아요. 낮에는 따뜻해요.", words.text)
        assertEquals(1, words.answer)
    }

    @Test
    fun somethingNewThatIsAnsweredTakesItsPlaceAndIsShownAgain() {
        val old = HerWords().said("옛 답", 0, speaking = true).putAway()
        assertTrue("more of the same answer stays away", old.said(" 더", 100, speaking = true).away)
        val stoppedAndQuiet = old.pause().said("새 답", ANSWER_GAP_MS, speaking = true)
        val heSpoke = old.heSpoke().said("새 답", 0, speaking = true)
        // Words she shows without "speaking" (no voice could be made) end like any other answer.
        val written = HerWords().said("글로만", 0, speaking = false).said("새 답", ANSWER_GAP_MS, speaking = true)
        for (new in listOf(stoppedAndQuiet, heSpoke, written)) {
            assertEquals("새 답", new.text)
            assertFalse(new.away)
        }
    }

    @Test
    fun anAnswerSheHadFinishedIsNotWrittenOutWhenSheStopsBeingHeard() {
        val words = HerWords().said("답", 0, speaking = true)
        assertFalse("in the middle of it", words.unheard(60_000).away)
        assertFalse("just after it", words.pause().unheard(ANSWER_GAP_MS - 1).away)
        assertTrue("long after it", words.pause().unheard(ANSWER_GAP_MS).away)
    }

    @Test
    fun aLongAnswerStaysLonger() {
        assertEquals(4_000L, readingMs(""))
        assertEquals(54_000L, readingMs("가".repeat(500)))
    }

    @Test
    fun hisNextSentenceTakesHerWordsAwayButNotACorrectionOfTheLastOne() {
        val answering = UiState(heard = Heard("날씨", 1, 7), words = HerWords("맑아요", 1))
        assertFalse(answering.after(ServerEvent.UserText("날씨?", 7)).words.away)
        assertTrue(answering.after(ServerEvent.UserText("그럼 내일은", 8)).words.away)
        assertTrue(answering.after(ServerEvent.StateChanged(VoiceState.LISTENING)).words.paused)
        assertFalse(answering.after(ServerEvent.StateChanged(VoiceState.SPEAKING)).words.paused)
        assertTrue("a lost link ends the answer", answering.linked(Connection.OFFLINE).words.over)
        assertEquals("and keeps it to read", "맑아요", answering.linked(Connection.OFFLINE).words.text)
    }

    @Test
    fun theGatewaysPiecesAreRead() {
        assertEquals(ServerEvent.AssistantText("안녕 "), WireCodec.decodeServerEvent("""{"type":"assistant_text","delta":"안녕 "}"""))
        assertEquals(null, WireCodec.decodeServerEvent("""{"type":"assistant_text","delta":""}"""))
    }
}
