package io.github.yhzion.velody.voice

import android.content.Context
import android.content.Intent
import io.github.yhzion.velody.VelodyService
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.audiofx.AcousticEchoCanceler
import androidx.test.core.app.ApplicationProvider
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowApplication
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowMediaPlayer
import java.time.Duration

/** The canceller's native side, which Robolectric lacks: switching it on succeeds. */
@Implements(android.media.audiofx.AudioEffect::class)
open class EffectSwitch {
    @Implementation
    fun setEnabled(enabled: Boolean): Int = android.media.audiofx.AudioEffect.SUCCESS
}

/** The phone has an echo canceller, as the Fold8 does. */
@Implements(AcousticEchoCanceler::class)
class Canceller : EffectSwitch() {
    companion object {
        @JvmStatic
        @Implementation
        fun isAvailable(): Boolean = true

        @JvmStatic
        @Implementation
        fun create(audioSession: Int): AcousticEchoCanceler? = Shadow.newInstanceOf(AcousticEchoCanceler::class.java)
    }
}

/** The gateway link as a test owns it: nothing leaves the phone, everything the controller sends is kept. */
private class FakeLink(private val hooks: VoiceLinkHooks) : VoiceLink {
    val sent = java.util.concurrent.CopyOnWriteArrayList<JSONObject>()
    override var isOnline = false

    override fun connect(host: String, token: String) {}

    override fun sendText(text: String): Boolean {
        sent.add(JSONObject(text))
        return isOnline
    }

    @Volatile
    var loud = 0

    @Volatile
    var silent = 0

    /** Called by one capture thread at a time. */
    override fun sendBinary(bytes: ByteArray): Boolean {
        if (bytes.any { it.toInt() != 0 }) loud++ else silent++
        return isOnline
    }

    fun sent(type: String) = sent.filter { it.optString("type") == type }
}

