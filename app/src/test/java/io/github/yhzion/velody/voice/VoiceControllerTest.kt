package io.github.yhzion.velody.voice

import android.app.ActivityManager
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.location.Location
import android.location.LocationManager
import android.os.SystemClock
import io.github.yhzion.velody.VelodyService
import io.github.yhzion.velody.phone.PhoneService
import io.github.yhzion.velody.phone.PhoneTasks
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.audiofx.AcousticEchoCanceler
import androidx.test.core.app.ApplicationProvider
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowApplication
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowMediaPlayer
import org.robolectric.shadows.ShadowSystemClock
import org.robolectric.shadows.ShadowTextToSpeech
import org.robolectric.shadows.ShadowToneGenerator
import org.robolectric.util.ReflectionHelpers.getField
import java.time.Duration
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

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

    var connections = 0
    override fun connect(host: String, token: String) {
        connections++
        hooks.onConnection(Connection.CONNECTING)
    }
    override fun disconnect() { isOnline = false }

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
    fun theVoiceModesFollowInOrderSurviveARestartAndChangeNothingElse() {
        goOnline()
        controller.toggleMute()
        idle()
        assertEquals("the first start", VoiceMode.ALWAYS, controller.ui.value.voiceMode)
        val sent = link.sent.toList()
        controller.nextVoiceMode()
        idle()
        assertEquals(VoiceMode.HEADSET, controller.ui.value.voiceMode)
        assertFalse("no headset", controller.ui.value.heardNow)
        controller.nextVoiceMode()
        idle()
        assertEquals(VoiceMode.MUTED, controller.ui.value.voiceMode)
        assertEquals(Mode.CONTINUOUS, controller.ui.value.mode)
        assertEquals(sent, link.sent.toList())
        controller.power(false)
        idle()
        val restarted = VoiceController(context) { FakeLink(it) }
        assertEquals(VoiceMode.MUTED, restarted.ui.value.voiceMode)
        assertFalse(restarted.ui.value.heardNow)
        restarted.nextVoiceMode()
        assertEquals(VoiceMode.ALWAYS, restarted.ui.value.voiceMode)
        assertTrue(restarted.ui.value.heardNow)
    }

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

    /** The gateway answers what it was asked last. */
    private fun answered() {
        val (mode, reason) = lastMode()
        hooks.onEvent(ServerEvent.ModeChanged(Mode.of(mode), reason))
        idle()
    }

    private fun passOnMain(ms: Long) = shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    /** He lifts his finger, and his last syllable is over. */
    private fun letGo() {
        controller.onRelease()
        passOnMain(300)
        idle()
    }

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
        passOnMain(200)
        assertTrue("and is still heard", link.sent("release").isEmpty() && controller.ui.value.hearing)
        passOnMain(100)
        idle()
        assertEquals(1, link.sent("release").size)
        assertFalse(controller.ui.value.hearing)
        passOnMain(1_000)
        assertEquals("told once", 1, link.sent("release").size)
        assertOnlySilenceIsSent()
        assertEquals("she has still to answer", AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        answered()
        hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aHoldThatCrossesTheEndOfTheLastExchangeIsHeardAndItsReleaseIsTold() = whileHeSpeaks {
        goOnline()
        controller.onHold()
        hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end")) // sent before the gateway knew of the hold
        idle()
        assertEquals(Mode.TAP, controller.ui.value.mode)
        waitFor("he is heard before the answer comes") { link.loud > 3 && controller.ui.value.hearing }
        letGo()
        assertEquals("the gateway would wait for him for ever", 1, link.sent("release").size)
        answered()
        assertOnlySilenceIsSent()
        hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun theReleaseIsToldAlsoWhenTheGatewayHasEndedTheExchangeUnderHisFinger() {
        goOnline()
        controller.onHold()
        answered()
        hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "stop_phrase"))
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        letGo()
        assertEquals(1, link.sent("release").size)
        controller.toggleMute()
        controller.onHold() // unmuted, a hold is nothing
        letGo()
        assertEquals(1, link.sent("release").size)
    }

    @Test
    fun theStopOfTheNotificationCountsAtOnceWhateverTheGatewayHasStillToAnswer() {
        goOnline()
        controller.onHold()
        idle()
        controller.stopFromService()
        idle()
        assertEquals("idle" to "service_stop", lastMode())
        assertFalse(controller.ui.value.powered)
        assertFalse(link.isOnline)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        hooks.onEvent(ServerEvent.ModeChanged(Mode.TAP, "orb_hold"))
        idle()
        assertEquals("the answer to the hold comes too late to open it again", Mode.IDLE, controller.ui.value.mode)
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
    fun whatSheWasSayingWhenHeMutedIsPlayedToItsEnd() {
        goOnline()
        controller.toggleMute()
        idle()
        val begun = CountDownLatch(1)
        val muted = CountDownLatch(1)
        val played = AtomicInteger()
        DuplexAudio.debugPlaybackTap = { _, n ->
            begun.countDown()
            muted.await()
            played.addAndGet(n)
        }
        try {
            repeat(4) { hooks.onAudio(ByteArray(6400) { 20 }) }
            assertTrue("she speaks", begun.await(5, TimeUnit.SECONDS))
            controller.toggleMute()
            idle()
            muted.countDown()
            waitFor("all of it is played") { played.get() == 4 * 3200 }
        } finally {
            muted.countDown()
            DuplexAudio.debugPlaybackTap = null
        }
    }

    @Test
    fun theNotificationIsTrueWhetherHisMicrophoneIsOnOrMuted() {
        goOnline()
        controller.toggleMute()
        val service = Robolectric.buildService(VelodyService::class.java, app.nextStartedService).create().startCommand(0, 1)
        val shown = shadowOf(service.get()).lastForegroundNotification.extras
        assertEquals("Talking with Velody", shown.getCharSequence(Notification.EXTRA_TITLE).toString())
        assertEquals("Turn on or mute the microphone in the app", shown.getCharSequence(Notification.EXTRA_TEXT).toString())
        val channel = context.getSystemService(NotificationManager::class.java).notificationChannels.single { it.id == "velody_listening" }
        assertEquals("Shown while you talk to Velody or listen to music.", channel.description)
        service.destroy()
    }

    /** A fix of the satellites, moving east. */
    private fun fix(latitude: Double) = Location(LocationManager.GPS_PROVIDER).also {
        it.latitude = latitude
        it.longitude = 127.0
        it.accuracy = 5f
        it.speed = 10f
        it.bearing = 90f
        it.time = System.currentTimeMillis()
        it.elapsedRealtimeNanos = SystemClock.elapsedRealtimeNanos()
    }

    @Test
    fun onTheWayEveryMoveIsReportedAndTheServiceKeepsTheLocation() {
        app.grantPermissions(android.Manifest.permission.ACCESS_FINE_LOCATION)
        val locations = shadowOf(context.getSystemService(LocationManager::class.java))
        locations.setLocationEnabled(true)
        locations.setProviderEnabled(LocationManager.GPS_PROVIDER, true)
        goOnline()
        drainStarted()
        hooks.onEvent(ServerEvent.Navigation(true))
        passOnMain(10)
        assertTrue(controller.ui.value.navigating)
        val service = Robolectric.buildService(VelodyService::class.java, app.nextStartedService).create().startCommand(0, 1)
        val shown = shadowOf(service.get()).lastForegroundNotification.extras
        assertEquals("Velody is navigating", shown.getCharSequence(Notification.EXTRA_TITLE).toString())

        locations.simulateLocation(fix(37.5))
        passOnMain(10)
        val moved = link.sent("location").last()
        assertEquals(37.5, moved.getDouble("lat"), 1e-9)
        assertEquals(90.0, moved.getDouble("heading"), 1e-9)
        assertEquals(10.0, moved.getDouble("speed"), 1e-9)

        hooks.onEvent(ServerEvent.Navigation(false))
        val told = link.sent("location").size
        locations.simulateLocation(fix(37.6))
        passOnMain(10)
        assertFalse(controller.ui.value.navigating)
        assertEquals(told, link.sent("location").size)
        service.destroy()
    }

    @Test
    fun theStopOfTheNotificationEndsTheWayForTheGatewayToo() {
        app.grantPermissions(android.Manifest.permission.ACCESS_FINE_LOCATION)
        val locations = shadowOf(context.getSystemService(LocationManager::class.java))
        locations.setLocationEnabled(true)
        locations.setProviderEnabled(LocationManager.GPS_PROVIDER, true)
        goOnline()
        hooks.onEvent(ServerEvent.Navigation(true))
        controller.stopFromService()
        assertFalse(link.sent("navigation").single().getBoolean("on"))
        assertFalse(controller.ui.value.navigating)
    }

    @Test
    fun withoutThePermissionToKnowWhereHeIsNoWayIsFollowed() {
        goOnline()
        hooks.onEvent(ServerEvent.Navigation(true))
        assertFalse(controller.ui.value.navigating)
        assertTrue(link.sent("location").last().getBoolean("off"))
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
    fun withoutThePermissionTheMuteButtonOpensNoConversationInWhichHeIsNotHeard() {
        goOnline()
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).denyPermissions(android.Manifest.permission.RECORD_AUDIO)
        controller.toggleMute()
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
        fun company(mail: Boolean) = Connector("company", "회사", "", "", "on", "Connected", "", "", listOf(ConnectorRead("mail", "메일", mail), ConnectorRead("calendar", "일정", true)))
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

    @Test
    fun repeatAndShuffleKeepThePlaylistUntilExplicitStop() {
        goOnline()
        val first = playSong()
        hooks.onEvent(ServerEvent.Music("queue", Track("old", playlist = "stale"), emptyList()))
        idle()
        assertFalse(controller.ui.value.music.next)
        val next = Track("t2", 200_000, "http://bridge/media/t2")
        hooks.onEvent(ServerEvent.Music("queue", next, listOf(next)))
        pass(100)
        controller.music("shuffle")
        controller.music("repeat_one")
        pass(100)
        val state = controller.ui.value.music
        assertFalse(link.sent("playback").last().has("remaining"))
        assertTrue(state.playing && state.repeatOne && state.shuffle && state.next)
        assertEquals("t1", state.current?.id)
        pass(200_000)
        assertEquals("t1", controller.ui.value.music.current?.id)
        controller.music("repeat_one")
        pass(100)
        assertFalse(controller.ui.value.music.repeatOne)
        assertEquals("t2", link.sent("playback").last().getString("next_id"))
        first.invokeCompletionListener()
        pass(200)
        assertEquals("t2", controller.ui.value.music.current?.id)
        controller.music("previous")
        pass(200)
        assertEquals("t1", controller.ui.value.music.current?.id)
        controller.music("next")
        pass(200)
        assertEquals("t2", controller.ui.value.music.current?.id)
        controller.music("stop")
        hooks.onEvent(ServerEvent.Music("queue", next, emptyList()))
        pass(100)
        assertEquals(MusicState(), controller.ui.value.music)
    }

    @Test
    fun pickingAnotherTrackSkipsNoWaitingRequestAndIgnoresAnOldTap() {
        goOnline()
        playSong()
        val tracks = listOf("t2", "t3").map { Track(it, 200_000, "http://bridge/media/$it") }
        hooks.onEvent(ServerEvent.Music("queue", null, tracks))
        pass(100)
        val list = controller.ui.value.music.playlist!!
        controller.selectTrack(list.current, list.entries.last().key)
        pass(200)
        val selected = controller.ui.value.music
        assertEquals("t3", selected.current?.id)
        assertTrue(selected.playing)
        assertEquals("t2", link.sent("playback").last().getString("next_id"))
        controller.selectTrack(list.current, list.entries[1].key)
        pass(100)
        assertEquals("t3", controller.ui.value.music.current?.id)
        controller.music("previous")
        pass(200)
        assertEquals("t1", controller.ui.value.music.current?.id)
    }

    @Test
    fun delayedResponsesFromTheOldSessionCannotEnterTheNewOne() {
        goOnline()
        val previous = hooks
        controller.toggleMute()
        controller.stopFromService()
        controller.power(true)
        goOnline()
        controller.toggleMute()
        idle()
        val played = java.util.concurrent.CopyOnWriteArrayList<Short>()
        DuplexAudio.debugPlaybackTap = { samples, count ->
            samples.take(count).firstOrNull { it.toInt() != 0 }?.let { played.add(it) }
        }
        try {
            previous.onOpen()
            previous.onEvent(ServerEvent.UserText("stale", 1))
            previous.onFailure("stale")
            repeat(4) { previous.onAudio(ByteArray(6400) { 53 }) }
            previous.onConnection(Connection.OFFLINE)
            assertEquals(Connection.ONLINE, controller.ui.value.connection)
            assertEquals(1, link.sent("hello").size)
            assertEquals("", controller.ui.value.heard.text)
            assertNull(controller.ui.value.error)
            hooks.onEvent(ServerEvent.UserText("current", 1))
            assertEquals("current", controller.ui.value.heard.text)
            repeat(4) { hooks.onAudio(ByteArray(6400) { 20 }) }
            waitFor("new session plays") { played.isNotEmpty() }
            assertEquals(setOf(5140.toShort()), played.toSet())
        } finally {
            DuplexAudio.debugPlaybackTap = null
        }
    }

    @Test
    fun changingTheGatewayStopsATapAndDoesNotForwardPendingSignIn() {
        goOnline()
        controller.onHold()
        val start = requireNotNull(app.nextStartedService)
        val service = Robolectric.buildService(VelodyService::class.java, start).create().startCommand(0, 1)
        link.isOnline = false
        controller.signedIn(mapOf("code" to "old", "state" to "old"))
        controller.updateSettings(controller.ui.value.settings.copy(serverHost = "other.example"))
        idle()
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertTrue(isService(app.nextStoppedService))
        goOnline()
        assertTrue(link.sent("signed_in").isEmpty())
        service.destroy()
    }

    @Test
    fun dismissingTheNoticeReleasesCaptureButIsNotPowerOff() = withPhoneTasks {
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        goOnline()
        controller.startResident()
        val start = requireNotNull(app.nextStartedService)
        val service = Robolectric.buildService(VelodyService::class.java, start).create().startCommand(0, 1)
        idle()
        io.github.yhzion.velody.VelodyRuntime.instance = controller
        try {
            controller.allowPhoneTasks(true)
            assertTrue(controller.ui.value.phoneAccess)
            assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
            val swipe = shadowOf(service.get()).lastForegroundNotification.deleteIntent
            playSong()
            assertTrue(isService(app.nextStartedService))
            swipe.send()
            passOnMain(5)
            idle()
            assertTrue(controller.ui.value.powered && controller.ui.value.resident)
            assertEquals(Mode.IDLE, controller.ui.value.mode)
            assertFalse(controller.ui.value.phoneAccess)
            assertEquals(AudioManager.MODE_NORMAL, manager.mode)
            assertTrue(controller.ui.value.music.playing)
            controller.toggleMute()
            swipe.send()
            passOnMain(5)
            assertEquals(Mode.CONTINUOUS, controller.ui.value.mode)
        } finally {
            io.github.yhzion.velody.VelodyRuntime.instance = null
            service.destroy()
        }
    }

    private val standby get() = getField<Standby>(controller, "standby")
    private val notifications get() = context.getSystemService(NotificationManager::class.java)

    private fun lockDisplay() {
        shadowOf(context.getSystemService(android.app.KeyguardManager::class.java)).setKeyguardLocked(true)
        shadowOf(context.getSystemService(android.os.PowerManager::class.java)).setIsInteractive(false)
    }

    private fun withPhoneTasks(test: () -> Unit) {
        shadowOf(context.getSystemService(android.os.PowerManager::class.java)).setIsInteractive(true)
        shadowOf(context.getSystemService(android.app.KeyguardManager::class.java)).setKeyguardLocked(false)
        val service = Robolectric.buildService(PhoneService::class.java).create()
        PhoneTasks.bind(service.get())
        try {
            test()
        } finally {
            PhoneTasks.unbind(service.get())
            service.destroy()
        }
    }

    // Offline Korean synthesis, not microphone recordings. Replay through the actual local capture path.
    private inner class WakeReplay(val input: LinkedBlockingQueue<ShortArray>) {
        fun queue(name: String) {
            val phrase = if (name == "silence") ShortArray(24_000) else {
                val bytes = requireNotNull(javaClass.getResourceAsStream("/wake/$name.pcm")).use { it.readBytes() }
                AudioMath.bytesToShorts(bytes)
            }
            for (i in phrase.indices step 2400) input.add(phrase.copyOfRange(i, minOf(i + 2400, phrase.size)))
            repeat(5) { input.add(ShortArray(2400)) }
        }

        fun play(name: String, drainMain: Boolean = true) {
            queue(name)
            waitFor("local input consumed") { input.isEmpty() }
            idle()
            if (drainMain) {
                passOnMain(1)
                idle()
            }
        }
    }

    private fun standbyTrial(test: (WakeReplay) -> Unit) {
        val input = LinkedBlockingQueue<ShortArray>()
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        shadowOf(context.getSystemService(android.os.PowerManager::class.java)).setIsInteractive(true)
        shadowOf(context.getSystemService(android.app.KeyguardManager::class.java)).setKeyguardLocked(false)
        goOnline()
        controller.listenForWake()
        val start = requireNotNull(app.nextStartedService)
        DuplexAudio.debugCapture = { input.poll(5, TimeUnit.MILLISECONDS) }
        val service = Robolectric.buildService(VelodyService::class.java, start).create()
        try {
            service.startCommand(0, 1)
            idle()
            assertEquals(WakeState.WAITING, controller.ui.value.wake)
            assertFalse(link.sent("hello").single().getBoolean("wake"))
            assertEquals(AudioManager.MODE_NORMAL, manager.mode)
            val replay = WakeReplay(input)
            replay.play("silence") // a recorder that has just opened does not know the room yet
            replay.play("other")
            replay.play("near")
            assertEquals(WakeState.WAITING, controller.ui.value.wake)
            assertEquals(0, link.loud + link.silent)
            test(replay)
        } finally {
            controller.power(false)
            idle()
            passOnMain(1)
            DuplexAudio.debugCapture = null
            service.destroy()
        }
    }

    @Test fun `only new speech is sent after local activation`() = standbyTrial { replay ->
        hooks.onEvent(ServerEvent.ModeChanged(Mode.CONTINUOUS, "wake"))
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        replay.play("call")
        assertEquals(0, link.loud + link.silent)
        assertEquals(WakeState.TALKING, controller.ui.value.wake)
        assertEquals("continuous" to "orb_unmute", lastMode())
        replay.play("other")
        waitFor("a fresh utterance crosses the link") { link.loud > 0 }
        answered()
        context.sendBroadcast(Intent(Intent.ACTION_SCREEN_OFF))
        passOnMain(5)
        idle()
        assertEquals(WakeState.WAITING, controller.ui.value.wake)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
    }

    @Test fun `a relock without a broadcast returns to local standby`() = standbyTrial { replay ->
        replay.play("call")
        assertEquals(WakeState.TALKING, controller.ui.value.wake)
        answered()
        val bytes = link.loud + link.silent
        lockDisplay()
        replay.play("other")
        assertEquals(WakeState.WAITING, controller.ui.value.wake)
        assertEquals("idle" to "service_stop", lastMode())
        assertEquals(bytes, link.loud + link.silent)
    }

    @Test fun `a locked display keeps replies private and Stop defeats late unlock`() = standbyTrial { replay ->
        val keyguard = shadowOf(context.getSystemService(android.app.KeyguardManager::class.java))
        val power = shadowOf(context.getSystemService(android.os.PowerManager::class.java))
        lockDisplay()
        replay.play("call")
        assertEquals(WakeState.UNLOCKING, controller.ui.value.wake)
        assertEquals(0, link.loud + link.silent)
        hooks.onAudio(ByteArray(6400) { 10 })
        hooks.onEvent(ServerEvent.AssistantText("private"))
        assertEquals("", controller.ui.value.words.text)
        val manager = context.getSystemService(NotificationManager::class.java)
        val tap = manager.activeNotifications.single { it.tag == "velody_unlock" }.notification.contentIntent
        val window = Robolectric.buildActivity(io.github.yhzion.velody.wake.WakeUnlockActivity::class.java, shadowOf(tap).savedIntent).setup()
        controller.power(false)
        power.setIsInteractive(true)
        keyguard.setKeyguardLocked(false)
        window.get().dismissal.onDismissSucceeded()
        passOnMain(1)
        assertFalse(controller.ui.value.powered)
        assertFalse(link.isOnline)
        assertEquals(0, link.loud + link.silent)
        window.destroy()
    }

    @Test fun `offline detection cannot request unlock`() = standbyTrial { replay ->
        lockDisplay()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        replay.play("call")
        assertNoWake()
        assertEquals("no conversation recorder either", AudioManager.MODE_NORMAL, manager.mode)
        assertTrue(getField<Set<*>>(getField<DuplexAudio>(controller, "audio"), "openMics").isEmpty())
        goOnline()
        assertNoWake()
    }

    @Test fun `a queued detection cannot survive a link loss and reconnect`() = standbyTrial { replay ->
        lockDisplay()
        replay.play("call", drainMain = false)
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        goOnline()
        passOnMain(1)
        assertNoWake()
        replay.play("silence") // the detector rearms after 1.2 s without speech
        replay.play("call") // a fresh call still works without restarting standby
        assertEquals(WakeState.UNLOCKING, controller.ui.value.wake)
    }

    @Test fun `a call heard while connecting cannot activate the next session`() = standbyTrial { replay ->
        lockDisplay()
        link.isOnline = false
        hooks.onConnection(Connection.CONNECTING)
        replay.play("call", drainMain = false)
        goOnline()
        passOnMain(1)
        assertNoWake()
    }

    @Test fun `standby ends a way and keeps a playlist going but starts nothing new`() = standbyTrial { replay ->
        app.grantPermissions(android.Manifest.permission.ACCESS_FINE_LOCATION)
        val locations = shadowOf(context.getSystemService(LocationManager::class.java))
        locations.setLocationEnabled(true)
        locations.setProviderEnabled(LocationManager.GPS_PROVIDER, true)
        replay.play("call")
        assertEquals(WakeState.TALKING, controller.ui.value.wake)
        answered()
        hooks.onEvent(ServerEvent.Navigation(true))
        playSong()
        context.sendBroadcast(Intent(Intent.ACTION_SCREEN_OFF))
        passOnMain(5)
        idle()
        assertEquals(WakeState.WAITING, controller.ui.value.wake)
        assertTrue(controller.ui.value.navigating)

        hooks.onEvent(ServerEvent.Navigation(false)) // told once only
        val told = link.sent("location").size
        locations.simulateLocation(fix(37.6))
        passOnMain(10)
        assertFalse(controller.ui.value.navigating)
        assertEquals(told, link.sent("location").size)
        hooks.onEvent(ServerEvent.Navigation(true))
        assertFalse(controller.ui.value.navigating)

        val next = Track("t2", 200_000, "http://bridge/media/t2")
        hooks.onEvent(ServerEvent.Music("play", next, listOf(next)))
        idle()
        assertEquals("t1", controller.ui.value.music.current?.id)
        assertFalse(controller.ui.value.music.next)
        hooks.onEvent(ServerEvent.Music("queue", next, listOf(next)))
        idle()
        assertEquals("t1", controller.ui.value.music.current?.id)
        assertTrue(controller.ui.value.music.next)
    }

    @Test fun `the unlock cue keeps silent when her voice is off`() = standbyTrial { replay ->
        repeat(VoiceMode.entries.size) {
            if (controller.ui.value.voiceMode != VoiceMode.MUTED) controller.nextVoiceMode()
        }
        idle()
        assertFalse(controller.ui.value.heardNow)
        lockDisplay()
        replay.play("call")
        assertEquals(WakeState.UNLOCKING, controller.ui.value.wake)
        assertTrue("the notification still asks", notifications.activeNotifications.any { it.tag == "velody_unlock" })
        passOnMain(3_000)
        assertNull(ShadowTextToSpeech.getLastTextToSpeechInstance())
        assertTrue(ShadowToneGenerator.getPlayedTones().isEmpty())
    }

    @Test fun `another app letting go after Stop neither records nor reconnects`() = standbyTrial {
        val audio = getField<DuplexAudio>(controller, "audio")
        fun recording(vararg configs: android.media.AudioRecordingConfiguration) {
            controller.audioThread.handler.post { shadowOf(manager).setActiveRecordingConfigurations(configs.toList(), true) }
            idle()
        }
        recording(shadowOf(manager).createActiveRecordingConfiguration(4711, android.media.MediaRecorder.AudioSource.MIC, "other.recorder"))
        assertNull(getField<Any?>(audio, "localMic"))
        controller.stopFromService()
        idle()
        drainStarted()
        val connections = link.connections
        recording()
        shadowOf(controller.audioThread.looper).idleFor(Duration.ofSeconds(20))
        passOnMain(20_000)
        assertFalse(controller.ui.value.powered)
        assertNull(getField<Any?>(audio, "localMic"))
        assertTrue(getField<Set<*>>(audio, "openMics").isEmpty())
        assertEquals(connections, link.connections)
        assertEquals(0, drainStarted())
    }

    private fun assertNoWake() {
        assertEquals(WakeState.WAITING, controller.ui.value.wake)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertFalse(notifications.activeNotifications.any { it.tag == "velody_unlock" })
        assertFalse(link.sent("set_mode").any { it.optString("mode") == "continuous" })
        assertEquals(0, link.loud + link.silent)
    }

    @Test fun `standby audio stays private with the display off even across reconnect`() = standbyTrial { replay ->
        lockDisplay()
        fun files() = listOf(context.filesDir, context.cacheDir).flatMap { dir ->
            dir.walkTopDown().filter { it.isFile }.toList()
        }.toSet()
        val before = files()
        for (name in listOf("silence", "other", "near")) {
            replay.play(name)
            assertNoWake()
        }
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        goOnline()
        for (name in listOf("silence", "other", "near")) {
            replay.play(name)
            assertNoWake()
        }
        replay.play("call")
        assertEquals(WakeState.UNLOCKING, controller.ui.value.wake)
        assertEquals(0, link.loud + link.silent)
        assertEquals(emptySet<java.io.File>(), files() - before)
    }

    // ---- Teaching her his call ----

    private val ownFile get() = java.io.File(context.noBackupFilesDir, Standby.OWN_VOICE)

    private fun assertRecorderReleased() {
        val audio = getField<DuplexAudio>(controller, "audio")
        assertNull(getField<Any?>(audio, "localMic"))
        assertTrue(getField<Set<*>>(audio, "openMics").isEmpty())
    }

    private fun filesKept() = context.dataDir.walkTopDown().filter { it.isFile && it != ownFile }.toSet()

    private fun processImportance(value: Int) {
        val process = ActivityManager.RunningAppProcessInfo().apply {
            pid = android.os.Process.myPid()
            importance = value
        }
        shadowOf(context.getSystemService(ActivityManager::class.java)).setProcesses(listOf(process))
    }

    @Test fun `starting and ending a lesson leaves a song and its service alone`() {
        goOnline()
        shadowOf(context.getSystemService(android.os.PowerManager::class.java)).setIsInteractive(true)
        shadowOf(context.getSystemService(android.app.KeyguardManager::class.java)).setKeyguardLocked(false)
        processImportance(ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND)
        playSong()
        val service = Robolectric.buildService(VelodyService::class.java, requireNotNull(app.nextStartedService))
            .create().startCommand(0, 1)
        DuplexAudio.debugCapture = { Thread.sleep(5); null }
        try {
            controller.teachVoice()
            idle()
            assertEquals(WakeState.LEARNING, controller.ui.value.wake)
            controller.endLesson()
            idle()
            assertRecorderReleased()
            assertTrue(controller.ui.value.music.playing)
            assertNull(app.nextStoppedService)
            assertEquals(0, drainStarted())
        } finally {
            controller.endLesson()
            idle()
            DuplexAudio.debugCapture = null
            service.destroy()
        }
    }

    /** The microphone is his alone: a lesson needs no link, no notification permission and no service. */
    private fun lessonTrial(test: (WakeReplay) -> Unit) {
        val input = LinkedBlockingQueue<ShortArray>()
        shadowOf(context.getSystemService(android.os.PowerManager::class.java)).setIsInteractive(true)
        shadowOf(context.getSystemService(android.app.KeyguardManager::class.java)).setKeyguardLocked(false)
        processImportance(ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND)
        app.denyPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        repeat(3) { input.add(ShortArray(2400)) } // he reads what to say before he says it
        DuplexAudio.debugCapture = { input.poll(5, TimeUnit.MILLISECONDS) }
        val replay = WakeReplay(input)
        try {
            controller.teachVoice()
            idle()
            assertEquals(WakeState.LEARNING, controller.ui.value.wake)
            test(replay)
        } finally {
            controller.endLesson()
            controller.power(false)
            idle()
            passOnMain(1)
            DuplexAudio.debugCapture = null
        }
    }

    @Test fun `five good calls are his voice, and nothing else leaves the phone`() = lessonTrial { replay ->
        goOnline() // a link that could carry something
        val sent = link.sent.toList()
        assertFalse(controller.ui.value.ownVoice)
        assertEquals(VoiceLesson(), controller.ui.value.lesson)
        assertFalse("no service is needed with the app in front", isService(app.peekNextStartedService()))
        val before = filesKept()
        repeat(4) { n ->
            replay.play("call")
            assertEquals(VoiceLesson(heard = n + 1), controller.ui.value.lesson)
            assertEquals(WakeState.LEARNING, controller.ui.value.wake)
            assertFalse(ownFile.exists())
        }
        val audio = getField<DuplexAudio>(controller, "audio")
        val recorder = getField<android.media.AudioRecord>(requireNotNull(getField<Any?>(audio, "localMic")), "record")
        replay.play("call")
        assertTrue(controller.ui.value.ownVoice)
        assertEquals(WakeState.OFF, controller.ui.value.wake)
        assertNull(controller.ui.value.lesson)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertEquals(android.media.AudioRecord.STATE_UNINITIALIZED, recorder.state)
        assertRecorderReleased()
        assertEquals(OwnVoice.CALLS, OwnVoice.read(ownFile.readBytes()).calls.size)
        assertEquals("no other file of it", before, filesKept())
        assertEquals("no set_mode and nothing else is sent", sent, link.sent.toList())
        assertEquals(0, link.loud + link.silent)
    }

    @Test fun `while he teaches, the gateway, his touches and the standby buttons open nothing`() = lessonTrial { replay ->
        goOnline() // the link coming up changes nothing either
        val sent = link.sent.toList()
        replay.play("call")
        hooks.onEvent(ServerEvent.ModeChanged(Mode.CONTINUOUS, "wake"))
        hooks.onEvent(ServerEvent.ModeChanged(Mode.TAP, "report"))
        hooks.onAudio(ByteArray(6400) { 20 })
        controller.onHold()
        controller.onOrbTap()
        idle()
        assertEquals(VoiceLesson(heard = 1), controller.ui.value.lesson)
        assertEquals(WakeState.LEARNING, controller.ui.value.wake)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertEquals(sent, link.sent.toList())
        assertEquals(0, link.loud + link.silent)
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS) // or they would be refused for that alone
        controller.startResident()
        controller.listenForWake()
        assertEquals(WakeState.LEARNING, controller.ui.value.wake)
        assertFalse(controller.ui.value.resident)
    }

    @Test fun `a different phrase does not count and says so`() = lessonTrial { replay ->
        replay.play("call")
        assertEquals(VoiceLesson(heard = 1), controller.ui.value.lesson)
        replay.play("other")
        assertEquals(VoiceLesson(heard = 1, hint = LessonHint.DIFFERENT), controller.ui.value.lesson)
        assertEquals(WakeState.LEARNING, controller.ui.value.wake)
        replay.play("call")
        assertEquals(VoiceLesson(heard = 2), controller.ui.value.lesson)
    }

    @Test fun `his voice counts at once, without a restart`() = lessonTrial { replay ->
        goOnline()
        repeat(5) { replay.play("other") }
        assertTrue(controller.ui.value.ownVoice)
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        controller.listenForWake()
        val service = Robolectric.buildService(VelodyService::class.java, requireNotNull(app.nextStartedService)).create()
        try {
            service.startCommand(0, 1)
            idle()
            assertEquals(WakeState.WAITING, controller.ui.value.wake)
            replay.play("silence")
            replay.play("other")
            assertEquals(WakeState.TALKING, controller.ui.value.wake)
        } finally {
            controller.mute()
            idle()
            service.destroy()
        }
    }

    @Test fun `the resident notice does not call the microphone off while he teaches`() = standbyTrial {
        fun title() = context.getSystemService(android.app.NotificationManager::class.java).activeNotifications
            .single { it.id == 1002 }.notification.extras.getCharSequence(android.app.Notification.EXTRA_TITLE).toString()
        processImportance(ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND)
        controller.mute()
        idle()
        assertEquals("Velody is on · microphone off", title())
        controller.teachVoice()
        assertEquals(WakeState.LEARNING, controller.ui.value.wake)
        assertEquals("Learning your voice · nothing sent", title())
        controller.endLesson()
        assertEquals("Velody is on · microphone off", title())
    }

    @Test fun `a call only his own features know wakes, until it is forgotten`() = lessonTrial { replay ->
        goOnline() // after the lesson had begun without it
        repeat(5) { replay.play("other") }
        assertTrue(controller.ui.value.ownVoice)
        assertTrue(ownFile.exists())
        lateinit var again: VoiceLinkHooks
        val fresh = VoiceController(context) { h -> again = h; FakeLink(h).also { it.isOnline = true } }
        fun idleFresh() = shadowOf(fresh.audioThread.looper).idle()
        fun hear(name: String) {
            replay.queue(name)
            waitFor("local input consumed") { replay.input.isEmpty() }
            idleFresh()
            passOnMain(1)
            idleFresh()
        }
        try {
            assertTrue("known again as long as the file is there", fresh.ui.value.ownVoice)
            controller.power(false)
            idle()
            again.onConnection(Connection.ONLINE)
            again.onOpen()
            idleFresh()
            app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
            fresh.listenForWake()
            val service = Robolectric.buildService(VelodyService::class.java, requireNotNull(app.nextStartedService)).create()
            try {
                service.startCommand(0, 1)
                idleFresh()
                assertEquals(WakeState.WAITING, fresh.ui.value.wake)
                hear("silence")
                hear("other")
                assertEquals(WakeState.TALKING, fresh.ui.value.wake)
                fresh.mute()
                idleFresh()
                fresh.listenForWake()
                service.get().onStartCommand(requireNotNull(app.nextStartedService), 0, 2)
                idleFresh()
                assertEquals(WakeState.WAITING, fresh.ui.value.wake)
                fresh.forgetVoice()
                idleFresh()
                assertFalse(fresh.ui.value.ownVoice)
                assertFalse(ownFile.exists())
                hear("silence")
                hear("other")
                assertEquals("not recognised any more", WakeState.WAITING, fresh.ui.value.wake)
            } finally {
                fresh.mute()
                idleFresh()
                service.destroy()
            }
        } finally {
            fresh.stopFromService()
        }
    }

    /** A voice taught to the end stays: a lesson that is cut off writes nothing over it. */
    private fun assertLessonEnds(cut: () -> Unit) = lessonTrial { replay ->
        repeat(5) { replay.play("call") }
        val kept = ownFile.readBytes()
        assertTrue(controller.ui.value.ownVoice)
        controller.teachVoice()
        idle()
        replay.play("silence")
        repeat(2) { replay.play("other") }
        assertEquals(VoiceLesson(heard = 2), controller.ui.value.lesson)
        val audio = getField<DuplexAudio>(controller, "audio")
        val recorder = getField<android.media.AudioRecord>(requireNotNull(getField<Any?>(audio, "localMic")), "record")
        cut()
        idle()
        passOnMain(1)
        idle()
        assertEquals(WakeState.OFF, controller.ui.value.wake)
        assertNull(controller.ui.value.lesson)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertTrue("the voice he had is kept", controller.ui.value.ownVoice)
        assertArrayEquals(kept, ownFile.readBytes())
        assertEquals(android.media.AudioRecord.STATE_UNINITIALIZED, recorder.state)
        assertRecorderReleased()
        // A call afterwards is heard by nobody: the recorder is gone, so the input stays where it is
        val after = controller.ui.value
        val sent = link.sent.toList()
        replay.queue("call")
        pass(9_000)
        passOnMain(1)
        idle()
        assertFalse(replay.input.isEmpty())
        assertEquals(after, controller.ui.value)
        assertEquals(sent, link.sent.toList())
    }

    @Test fun `ending a lesson keeps the voice he had`() = assertLessonEnds { controller.endLesson() }

    @Test fun `a call heard just before the lesson ends counts for nothing`() = lessonTrial { replay ->
        repeat(4) { replay.play("call") }
        val audio = getField<DuplexAudio>(controller, "audio")
        val recorder = getField<android.media.AudioRecord>(requireNotNull(getField<Any?>(audio, "localMic")), "record")
        replay.play("call", drainMain = false) // the fifth call is on its way to the main thread
        controller.endLesson()
        passOnMain(1)
        idle()
        assertEquals(WakeState.OFF, controller.ui.value.wake)
        assertNull(controller.ui.value.lesson)
        assertFalse(controller.ui.value.ownVoice)
        assertFalse(ownFile.exists())
        assertEquals(android.media.AudioRecord.STATE_UNINITIALIZED, recorder.state)
        assertRecorderReleased()
    }

    @Test fun `mute ends a lesson`() = assertLessonEnds { controller.mute() }

    @Test fun `the mute button ends a lesson`() = assertLessonEnds { controller.toggleMute() }

    @Test fun `Stop ends a lesson`() = assertLessonEnds { controller.stopFromService() }

    @Test fun `the screen going off ends a lesson`() = assertLessonEnds {
        context.sendBroadcast(Intent(Intent.ACTION_SCREEN_OFF))
        passOnMain(5)
    }

    @Test fun `losing the microphone permission ends a lesson`() = assertLessonEnds {
        app.denyPermissions(android.Manifest.permission.RECORD_AUDIO)
        controller.onPermissionsChanged()
    }

    @Test fun `another server ends a lesson`() = assertLessonEnds {
        controller.updateSettings(controller.ui.value.settings.copy(serverHost = "other.example"))
    }

    @Test fun `a recorder that fails ends a lesson`() = assertLessonEnds { standby.failure() }

    @Test fun `a call coming in ends a lesson`() = assertLessonEnds { manager.mode = AudioManager.MODE_IN_CALL }

    @Test fun `a call coming in does not end the wait for his call`() = standbyTrial {
        val before = controller.ui.value
        manager.mode = AudioManager.MODE_IN_CALL
        idle()
        passOnMain(5)
        idle()
        assertRecorderReleased()
        assertEquals(WakeState.WAITING, controller.ui.value.wake)
        assertEquals(before.error, controller.ui.value.error)
        assertNull(controller.ui.value.lessonProblem)
    }

    @Test fun `the notice of a song tells of the lesson too`() = standbyTrial {
        fun title() = context.getSystemService(android.app.NotificationManager::class.java).activeNotifications
            .single { it.id == 1001 }.notification.extras.getCharSequence(android.app.Notification.EXTRA_TITLE).toString()
        processImportance(ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND)
        controller.mute()
        idle()
        playSong()
        val service = Robolectric.buildService(VelodyService::class.java, requireNotNull(app.nextStartedService))
            .create().startCommand(0, 1)
        try {
            controller.teachVoice()
            passOnMain(1)
            assertEquals("Learning your voice · nothing sent", title())
            controller.endLesson()
            passOnMain(1)
            assertEquals("Velody is playing music", title())
        } finally {
            service.destroy()
        }
    }

    @Test fun `a microphone in use ends a lesson and says so`() {
        manager.mode = AudioManager.MODE_IN_CALL
        lessonTrial {
            passOnMain(1)
            idle()
            assertEquals(WakeState.OFF, controller.ui.value.wake)
            assertNull(controller.ui.value.lesson)
            assertEquals("The microphone is unavailable. Try again.", controller.ui.value.lessonProblem)
            assertRecorderReleased()
        }
    }

    @Test fun `why a lesson failed is not told any longer than it matters`() {
        manager.mode = AudioManager.MODE_IN_CALL
        lessonTrial {
            app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
            for (next in listOf(controller::forgetVoice, controller::startResident, controller::listenForWake)) {
                controller.teachVoice()
                idle()
                passOnMain(1)
                assertEquals("The microphone is unavailable. Try again.", controller.ui.value.lessonProblem)
                next()
                idle()
                assertNull(next.name, controller.ui.value.lessonProblem)
                controller.mute()
                idle()
            }
            controller.voiceKept(false)
            assertEquals("Your voice could not be saved. Try again.", controller.ui.value.lessonProblem)
            controller.voiceKept(true)
            assertNull(controller.ui.value.lessonProblem)
        }
    }

    @Test fun `a lesson nobody speaks in ends after a minute`() = lessonTrial {
        passOnMain(59_000)
        assertEquals(WakeState.LEARNING, controller.ui.value.wake)
        passOnMain(2_000)
        assertEquals(WakeState.OFF, controller.ui.value.wake)
        idle()
        assertRecorderReleased()
    }

    @Test fun `a minute without a good call ends a lesson`() = lessonTrial { replay ->
        passOnMain(50_000)
        assertEquals(WakeState.LEARNING, controller.ui.value.wake)
        replay.play("call")
        passOnMain(50_000) // the good call began the minute again
        assertEquals(VoiceLesson(heard = 1), controller.ui.value.lesson)
        assertEquals(WakeState.LEARNING, controller.ui.value.wake)
        replay.play("other")
        assertEquals(VoiceLesson(heard = 1, hint = LessonHint.DIFFERENT), controller.ui.value.lesson)
        passOnMain(11_000)
        assertEquals(WakeState.OFF, controller.ui.value.wake)
        assertNull(controller.ui.value.lesson)
        idle()
        assertRecorderReleased()
    }

    @Test fun `a lesson is refused unless he is muted, in front, unlocked and allowed the microphone`() {
        goOnline()
        shadowOf(context.getSystemService(android.os.PowerManager::class.java)).setIsInteractive(true)
        shadowOf(context.getSystemService(android.app.KeyguardManager::class.java)).setKeyguardLocked(false)
        processImportance(ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND)
        fun refused() {
            val wake = controller.ui.value.wake
            val mode = controller.ui.value.mode
            controller.teachVoice()
            assertNull(controller.ui.value.lesson)
            assertEquals(wake, controller.ui.value.wake)
            assertEquals(mode, controller.ui.value.mode)
        }
        controller.toggleMute()
        idle()
        assertEquals(Mode.CONTINUOUS, controller.ui.value.mode)
        refused()
        controller.toggleMute()
        answered()
        hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        controller.listenForWake()
        assertEquals(WakeState.WAITING, controller.ui.value.wake)
        refused()
        controller.mute()
        answered()
        lockDisplay()
        refused()
        shadowOf(context.getSystemService(android.os.PowerManager::class.java)).setIsInteractive(true)
        shadowOf(context.getSystemService(android.app.KeyguardManager::class.java)).setKeyguardLocked(false)
        processImportance(ActivityManager.RunningAppProcessInfo.IMPORTANCE_BACKGROUND)
        refused()
        processImportance(ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND)
        app.denyPermissions(android.Manifest.permission.RECORD_AUDIO)
        refused()
    }

    @Test fun `a file of his voice that cannot be read is no voice and goes`() {
        ownFile.parentFile.mkdirs()
        for (broken in listOf(ByteArray(0), "not a voice".toByteArray())) {
            ownFile.writeBytes(broken)
            val fresh = VoiceController(context) { FakeLink(it) }
            assertFalse(fresh.ui.value.ownVoice)
            assertFalse(ownFile.exists())
            fresh.stopFromService()
        }
    }

    private fun assertStandbyCutoff(replay: WakeReplay, powered: Boolean, cut: () -> Unit) {
        val audio = getField<DuplexAudio>(controller, "audio")
        val recorder = getField<android.media.AudioRecord>(requireNotNull(getField<Any?>(audio, "localMic")), "record")
        cut()
        idle()
        passOnMain(1)
        idle()
        assertEquals(powered, controller.ui.value.powered)
        assertEquals(WakeState.OFF, controller.ui.value.wake)
        val before = controller.ui.value
        val sent = link.sent.toList()
        replay.queue("call") // marked input arrives after the capture and main queues have drained
        pass(9_000)
        passOnMain(1)
        idle()
        assertFalse(replay.input.isEmpty())
        assertEquals(before, controller.ui.value)
        assertEquals(sent, link.sent.toList())
        assertEquals(0, link.loud + link.silent)
        assertEquals(android.media.AudioRecord.STATE_UNINITIALIZED, recorder.state)
        assertNull(getField<Any?>(audio, "localMic"))
        assertTrue(getField<Set<*>>(audio, "openMics").isEmpty())
    }

    @Test fun `Stop closes the waiting microphone before the next call`() = standbyTrial { replay ->
        assertStandbyCutoff(replay, powered = false) { controller.stopFromService() }
    }

    @Test fun `mute closes the waiting microphone before the next call`() = standbyTrial { replay ->
        assertStandbyCutoff(replay, powered = true) { controller.mute() }
    }

    @Test fun `permission loss closes the waiting microphone before the next call`() = standbyTrial { replay ->
        assertStandbyCutoff(replay, powered = false) {
            app.denyPermissions(android.Manifest.permission.RECORD_AUDIO)
            controller.onPermissionsChanged()
        }
    }

    @Test fun `a wake grant expires while waiting to enter the controller`() = standbyTrial { replay ->
        val power = shadowOf(context.getSystemService(android.os.PowerManager::class.java))
        power.setIsInteractive(false)
        replay.play("call")
        assertEquals(WakeState.UNLOCKING, controller.ui.value.wake)
        val token = requireNotNull(getField<Any?>(standby, "attempt"))
        power.setIsInteractive(true)
        val until = SystemClock.elapsedRealtime() + 1
        val finish = synchronized(controller) {
            Thread { controller.finishWake(token, true, until) }.apply {
                start()
                awaitControllerMonitor(this)
            }.also { ShadowSystemClock.advanceBy(Duration.ofMillis(2)) }
        }
        finish.join(5_000)
        assertFalse(finish.isAlive)
        assertEquals(WakeState.WAITING, controller.ui.value.wake)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertFalse(link.sent("set_mode").any { it.optString("mode") == "continuous" })
        passOnMain(20_000) // retire the unlock UI; the direct finish call bypassed its callback
    }

    @Test fun `mute just after wake failure never asks to capture`() = standbyTrial {
        standby.failure()
        passOnMain(1)
        idle()
        assertEquals("Wake detection unavailable. Start it again in settings.", controller.ui.value.error)
        val sent = link.sent.toList()
        assertEquals(0, drainStarted())
        controller.mute()
        passOnMain(1)
        idle()
        assertEquals(0, drainStarted())
        assertEquals(sent, link.sent.toList())
        assertEquals(WakeState.OFF, controller.ui.value.wake)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    private fun awaitControllerMonitor(thread: Thread) {
        val limit = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        fun waits() = thread.state == Thread.State.BLOCKED &&
            thread.stackTrace.firstOrNull()?.className == VoiceController::class.java.name
        while (!waits() && System.nanoTime() < limit) Thread.yield()
        assertTrue("waiting for the controller: ${thread.stackTrace.firstOrNull()}", waits())
    }

    @Test fun `a song ending during standby entry keeps the local microphone promotion`() {
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        shadowOf(context.getSystemService(android.os.PowerManager::class.java)).setIsInteractive(true)
        goOnline()
        playSong()
        drainStarted()
        assertTrue(controller.ui.value.music.current != null)
        synchronized(controller) {
            controller.music("stop")
            awaitControllerMonitor(controller.audioThread.looper.thread)
            assertNull(controller.ui.value.music.current)
            controller.listenForWake()
        }
        idle()
        var start = requireNotNull(app.nextStartedService)
        while (true) start = app.nextStartedService ?: break
        val service = Robolectric.buildService(VelodyService::class.java, start).create()
        try {
            service.startCommand(0, 1)
            idle()
            assertEquals(WakeState.WAITING, controller.ui.value.wake)
            assertNotNull(getField<Any?>(getField<DuplexAudio>(controller, "audio"), "localMic"))
            assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        } finally {
            controller.stopFromService()
            idle()
            service.destroy()
        }
    }

    @Test fun `mute and toggleMute revoke screen task access and idle cannot grant it`() = withPhoneTasks {
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        goOnline()
        controller.startResident()
        for (mute in listOf(controller::mute, controller::toggleMute)) {
            controller.allowPhoneTasks(true)
            assertTrue(controller.ui.value.phoneAccess)
            mute()
            assertEquals(Mode.IDLE, controller.ui.value.mode)
            assertFalse(controller.ui.value.phoneAccess)
            controller.allowPhoneTasks(true)
            assertFalse(controller.ui.value.phoneAccess)
            controller.toggleMute()
        }
        for (asked in link.sent("set_mode")) { // the gateway answers all of them, in order
            hooks.onEvent(ServerEvent.ModeChanged(Mode.of(asked.getString("mode")), asked.getString("reason")))
        }
        assertEquals(Mode.CONTINUOUS, controller.ui.value.mode)
        controller.allowPhoneTasks(true)
        assertTrue(controller.ui.value.phoneAccess)
        hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        assertFalse(controller.ui.value.phoneAccess)
    }

    @Test fun `a muted resident can hear a foreground report but cannot be unmuted by the gateway`() = standbyTrial { replay ->
        controller.mute()
        answered()
        val process = ActivityManager.RunningAppProcessInfo().apply { pid = android.os.Process.myPid() }
        val activityManager = shadowOf(context.getSystemService(ActivityManager::class.java))
        fun importance(value: Int) {
            process.importance = value
            activityManager.setProcesses(listOf(process))
        }
        val report = ServerEvent.ModeChanged(Mode.TAP, "report")
        importance(ActivityManager.RunningAppProcessInfo.IMPORTANCE_BACKGROUND)
        drainStarted()
        hooks.onEvent(report)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertEquals(0, drainStarted())
        importance(ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND)
        hooks.onEvent(ServerEvent.ModeChanged(Mode.CONTINUOUS, "wake"))
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertEquals(0, drainStarted())
        hooks.onEvent(report)
        assertEquals(Mode.TAP, controller.ui.value.mode)
        val start = requireNotNull(app.nextStartedService)
        val service = Robolectric.buildService(VelodyService::class.java, start).create()
        val played = AtomicInteger()
        DuplexAudio.debugPlaybackTap = { samples, count ->
            if ((0 until count).any { samples[it] == 5140.toShort() }) played.incrementAndGet()
        }
        try {
            service.startCommand(0, 1)
            idle()
            hooks.onEvent(ServerEvent.ModeChanged(Mode.CONTINUOUS, "wake"))
            assertEquals(Mode.TAP, controller.ui.value.mode)
            repeat(5) { replay.input.add(ShortArray(2400) { 5_000 }) }
            repeat(4) { hooks.onAudio(ByteArray(6400) { 20 }) }
            waitFor("the report plays and only silence goes back") { played.get() > 0 && link.silent > 0 }
            assertEquals(0, link.loud)
        } finally {
            DuplexAudio.debugPlaybackTap = null
            controller.stopFromService()
            idle()
            service.destroy()
        }
    }

    @Test fun `an active resident notice follows loss and recovery of the link`() {
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        goOnline()
        controller.startResident()
        val service = Robolectric.buildService(VelodyService::class.java, requireNotNull(app.nextStartedService))
            .create().startCommand(0, 1)
        fun title() = notifications.activeNotifications.single().notification.extras.getCharSequence(Notification.EXTRA_TITLE)
            .toString()
        try {
            assertEquals("Talking with Velody", title())
            link.isOnline = false
            hooks.onConnection(Connection.OFFLINE)
            passOnMain(1)
            assertEquals("Reconnecting · no voice sent", title())
            goOnline()
            passOnMain(1)
            assertEquals("Talking with Velody", title())

            playSong()
            controller.mute()
            var n = 1
            while (true) service.get().onStartCommand(app.nextStartedService ?: break, 0, ++n)
            assertEquals("Velody is playing music", title())
            link.isOnline = false
            hooks.onConnection(Connection.OFFLINE)
            passOnMain(1)
            assertEquals("a song is no conversation", "Velody is playing music", title())
        } finally {
            controller.stopFromService()
            idle()
            service.destroy()
        }
    }

    @Test
    fun residentNeedsExplicitConsentAndPromotionBeforeItCanListen() {
        goOnline()
        app.denyPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        controller.startResident()
        idle()
        assertFalse(controller.ui.value.resident)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        controller.onPermissionsChanged()
        assertFalse(controller.ui.value.resident)
        controller.startResident()
        idle()
        val start = requireNotNull(app.nextStartedService)
        assertTrue(isService(start))
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        val service = Robolectric.buildService(VelodyService::class.java, start).create().startCommand(0, 1)
        idle()
        assertTrue(controller.ui.value.resident)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        controller.toggleMute()
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertTrue(controller.ui.value.resident)
        val nm = context.getSystemService(NotificationManager::class.java)
        val notice = nm.activeNotifications.single { it.notification.extras.getCharSequence(Notification.EXTRA_TITLE).toString() == "Velody is on · microphone off" }
        val stop = notice.notification.actions.single().actionIntent
        io.github.yhzion.velody.VelodyRuntime.instance = controller
        try {
            stop.send()
            passOnMain(5)
            assertFalse(controller.ui.value.powered)
            assertFalse(controller.ui.value.resident)
            assertFalse(link.isOnline)
            controller.power(true)
            goOnline()
            stop.send()
            passOnMain(5)
            assertTrue(controller.ui.value.powered)
            assertFalse(controller.ui.value.resident)
        } finally {
            io.github.yhzion.velody.VelodyRuntime.instance = null
            service.destroy()
        }
    }

    @Test
    fun notificationAccessLostDuringStartupStopsTheSession() {
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        goOnline()
        controller.startResident()
        val start = requireNotNull(app.nextStartedService)
        app.denyPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        val service = Robolectric.buildService(VelodyService::class.java, start).create().startCommand(0, 1)
        idle()
        assertFalse(controller.ui.value.powered)
        assertFalse(link.isOnline)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        service.destroy()
    }

    @Test
    fun coldNotificationStopPersistsWithoutOpeningTheVoiceLink() {
        app.grantPermissions(android.Manifest.permission.POST_NOTIFICATIONS)
        goOnline()
        controller.startResident()
        val start = requireNotNull(app.nextStartedService)
        val service = Robolectric.buildService(VelodyService::class.java, start).create().startCommand(0, 1)
        val stop = shadowOf(service.get()).lastForegroundNotification.actions.single().actionIntent
        assertNull(io.github.yhzion.velody.VelodyRuntime.instance)
        stop.send()
        passOnMain(5)
        assertNull(io.github.yhzion.velody.VelodyRuntime.instance)
        val restarted = VoiceController(context) { FakeLink(it).also { next -> link = next } }
        assertFalse(restarted.ui.value.powered)
        assertEquals(0, link.connections)
        service.destroy()
    }

    @Test
    fun powerOffSurvivesRestartAndLateCallbacks() {
        goOnline()
        controller.toggleMute()
        playSong()
        controller.power(false)
        idle()
        val afterOff = link.sent.size
        hooks.onEvent(ServerEvent.Music("play", Track("late", 2000, "http://bridge/media/late"), emptyList()))
        hooks.onOpen()
        controller.onHold()
        controller.onRelease()
        controller.video(true)
        controller.requestModels()
        controller.music("resume")
        controller.onPermissionsChanged()
        idle()
        assertFalse(link.isOnline)
        assertEquals(afterOff, link.sent.size)
        assertTrue(link.sent("location").last().getBoolean("off"))
        assertNull(controller.ui.value.music.current)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertFalse(controller.ui.value.powered)
        val restarted = VoiceController(context) { FakeLink(it).also { fresh -> link = fresh } }
        assertFalse(restarted.ui.value.powered)
        assertEquals(0, link.connections)
        restarted.power(true)
        assertEquals(1, link.connections)
        assertTrue(restarted.ui.value.powered)
        restarted.stopFromService()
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
        answered()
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
            answered()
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
            answered()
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
    fun onlyAudibleSpeechTurnsDownTheSong() {
        goOnline()
        val song = playSong()
        val audio = org.robolectric.util.ReflectionHelpers.getField<DuplexAudio>(controller, "audio")
        org.robolectric.util.ReflectionHelpers.setField(audio, "voiceLevel", 1f)
        pass(500)
        assertEquals(0.25f, song.leftVolume)
        controller.nextVoiceMode() // a headset only, and there is none
        idle()
        assertEquals(1f, song.leftVolume)
        pass(500)
        assertEquals(1f, song.leftVolume)
        controller.nextVoiceMode() // muted
        controller.nextVoiceMode() // always
        idle()
        assertEquals(0.25f, song.leftVolume)
        controller.music("stop")
    }

    @Test
    fun aSongHeAskedForIsNotPlayedLow() {
        goOnline()
        controller.onHold()
        idle()
        letGo()
        val song = playSong() // the answer to his turn; checks the volume a second after it began
        hooks.onEvent(ServerEvent.UserText("노래 틀어 줘", 1)) // the corrected words come late
        idle()
        assertEquals(1f, song.leftVolume)
    }

    @Test
    fun aSongThatStartsWhileHeHoldsTheScreenStaysLowUntilThatTurnIsOver() {
        goOnline()
        controller.onHold()
        answered()
        val song = playSong() // he asked for it before, and is saying something new now
        assertEquals("not over his words", 0.15f, song.leftVolume)
        letGo()
        hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        pass(1_100)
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