/** The real controller on Robolectric, with the real audio path: what it tells the gateway and when the phone is a call. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [Canceller::class, EffectSwitch::class])
class VoiceControllerTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val manager get() = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private lateinit var link: FakeLink
    private lateinit var hooks: VoiceLinkHooks
    private lateinit var controller: VoiceController

    @Before
    fun up() {
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).grantPermissions(android.Manifest.permission.RECORD_AUDIO)
        controller = VoiceController(context) { h ->
            hooks = h
            FakeLink(h).also { link = it }
        }
    }

    /** A recorder that is left running reads on through the tests after this one. */
    @After
    fun down() {
        controller.stopFromService()
        idle()
    }

    /** Waits until the audio thread has done what it was asked for. */
    private fun idle() = shadowOf(controller.audioThread.looper).idle()

    private fun goOnline() {
        idle()
        link.isOnline = true
        hooks.onConnection(Connection.ONLINE)
        hooks.onOpen()
        idle()
    }

    private val app: ShadowApplication get() = ApplicationProvider.getApplicationContext<android.app.Application>().let { shadowOf(it) }

    private fun drainStarted(): Int {
        var n = 0
        while (true) {
            val started: Intent? = shadowOf(context.applicationContext as android.app.Application).getNextStartedService()
            if (started == null) break
            n++
        }
        return n
    }

    private fun isService(intent: Intent?) = intent?.component?.className == VelodyService::class.java.name

    @Test
    fun helloDeclaresTheReferenceAConversationWouldHaveEvenFromIdle() {
        goOnline() // muted: the gateway may open an exchange itself, for a report
        val hello = link.sent("hello").single()
        assertEquals("idle", hello.getString("mode"))
        assertTrue("declared for a conversation, not for the idle mode of this moment", hello.getBoolean("aecho"))
    }

    @Test
    fun thePhoneTellsTheGatewayWhatItsAudioReallyHasWheneverASessionStartsOrEnds() {
        goOnline()
        assertEquals("muted, no microphone is open", emptyList<JSONObject>(), link.sent("aecho"))
        controller.toggleMute()
        idle()
        assertEquals(listOf(true), link.sent("aecho").map { it.getBoolean("aecho") })
        assertTrue(link.sent("set_mode").last().getBoolean("aecho"))
    }

    @Test
    fun theServiceIsStartedWhileTheGatewayIsStillUnreachable() {
        assertFalse("muted, nothing listens", isService(app.peekNextStartedService()))
        controller.toggleMute()
        assertTrue("the microphone service is there before the boss leaves the app", isService(app.peekNextStartedService()))
    }

    /** He speaks all the time, whether he is to be heard or not. */
    private fun whileHeSpeaks(test: () -> Unit) {
        DuplexAudio.debugCapture = { Thread.sleep(2); ShortArray(2400) { 5_000 } }
        try {
            test()
        } finally {
            controller.stopFromService()
            idle()
            DuplexAudio.debugCapture = null
        }
    }

    private fun waitFor(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 5_000_000_000
        while (!condition() && System.nanoTime() < until) {
            Thread.sleep(5)
            pass(40)
        }
        assertTrue(what, condition())
    }

    private fun assertOnlySilenceIsSent() {
        Thread.sleep(50) // the chunk in which he was still heard
        val loud = link.loud
        val silent = link.silent
        waitFor("the gateway's clock runs on") { link.silent > silent + 5 }
        assertEquals("nothing of his voice", loud, link.loud)
    }

    private fun lastMode() = link.sent("set_mode").last().run { getString("mode") to getString("reason") }

    @Test
    fun mutedHeIsHeardForAsLongAsHeHoldsTheScreen() = whileHeSpeaks {
        goOnline()
        assertEquals("no microphone is open", 0, link.loud + link.silent)
        controller.onHold()
        idle()
        assertEquals("tap" to "orb_hold", lastMode())
        waitFor("he is heard, and the screen says so") { link.loud > 3 && controller.ui.value.hearing }
        controller.onRelease()
        assertTrue("his last syllable is still coming", link.sent("release").isEmpty() && controller.ui.value.hearing)
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        idle()
        assertEquals(1, link.sent("release").size)
        assertFalse(controller.ui.value.hearing)
        assertOnlySilenceIsSent()
        assertEquals("she has still to answer", AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun holdingAgainBeforeTheLastSyllableIsOverGoesOn() = whileHeSpeaks {
        goOnline()
        controller.onHold()
        controller.onRelease()
        controller.onHold()
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))
        idle()
        assertTrue(link.sent("release").isEmpty())
        waitFor("he is heard") { controller.ui.value.hearing }
    }

    @Test
    fun mutingWhileSheAnswersLetsHerFinishWithoutHearingHim() = whileHeSpeaks {
        goOnline()
        controller.toggleMute()
        idle()
        waitFor("he is heard") { link.loud > 3 }
        assertFalse("the edge is lit for a hold only", controller.ui.value.hearing)
        controller.toggleMute()
        idle()
        assertEquals("tap" to "mute", lastMode())
        assertOnlySilenceIsSent()
        assertEquals("her voice goes on", AudioManager.MODE_IN_COMMUNICATION, manager.mode)
    }

    @Test
    fun withoutThePermissionAHoldAsksNothingOfTheGateway() {
        goOnline()
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).denyPermissions(android.Manifest.permission.RECORD_AUDIO)
        controller.onHold()
        assertTrue(controller.ui.value.needsPermission)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertTrue(link.sent("set_mode").isEmpty())
    }

    @Test
    fun aLostLinkKeepsTheServiceRunningSoItNeedNotBeStartedFromTheBackgroundLater() {
        goOnline()
        controller.toggleMute()
        idle()
        drainStarted()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        goOnline()
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertFalse("the service was never started again: it ran through the drop", isService(app.peekNextStartedService()))
    }

    @Test
    fun resumingTheAppWhileTheLinkIsDownDoesNotOpenTheMicrophoneOrTheCallMode() {
        goOnline()
        controller.toggleMute()
        idle()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        idle()
        controller.onPermissionsChanged() // every onResume
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aTouchWhileTheLinkIsDownDoesNotOpenTheCallMode() {
        goOnline()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        idle()
        controller.onHold()
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        controller.toggleMute()
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun afterAReconnectHelloComesBeforeWhatTheAudioReports() {
        goOnline()
        controller.toggleMute()
        idle()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        idle()
        link.sent.clear()
        goOnline()
        val types = link.sent.map { it.optString("type") }
        assertTrue("hello is the first word of the new link", types.first() == "hello")
        assertTrue("the real state of the audio session follows the declaration", types.indexOf("hello") < types.indexOfFirst { it == "aecho" })
    }

    @Test
    fun aSwitchOfAServiceIsShownAtOnceAndTheGatewayHasTheLastWord() {
        fun company(mail: Boolean) = Connector("company", "회사", "", "", "on", "연결됨", "", "", listOf(ConnectorRead("mail", "메일", mail), ConnectorRead("calendar", "일정", true)))
        fun shown() = controller.ui.value.connectors.single().reads.map { it.on }
        goOnline()
        hooks.onEvent(ServerEvent.Connectors(listOf(company(mail = false))))
        controller.switchConnector("company", "mail", true)
        assertEquals("mail", link.sent("set_connector").single().getString("name"))
        assertEquals(listOf(true, true), shown())
        hooks.onEvent(ServerEvent.Connectors(listOf(company(mail = false))))
        assertEquals(listOf(false, true), shown())
        link.isOnline = false
        controller.switchConnector("company", "mail", true)
        assertEquals("nothing is shown as allowed that the gateway has not heard", listOf(false, true), shown())
    }

    @Test
    fun whatASignInPageHasSentBackWaitsForTheLinkAndIsSentOnce() {
        val answer = mapOf("state" to "s", "code" to "c")
        controller.signedIn(answer) // the system had ended the app, and it has only just come back
        link.sent.clear()
        goOnline()
        val sent = link.sent.map { it.optString("type") }
        assertEquals("c", link.sent("signed_in").single().getString("code"))
        assertTrue("the gateway must know the phone first", sent.indexOf("hello") < sent.indexOf("signed_in"))
        hooks.onConnection(Connection.OFFLINE)
        goOnline()
        assertEquals(1, link.sent("signed_in").size)
        controller.signedIn(answer)
        assertEquals("at once while the link is there", 2, link.sent("signed_in").size)
        link.isOnline = false
        controller.signedIn(answer)
        android.os.SystemClock.setCurrentTimeMillis(android.os.SystemClock.elapsedRealtime() + 11 * 60_000)
        goOnline()
        assertEquals("a code this old is worth nothing", 2, link.sent("signed_in").size)
    }

    /** A song of the gateway, playing. */
    private fun playSong(): ShadowMediaPlayer {
        lateinit var song: ShadowMediaPlayer
        ShadowMediaPlayer.setCreateListener { _, shadow -> song = shadow }
        ShadowMediaPlayer.setMediaInfoProvider { ShadowMediaPlayer.MediaInfo(200_000, 0) }
        hooks.onEvent(ServerEvent.Music("play", Track("t1", 200_000, "http://bridge/media/t1"), emptyList()))
        pass(1_100)
        assertTrue(controller.ui.value.music.playing)
        return song
    }

    private fun pass(ms: Long) = shadowOf(controller.audioThread.looper).idleFor(Duration.ofMillis(ms))

    @Test
    fun theMusicGoesDownTheMomentHeHoldsTheScreenAndComesBackASecondAfterTheTurn() {
        goOnline()
        val song = playSong()
        controller.onHold()
        idle()
        assertEquals("before the microphone is open and before anyone is heard", 0.15f, song.leftVolume)
        pass(30_000)
        assertEquals("for as long as the turn lasts", 0.15f, song.leftVolume)
        hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        pass(900)
        assertEquals(0.15f, song.leftVolume)
        pass(200)
        assertEquals(1f, song.leftVolume)
    }

    @Test
    fun unmutingLowersTheMusicTooAndMutingLeavesItAlone() {
        goOnline()
        val song = playSong()
        for (open in listOf({ controller.toggleMute() }, { hooks.onEvent(ServerEvent.ModeChanged(Mode.CONTINUOUS, "wake")) })) {
            open()
            idle()
            assertEquals(0.15f, song.leftVolume)
            pass(8_000)
            hooks.onEvent(ServerEvent.UserText("가사를 번역해 줘", 1)) // he was heard: his turn goes on
            idle()
            pass(8_000)
            assertEquals(0.15f, song.leftVolume)
            pass(2_100)
            assertEquals("a continuous conversation does not keep the song low for ever", 1f, song.leftVolume)
            controller.toggleMute()
            idle()
            assertEquals("he only wants to be left alone with it", 1f, song.leftVolume)
            hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
            idle()
            pass(1_100)
        }
    }

    @Test
    fun theMusicGoesDownAgainWhenHeSpeaksLaterInAContinuousConversation() {
        goOnline()
        val song = playSong()
        var loudness: Short = 600 // the song in the microphone
        DuplexAudio.debugCapture = { Thread.sleep(2); ShortArray(2400) { loudness } }
        try {
            controller.toggleMute()
            idle()
            pass(10_100)
            Thread.sleep(300) // more than the two seconds of sound that teach the gate the song
            pass(300)
            assertEquals("the opening is over and only the song is heard", 1f, song.leftVolume)
            loudness = 12_000 // his voice over it
            val until = System.nanoTime() + 5_000_000_000
            while (song.leftVolume != 0.15f && System.nanoTime() < until) {
                Thread.sleep(10)
                pass(10)
            }
            assertEquals(0.15f, song.leftVolume)
        } finally {
            DuplexAudio.debugCapture = null
            hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "stop_phrase"))
            idle()
        }
    }

    @Test
    fun aSongHeAskedForIsNotPlayedLow() {
        goOnline()
        controller.onHold()
        idle()
        val song = playSong() // the answer to his turn; checks the volume a second after it began
        hooks.onEvent(ServerEvent.UserText("노래 틀어 줘", 1)) // the corrected words come late
        idle()
        assertEquals(1f, song.leftVolume)
    }

    @Test
    fun aHoldKeepsThePhonesMicrophoneForOneRequestAndUnmutingAsksForTheEarphones() {
        val worn = android.bluetooth.BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET
        shadowOf(manager).addAvailableCommunicationDevice(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, worn), false)
        shadowOf(manager).setOutputDevices(listOf(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, worn)))
        goOnline()
        controller.onHold()
        idle()
        assertNull(manager.communicationDevice)
        assertEquals("bt_a2dp", link.sent("aecho").last().getString("output"))
        assertTrue("her voice is in his ears only", link.sent("aecho").last().getBoolean("aecho"))
        controller.toggleMute()
        pass(1_000)
        assertEquals(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, manager.communicationDevice?.type)
    }

    @Test
    fun theGatewayIsToldWhichMicrophoneAndOutputAreInUse() {
        goOnline()
        controller.onHold()
        idle()
        val told = link.sent("aecho").last()
        assertEquals("builtin_mic", told.getString("mic"))
        assertEquals("builtin_speaker", told.getString("output"))
    }
}
