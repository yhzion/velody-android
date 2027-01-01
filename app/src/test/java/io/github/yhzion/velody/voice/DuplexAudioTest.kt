package io.github.yhzion.velody.voice

import android.bluetooth.BluetoothClass
import android.bluetooth.BluetoothManager
import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.AudioEffect
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.After
import org.junit.Before
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.AudioDeviceInfoBuilder
import org.robolectric.shadows.ShadowLog
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadow.api.Shadow
import org.robolectric.util.ReflectionHelpers
import java.time.Duration
import org.robolectric.util.ReflectionHelpers.ClassParameter.from

/** The canceller's native side, which Robolectric lacks: switching it on succeeds. */
@Implements(AudioEffect::class)
open class ShadowAudioEffectSwitch {
    companion object {
        var switchesOn = true // whether the phone lets the canceller be switched on
    }

    @Implementation
    fun setEnabled(enabled: Boolean): Int = if (switchesOn) AudioEffect.SUCCESS else AudioEffect.ERROR
}

/** The phone has an echo canceller, as the Fold8 does. */
@Implements(AcousticEchoCanceler::class)
class ShadowEchoCanceler : ShadowAudioEffectSwitch() {
    companion object {
        @JvmStatic
        @Implementation
        fun isAvailable(): Boolean = true

        /** The real one is built by native code; Robolectric has none, so the canceller is an empty instance. */
        @JvmStatic
        @Implementation
        fun create(audioSession: Int): AcousticEchoCanceler? = Shadow.newInstanceOf(AcousticEchoCanceler::class.java)
    }
}

private var lastAddress = 0

/** A Bluetooth output whose device says it is [deviceClass], or says nothing. */
internal fun bluetooth(type: Int, deviceClass: Int?): AudioDeviceInfo {
    val address = "00:11:22:33:44:%02X".format(lastAddress++ and 0xFF)
    val adapter = ApplicationProvider.getApplicationContext<Context>().getSystemService(BluetoothManager::class.java).adapter
    val stated = deviceClass?.let { ReflectionHelpers.callConstructor(BluetoothClass::class.java, from(Int::class.javaPrimitiveType, it)) }
    shadowOf(adapter.getRemoteDevice(address)).setBluetoothClass(stated)
    return AudioDeviceInfoBuilder.newBuilder().setType(type).build().also {
        val port = ReflectionHelpers.getField<Any>(it, "mPort")
        ReflectionHelpers.setField(port, "mAddress", address)
        ReflectionHelpers.setField(port, "mRole", 2) // an output, as AudioDeviceInfo.isSink reads it
    }
}

@Implements(android.media.AudioTrack::class)
class VoiceTrackVolume : org.robolectric.shadows.ShadowAudioTrack() {
    companion object {
        val events = mutableListOf<String>()
    }

    private var gain = Float.NaN

    @Implementation
    fun setVolume(gain: Float): Int {
        this.gain = gain
        events.add("gain=$gain")
        return android.media.AudioTrack.SUCCESS
    }

    @Implementation
    public override fun play() {
        events.add("play")
        super.play()
    }

    @Volatile var routed: AudioDeviceInfo? = null
    @Volatile var onWrite: ((ShortArray) -> Unit)? = null
    @Volatile var afterPartial: (() -> Unit)? = null
    val writes = java.util.concurrent.CopyOnWriteArrayList<String>()

    @Implementation
    public override fun getRoutedDevice(): AudioDeviceInfo? = routed

    @Implementation
    fun write(data: ShortArray, offset: Int, size: Int): Int = write(data, offset, size, android.media.AudioTrack.WRITE_BLOCKING)

    @Implementation
    fun write(data: ShortArray, offset: Int, size: Int, mode: Int): Int {
        val after = afterPartial
        afterPartial = null
        val accepted = if (after == null) size else size / 2
        onWrite?.invoke(data.copyOfRange(offset, offset + accepted))
        val sound = (offset until offset + accepted).any { data[it].toInt() != 0 }
        writes.add(if (sound) "sound@$gain" else "silence")
        after?.invoke()
        return accepted
    }
}

/** The real audio path of [DuplexAudio] on Robolectric: the call audio mode of a conversation and what the phone tells the gateway. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [WatchedAudioManager::class, ShadowEchoCanceler::class, ShadowAudioEffectSwitch::class])
class DuplexAudioTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val shadow get() = shadowOf(context.getSystemService(Context.AUDIO_SERVICE) as AudioManager)
    private val manager get() = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val told = mutableListOf<Boolean>()
    private val inUse = mutableListOf<AudioInUse>()


    @Before
    fun up() {
        ShadowLog.stream = System.out
        told.clear()
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).grantPermissions(android.Manifest.permission.RECORD_AUDIO)
    }

    private val thread = AudioThread()

    private fun idle() = shadowOf(thread.looper).idle()

    /** Asks for [mode] and waits until the audio thread is there. */
    private fun DuplexAudio.switch(mode: CaptureMode) {
        setCaptureMode(mode)
        idle()
    }

    private fun DuplexAudio.hear(mode: Int) {
        onAudioModeChanged(mode)
        idle()
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun voiceMuteAppliesDuringPlaybackAndBeforeTheNextTrackPlays() {
        val audio = audio()
        val events = VoiceTrackVolume.events
        events.clear()
        audio.switch(CaptureMode.FULL)
        audio.setVoiceMode(VoiceMode.MUTED)
        idle()
        assertEquals(listOf("gain=1.0", "play", "gain=0.0"), events)
        audio.switch(CaptureMode.OFF)
        events.clear()
        audio.switch(CaptureMode.FULL)
        audio.setVoiceMode(VoiceMode.ALWAYS)
        idle()
        assertEquals(listOf("gain=0.0", "play", "gain=1.0"), events)
    }

    private val opened = mutableListOf<DuplexAudio>()

    /** A recorder that is left running reads on through the tests after this one. */
    @After
    fun down() = opened.forEach { it.switch(CaptureMode.OFF) }

    private fun audio(): DuplexAudio = DuplexAudio(context, thread).also {
        opened.add(it)
        idle()
        it.listener = object : DuplexAudio.Listener {
            override fun onAudioInUse(now: AudioInUse) {
                told.add(now.cancelsEcho)
                inUse.add(now)
            }

            override fun onCapture(samples: ShortArray) {}

            override fun onLevels(micLevel: Float, micWave: FloatArray, voiceLevel: Float, voiceWave: FloatArray) {}
        }
    }

    @Test
    fun anExchangeThatTheGatewayOpensKeepsTheReferenceThePhoneDeclared() {
        val audio = audio()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertTrue("hello declares the reference a conversation has, not the mode of this moment", audio.declaredEchoReference)
        audio.switch(CaptureMode.MUTED) // the gateway opens it for a report; he is not heard
        assertTrue("its session really cancels", audio.cancelsEcho)
        audio.switch(CaptureMode.FULL) // he holds the screen and speaks
        assertTrue(audio.cancelsEcho)
        assertEquals("one session, told once", listOf(true), told)
        audio.switch(CaptureMode.OFF)
        assertEquals(listOf(true, false), told)
    }

    @Test
    fun theCallAudioModeIsEnteredOncePerConversationAndLeftWhenTheLinkOrTheConversationEnds() {
        val audio = audio()
        val normal = manager.mode
        audio.switch(CaptureMode.FULL)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        repeat(20) { audio.enqueuePlayback(ByteArray(4800) { 1 }) } // her voice, frame after frame
        audio.switch(CaptureMode.FULL) // he unmutes the microphone in an exchange that is open
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        audio.switch(CaptureMode.OFF) // the link is lost, or the conversation ends
        assertEquals(normal, manager.mode)
        assertFalse(audio.cancelsEcho)
        assertEquals(listOf(true, false), told)
    }

    /** The phone's own speaker as a route, as the system lists it. */
    private fun speaker() = AudioDeviceInfoBuilder.newBuilder().setType(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER).build()

    @Test
    fun theRouteVelodyAskedForIsGivenBackAfterAPhoneCallWhetherTheConversationGoesOnOrEnded() {
        val audio = audio()
        shadow.addAvailableCommunicationDevice(speaker(), true)
        audio.switch(CaptureMode.FULL)
        assertEquals("the conversation routes through the speaker", AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
        manager.mode = AudioManager.MODE_IN_CALL
        audio.hear(AudioManager.MODE_IN_CALL)
        manager.mode = AudioManager.MODE_IN_COMMUNICATION // the call ends; the conversation goes on
        audio.hear(AudioManager.MODE_IN_COMMUNICATION)
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
        audio.switch(CaptureMode.OFF)
        settle()
        assertNull("the route is given back with the conversation", manager.communicationDevice)

        audio.switch(CaptureMode.FULL)
        manager.mode = AudioManager.MODE_IN_CALL
        audio.hear(AudioManager.MODE_IN_CALL)
        audio.switch(CaptureMode.OFF) // the conversation ends during the call
        manager.mode = AudioManager.MODE_IN_COMMUNICATION
        audio.hear(AudioManager.MODE_IN_COMMUNICATION)
        settle()
        assertNull("and after a call that outlived the conversation", manager.communicationDevice)
    }

    /** Without a device in the call audio mode the phone plays everything, a song too, through the earpiece. */
    @Test
    fun aConversationThatEndsLeavesTheCallAudioModeBeforeItGivesItsRouteBack() {
        val audio = audio()
        shadow.addAvailableCommunicationDevice(speaker(), true)
        audio.switch(CaptureMode.FULL)
        audio.switch(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertEquals("not before the mode has changed", AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
        audio.switch(CaptureMode.FULL) // he speaks again at once
        settle()
        assertEquals("the new conversation keeps its route", AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
        audio.switch(CaptureMode.OFF)
        settle()
        assertNull(manager.communicationDevice)
    }

    @Test
    fun aCancellerThatCannotBeSwitchedOnIsNoReference() {
        ShadowAudioEffectSwitch.switchesOn = false
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertFalse("it does not cancel", audio.cancelsEcho)
        assertEquals("and the gateway is told so", listOf(false), told)
        audio.switch(CaptureMode.OFF)
        ShadowAudioEffectSwitch.switchesOn = true
    }

    @Test
    fun aPhoneCallTakesTheAudioModeAndAnOpenConversationGetsItBackAfterwards() {
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        assertTrue(audio.inCallMode)
        manager.mode = AudioManager.MODE_RINGTONE // as telephony does it: it takes the audio mode from Velody
        audio.hear(AudioManager.MODE_RINGTONE)
        manager.mode = AudioManager.MODE_IN_CALL
        audio.hear(AudioManager.MODE_IN_CALL)
        assertFalse("given up for the call", audio.inCallMode)
        assertTrue("and still listening for the call to end", audio.hearsAudioModes)
        assertEquals(AudioManager.MODE_IN_CALL, manager.mode) // Velody puts nothing of its own back over the call
        manager.mode = AudioManager.MODE_IN_COMMUNICATION // the call is over; the system returns to our own request
        audio.hear(AudioManager.MODE_IN_COMMUNICATION)
        assertTrue("the conversation that is still open is a call again", audio.inCallMode)
        audio.switch(CaptureMode.OFF)
        assertFalse("nothing listens once no conversation is open", audio.hearsAudioModes)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aConversationThatEndsDuringAPhoneCallLeavesNothingBehindAfterwards() {
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        manager.mode = AudioManager.MODE_IN_CALL
        audio.hear(AudioManager.MODE_IN_CALL)
        audio.switch(CaptureMode.OFF) // the link drops, or the boss goes idle, while the call lasts
        assertFalse(audio.inCallMode)
        manager.mode = AudioManager.MODE_IN_COMMUNICATION // the system would hand the mode back to a session that is gone
        audio.hear(AudioManager.MODE_IN_COMMUNICATION)
        assertFalse(audio.inCallMode)
        assertEquals("the phone is a normal phone again", AudioManager.MODE_NORMAL, manager.mode)
    }

    /** The boss's Sony SRS-XB20 as his phone lists it: a hands-free device, and the output the music plays on. */
    private fun connectBluetooth(deviceClass: Int?, calls: Boolean = true) {
        shadow.addAvailableCommunicationDevice(speaker(), false)
        if (calls) shadow.addAvailableCommunicationDevice(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, deviceClass), false)
        shadow.setOutputDevices(listOf(speaker(), bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, deviceClass)))
    }

    @Test
    fun aBluetoothLoudspeakerKeepsTheMusicAndThePhoneListensWithItsOwnMicrophone() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val audio = audio()
        assertFalse("hello promises no canceller", audio.declaredEchoReference)
        audio.switch(CaptureMode.FULL)
        assertNull("its call link is never asked for", manager.communicationDevice)
        assertEquals("the call audio mode would take the music off it", AudioManager.MODE_NORMAL, manager.mode)
        assertFalse(audio.inCallMode)
        assertEquals(listOf(AudioInUse(false, "builtin_mic", "bt_a2dp")), inUse)
        audio.switch(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aBluetoothHeadsetIsAskedForItsMicrophoneAndThePhonesOwnListensUntilItIsThere() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET)
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        assertEquals(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, manager.communicationDevice?.type)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertEquals("its link never stands here", listOf(AudioInUse(true, "builtin_mic", "bt_sco")), inUse)
        audio.switch(CaptureMode.OFF)
        settle()
        assertNull(manager.communicationDevice)
    }

    @Test
    fun aBluetoothDeviceThatDoesNotSayWhatItIsIsTakenForALoudspeaker() {
        connectBluetooth(null)
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        assertNull(manager.communicationDevice)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    private fun settle() = shadowOf(thread.looper).idleFor(Duration.ofSeconds(1))

    /** The loudspeaker goes: Android takes its calls and its music from the list. */
    private fun switchBluetoothOff() {
        shadow.setAvailableCommunicationDevices(listOf(speaker()))
        shadow.getDevices(AudioManager.GET_DEVICES_OUTPUTS).filter { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP }
            .forEach { shadow.removeOutputDevice(it, true) }
    }

    @Test
    fun aLoudspeakerSwitchedOffDuringAConversationLeavesItToThePhoneAndItsCanceller() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        settle()
        inUse.clear()
        switchBluetoothOff()
        settle()
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
        assertEquals("told once, with no moment of nothing", listOf(AudioInUse(true, "builtin_mic", "builtin_speaker")), inUse)
        audio.switch(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aHeadsetPutOnDuringAConversationTakesOverFromTheLoudspeaker() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        settle()
        switchBluetoothOff() // the headset takes the music, then the calls
        val worn = BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET
        shadow.addOutputDevice(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, worn), true)
        val calls = bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, worn)
        shadow.addAvailableCommunicationDevice(calls, true)
        shadow.addOutputDevice(calls, true)
        settle()
        assertEquals(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, manager.communicationDevice?.type)
        assertEquals("the phone's microphone until the headset's delivers", AudioInUse(true, "builtin_mic", "bt_sco"), inUse.last())
    }

    @Test
    fun aLoudspeakerSwitchedOnDuringAConversationGetsTheMusicBack() {
        shadow.addAvailableCommunicationDevice(speaker(), false)
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        shadow.addOutputDevice(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER), true)
        settle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertNull(manager.communicationDevice)
        assertEquals(AudioInUse(false, "builtin_mic", "bt_a2dp"), inUse.last())
    }

    @Test
    fun aPhoneCallDuringALoudspeakerConversationIsLeftAloneAndTheRouteIsChosenAnewAfterIt() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        settle()
        manager.mode = AudioManager.MODE_IN_CALL
        audio.hear(AudioManager.MODE_IN_CALL)
        switchBluetoothOff() // the loudspeaker goes during the call
        settle()
        assertEquals("nothing of ours over the call", AudioManager.MODE_IN_CALL, manager.mode)
        manager.mode = AudioManager.MODE_NORMAL
        audio.hear(AudioManager.MODE_NORMAL)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertEquals(AudioInUse(true, "builtin_mic", "builtin_speaker"), inUse.last())
        audio.switch(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun herVoiceFromALoudspeakerDoesNotReachTheGatewayAndHisVoiceBeforeAndAfterDoes() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val heard = java.util.concurrent.ConcurrentLinkedQueue<Boolean>()
        val audio = DuplexAudio(context, thread)
        audio.listener = object : DuplexAudio.Listener {
            override fun onCapture(samples: ShortArray) {
                heard.add(samples.any { it.toInt() != 0 })
            }

            override fun onLevels(micLevel: Float, micWave: FloatArray, voiceLevel: Float, voiceWave: FloatArray) {}
        }
        fun waitFor(loud: Boolean) {
            heard.clear()
            val until = System.nanoTime() + 5_000_000_000
            while (loud !in heard && System.nanoTime() < until) Thread.sleep(20)
            assertTrue("the gateway hears ${if (loud) "him" else "silence"}", loud in heard)
        }
        DuplexAudio.debugCapture = { Thread.sleep(100); ShortArray(2400) { 8000 } } // a microphone that is never quiet
        try {
            audio.switch(CaptureMode.FULL)
            waitFor(true)
            assertTrue("he is shown as heard", audio.hears)
            repeat(3) { audio.enqueuePlayback(ByteArray(6400) { 20 }) }
            waitFor(false)
            assertSoon("silence goes out, so he is not") { !audio.hears }
            waitFor(true)
            assertSoon("he is again by himself") { audio.hears }
        } finally {
            DuplexAudio.debugCapture = null
            audio.switch(CaptureMode.OFF)
        }
    }

    private fun assertSoon(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 5_000_000_000
        while (!condition() && System.nanoTime() < until) Thread.sleep(5)
        assertTrue(what, condition())
    }

    /** She answers while he is muted, in a room that is never quiet. [test] gets a check that silence, and only that, is sent. */
    private fun mutedInALoudRoom(test: (DuplexAudio, assertSilenceGoesOn: (String) -> Unit) -> Unit) {
        val loud = java.util.concurrent.ConcurrentLinkedQueue<Boolean>()
        val audio = DuplexAudio(context, thread)
        audio.listener = object : DuplexAudio.Listener {
            override fun onCapture(samples: ShortArray) {
                loud.add(samples.any { it.toInt() != 0 })
            }

            override fun onLevels(micLevel: Float, micWave: FloatArray, voiceLevel: Float, voiceWave: FloatArray) {}
        }
        DuplexAudio.debugCapture = { Thread.sleep(20); ShortArray(2400) { 8000 } }
        try {
            audio.switch(CaptureMode.MUTED)
            test(audio) { what ->
                loud.clear()
                assertSoon("the gateway's clock runs on $what") { loud.size >= 5 }
                assertFalse("nothing of his voice $what", true in loud)
            }
        } finally {
            audio.switch(CaptureMode.OFF)
            DuplexAudio.debugCapture = null
        }
    }

    @Test
    fun aPhoneCallWhileHeIsMutedLeavesHerAnswerItsSessionAndItsSilence() = mutedInALoudRoom { audio, assertSilenceGoesOn ->
        assertTrue(audio.inCallMode)
        manager.mode = AudioManager.MODE_IN_CALL
        audio.hear(AudioManager.MODE_IN_CALL)
        assertFalse(audio.inCallMode)
        assertSilenceGoesOn("during the call")
        manager.mode = AudioManager.MODE_IN_COMMUNICATION // the call is over
        audio.hear(AudioManager.MODE_IN_COMMUNICATION)
        assertTrue("the session is a call again", audio.inCallMode)
        assertSilenceGoesOn("after the call")
    }

    @Test
    fun anotherAppThatTakesTheMicrophoneWhileHeIsMutedGetsItAndTheSessionComesBackAfterwards() = mutedInALoudRoom { audio, assertSilenceGoesOn ->
        fun recording(vararg others: android.media.AudioRecordingConfiguration) {
            thread.handler.post { shadow.setActiveRecordingConfigurations(others.toList(), true) }
            idle()
        }
        recording(shadow.createActiveRecordingConfiguration(4_711, android.media.MediaRecorder.AudioSource.MIC, "a.voice.keyboard"))
        assertFalse("the microphone and the call audio mode are the other app's", audio.inCallMode)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertSilenceGoesOn("while the other app records")
        recording()
        shadowOf(thread.looper).idleFor(Duration.ofSeconds(9))
        assertTrue("the session is back", audio.inCallMode)
        assertSilenceGoesOn("in the session that came back")
    }

    /** Keeps the audio thread busy until [release]: what is asked for meanwhile waits, as behind a slow opening. */
    private class Busy(thread: AudioThread) {
        private val gate = java.util.concurrent.CountDownLatch(1)

        init {
            thread.handler.post { gate.await() }
        }

        fun release() = gate.countDown()
    }

    @Test
    fun aCloseRightAfterAnOpenEndsClosedAndOpensNothing() {
        val audio = audio()
        val busy = Busy(thread)
        audio.setCaptureMode(CaptureMode.FULL)
        audio.setCaptureMode(CaptureMode.OFF)
        busy.release()
        idle()
        assertFalse(audio.inCallMode)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertEquals("nobody waited for microphones that were not wanted any more", emptyList<AudioInUse>(), inUse)
    }

    @Test
    fun whateverIsAskedForInAHurryTheLastWordCounts() {
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        inUse.clear()
        val busy = Busy(thread)
        audio.setCaptureMode(CaptureMode.OFF)
        audio.setCaptureMode(CaptureMode.MUTED)
        audio.setCaptureMode(CaptureMode.OFF)
        audio.setCaptureMode(CaptureMode.FULL)
        busy.release()
        idle()
        assertTrue(audio.inCallMode)
        assertEquals("the old conversation ended and a new one began", listOf(AudioInUse(false), AudioInUse(true, "builtin_mic", "builtin_speaker")), inUse)
        audio.switch(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aRouteChangeWaitsForTheOpeningAndDoesNotOutliveTheClosing() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val audio = audio()
        val busy = Busy(thread)
        audio.setCaptureMode(CaptureMode.FULL)
        switchBluetoothOff() // while it is still opening
        busy.release()
        settle()
        assertEquals(AudioInUse(true, "builtin_mic", "builtin_speaker"), inUse.last())
        shadow.addOutputDevice(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER), true)
        audio.switch(CaptureMode.OFF) // before the new route has settled
        inUse.clear()
        settle()
        assertEquals("no session is built for a conversation that is over", emptyList<AudioInUse>(), inUse)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun herFirstWordsAreKeptWhileTheConversationIsStillOpening() {
        val audio = audio()
        val played = java.util.concurrent.atomic.AtomicInteger()
        DuplexAudio.debugPlaybackTap = { _, n -> played.addAndGet(n) }
        try {
            val busy = Busy(thread)
            audio.setCaptureMode(CaptureMode.FULL)
            repeat(2) { audio.enqueuePlayback(ByteArray(6400) { 20 }) }
            busy.release()
            idle()
            val until = System.nanoTime() + 5_000_000_000
            while (played.get() < 6400 && System.nanoTime() < until) Thread.sleep(10)
            assertEquals(6400, played.get())
        } finally {
            DuplexAudio.debugPlaybackTap = null
            audio.switch(CaptureMode.OFF)
        }
    }

    @Test
    fun aRingingPhoneLeavesAConversationThatBeginsAnywayNormalAtItsEnd() {
        val audio = audio()
        manager.mode = AudioManager.MODE_RINGTONE // saved by nobody: the conversation opens during the ring
        audio.hear(AudioManager.MODE_RINGTONE)
        audio.switch(CaptureMode.FULL)
        audio.switch(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun evenMediaPlaybackOfAPrivateAnswerCannotBeCapturedOrWrittenToTheLoopbackFile() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        val track = ReflectionHelpers.getField<android.media.AudioTrack>(audio, "audioTrack")
        assertEquals(android.media.AudioAttributes.USAGE_MEDIA, track.audioAttributes.usage)
        assertEquals(android.media.AudioAttributes.ALLOW_CAPTURE_BY_NONE, track.audioAttributes.allowedCapturePolicy)
        assertTrue(audio.privateRoute)
        val recorded = java.util.concurrent.atomic.AtomicInteger()
        DuplexAudio.debugPlaybackTap = { _, n -> recorded.addAndGet(n) }
        try {
            audio.beginReading()
            audio.enqueuePlayback(ByteArray(6400) { 25 })
            kotlinx.coroutines.runBlocking { audio.drainReading() }
            assertEquals(0, recorded.get())
            repeat(2) { audio.enqueuePlayback(ByteArray(6400) { 12 }) }
            val until = System.nanoTime() + 5_000_000_000
            while (recorded.get() < 6400 && System.nanoTime() < until) Thread.sleep(10)
            assertEquals(6400, recorded.get())
        } finally {
            DuplexAudio.debugPlaybackTap = null
        }
    }

    private fun DuplexAudio.track() = ReflectionHelpers.getField<android.media.AudioTrack>(this, "audioTrack")
    private fun DuplexAudio.sink() = Shadow.extract<VoiceTrackVolume>(track())
    private fun DuplexAudio.echo() = ReflectionHelpers.getField<HerVoice>(this, "herVoice")

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun coveringTheAnswerSilencesPendingAndLateSpeechWithoutMutingTheNextTurn() {
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        val sink = audio.sink()
        val block = ByteArray(960) { 25 }
        audio.beginReading()
        audio.enqueuePlayback(block)
        audio.interruptReading()
        idle()
        audio.enqueuePlayback(block)
        kotlinx.coroutines.runBlocking { audio.drainReading() }
        assertEquals(listOf("silence"), sink.writes)
        assertFalse(audio.echo().sounds(0, Long.MAX_VALUE))
        repeat(2) { audio.enqueuePlayback(block) }
        assertSoon("regular voice resumes") { sink.writes.size >= 2 }
        assertEquals(listOf("silence", "sound@1.0"), sink.writes)
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun unmutingDoesNotReleaseAQueuedPrivateFrame() {
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        val sink = audio.sink()
        audio.beginReading()
        audio.enqueuePlayback(ByteArray(960) { 25 }) // still waiting for the second frame
        audio.setVoiceMode(VoiceMode.MUTED)
        audio.setVoiceMode(VoiceMode.ALWAYS)
        idle()
        kotlinx.coroutines.runBlocking { audio.drainReading() }
        assertEquals(listOf("silence"), sink.writes)
        assertFalse(audio.echo().sounds(0, Long.MAX_VALUE))
        repeat(2) { audio.enqueuePlayback(ByteArray(960) { 25 }) }
        assertSoon("ordinary voice plays after unmuting") { sink.writes.size >= 2 }
        assertEquals(listOf("silence", "sound@1.0"), sink.writes)
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun readingAndSharingDuringAnOrdinaryShortWriteCannotBroadcastTheAnswer() {
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        assertTrue("the answer starts on a private route", audio.privateRoute)
        val phone = audio.sink()
        val pcm = java.util.concurrent.CopyOnWriteArrayList<ShortArray>()
        val ordinary = ShortArray(480) { 4_000 }
        val answer = AudioMath.shortBytes(ShortArray(480) { 8_000 })
        val busy = Busy(thread)
        try {
            phone.onWrite = { piece ->
                pcm.add(piece)
                if (pcm.size == 1) { // the track already has its public argument, but has not returned yet
                    audio.beginReading()
                    audio.enqueuePlayback(answer)
                }
            }
            phone.afterPartial = { audio.soundElsewhere(true) }
            audio.enqueuePlayback(AudioMath.shortBytes(ordinary))
            audio.enqueuePlayback(AudioMath.shortBytes(ordinary + ordinary)) // 480 left to mix with the answer
            assertSoon("the retry and the mixed block finish before rerouting") { phone.writes.size >= 3 }
        } finally {
            busy.release()
        }
        idle()
        audio.enqueuePlayback(answer) // only the drain starts this last frame
        kotlinx.coroutines.runBlocking { audio.drainReading() }
        assertEquals(listOf(480, 480, 960, 480), pcm.map { it.size })
        assertTrue("the in-flight half was public", pcm.first().contentEquals(ordinary))
        assertTrue("no answer samples after sharing, even at zero gain", pcm.drop(1).all { piece -> piece.all { it.toInt() == 0 } })

        settle()
        assertEquals(android.media.AudioAttributes.ALLOW_CAPTURE_BY_ALL, audio.track().audioAttributes.allowedCapturePolicy)
        val shared = audio.sink()
        val fresh = ShortArray(480) { 12_000 }
        pcm.clear()
        shared.onWrite = { pcm.add(it) }
        shared.afterPartial = {} // an ordinary short write must still play both halves, in order
        audio.enqueuePlayback(AudioMath.shortBytes(ordinary))
        audio.enqueuePlayback(AudioMath.shortBytes(fresh))
        assertSoon("both public halves play in the broadcast") { shared.writes.size >= 2 }
        assertEquals(listOf("sound@1.0", "sound@1.0"), shared.writes)
        assertTrue(pcm.first().contentEquals(ordinary) && pcm.last().contentEquals(fresh))
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun aBroadcastStartingDuringReadingGetsSilenceBeforeAndAfterTheRouteRebuild() {
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        val phone = audio.sink()
        val loud = AudioMath.shortBytes(ShortArray(480) { 8_000 })
        audio.beginReading()
        repeat(2) { audio.enqueuePlayback(loud) }
        assertSoon("the private answer really plays before sharing") { phone.writes.isNotEmpty() }
        assertEquals(listOf("sound@1.0"), phone.writes)

        audio.soundElsewhere(true)
        idle()
        repeat(2) { audio.enqueuePlayback(loud) }
        assertSoon("a write on the old track while the switch settles") { phone.writes.size >= 2 }
        assertEquals(listOf("sound@1.0", "silence"), phone.writes)
        settle()
        val media = audio.sink()
        val voice = audio.echo()
        assertEquals(android.media.AudioAttributes.USAGE_MEDIA, audio.track().audioAttributes.usage)
        assertEquals(android.media.AudioAttributes.ALLOW_CAPTURE_BY_NONE, audio.track().audioAttributes.allowedCapturePolicy)
        audio.enqueuePlayback(loud)
        kotlinx.coroutines.runBlocking { audio.drainReading() }
        assertEquals("even a noncapturable track must not play the answer elsewhere", listOf("silence"), media.writes)
        assertFalse("silence has no echo", voice.sounds(0, Long.MAX_VALUE))

        settle()
        assertEquals(android.media.AudioAttributes.ALLOW_CAPTURE_BY_ALL, audio.track().audioAttributes.allowedCapturePolicy)
        val publicTrack = audio.sink()
        repeat(2) { audio.enqueuePlayback(loud) }
        assertSoon("ordinary voice still plays in the broadcast") { publicTrack.writes.isNotEmpty() }
        assertEquals(listOf("sound@1.0"), publicTrack.writes)
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun theOldCapturableTrackGetsOnlySilenceAfterSharingStops() {
        val audio = audio()
        audio.soundElsewhere(true)
        audio.switch(CaptureMode.FULL)
        val shared = audio.sink()
        val voice = audio.echo()
        audio.soundElsewhere(false)
        idle()
        assertEquals(android.media.AudioAttributes.ALLOW_CAPTURE_BY_ALL, audio.track().audioAttributes.allowedCapturePolicy)
        audio.beginReading()
        repeat(2) { audio.enqueuePlayback(ByteArray(960) { 25 }) }
        assertSoon("the old track took a block") { shared.writes.isNotEmpty() }
        kotlinx.coroutines.runBlocking { audio.drainReading() }
        assertEquals(listOf("silence"), shared.writes)
        assertFalse(voice.sounds(0, Long.MAX_VALUE))
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun aPrivateFrameWaitingForPlaybackCannotFollowADeviceRebuild() {
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        audio.beginReading()
        audio.enqueuePlayback(ByteArray(960) { 25 }) // still waiting for a second frame
        shadow.addOutputDevice(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER), true)
        idle()
        assertFalse("not while the route is settling", audio.privateRoute)
        settle()
        assertEquals(android.media.AudioAttributes.USAGE_MEDIA, audio.track().audioAttributes.usage)
        val media = audio.sink()
        kotlinx.coroutines.runBlocking { audio.drainReading() }
        assertEquals(listOf("silence"), media.writes)
        assertTrue("the settled local route can take a new answer", audio.privateRoute)
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun aBriefCastBetweenHeadsetWritesRetiresTheRestOfThePrivateAnswer() {
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).grantPermissions(android.Manifest.permission.BLUETOOTH_CONNECT)
        val audio = audio()
        audio.setVoiceMode(VoiceMode.HEADSET)
        shadowOf(audio.ears.looper).idle()
        audio.switch(CaptureMode.FULL)
        val headset = audio.sink()
        headset.routed = bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET)
        val quiet = ByteArray(960)
        repeat(2) { audio.enqueuePlayback(quiet) }
        assertSoon("the track is routed to a known headset") { headset.writes.isNotEmpty() && audio.privateRoute }
        headset.writes.clear()
        val voice = audio.echo()
        val busy = Busy(thread)
        try {
            audio.beginReading()
            headset.afterPartial = {
                audio.soundElsewhere(true)
                audio.soundElsewhere(false)
            }
            audio.enqueuePlayback(quiet) // the only half accepted before the cast
            audio.enqueuePlayback(ByteArray(2880) { 25 }) // voiced second half and another full block queued behind it
            assertSoon("the headset consumed both pieces and the backlog before the audio thread caught up") { headset.writes.size >= 3 }
        } finally {
            busy.release()
        }
        idle()
        kotlinx.coroutines.runBlocking { audio.drainReading() }
        assertEquals(listOf("silence", "silence", "silence"), headset.writes)
        assertFalse("the voiced half was never accepted", voice.sounds(0, Long.MAX_VALUE))
        audio.beginReading()
        repeat(2) { audio.enqueuePlayback(ByteArray(960) { 25 }) }
        kotlinx.coroutines.runBlocking { audio.drainReading() }
        assertEquals("a new private answer plays normally", listOf("silence", "silence", "silence", "sound@1.0"), headset.writes)
        assertTrue(voice.sounds(0, Long.MAX_VALUE))
    }

    @Test
    fun aMediaRouteThatAlreadyExistedMustStillChangeItsCapturePolicyAtBothCastEdges() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val audio = audio()
        audio.switch(CaptureMode.FULL)
        fun policy() = ReflectionHelpers.getField<android.media.AudioTrack>(audio, "audioTrack")
            .audioAttributes.allowedCapturePolicy
        audio.soundElsewhere(true)
        settle()
        assertFalse(audio.privateRoute)
        assertEquals(android.media.AudioAttributes.ALLOW_CAPTURE_BY_ALL, policy())
        audio.soundElsewhere(false)
        idle()
        assertFalse("the shared track has not been replaced yet", audio.privateRoute)
        settle()
        assertTrue(audio.privateRoute)
        assertEquals(android.media.AudioAttributes.ALLOW_CAPTURE_BY_NONE, policy())
    }
}

/** Android 11: the mode listener exists since API 31 only; a conversation must still open there. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [30], shadows = [ShadowEchoCanceler::class, ShadowAudioEffectSwitch::class])
class DuplexAudioOnAndroid11Test {
    @Test
    fun aConversationOpensOnAndroid11() {
        val context: Context = ApplicationProvider.getApplicationContext()
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).grantPermissions(android.Manifest.permission.RECORD_AUDIO)
        val manager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
        val thread = AudioThread()
        val audio = DuplexAudio(context, thread)
        fun DuplexAudio.switch(mode: CaptureMode) {
            setCaptureMode(mode)
            shadowOf(thread.looper).idle()
        }
        audio.switch(CaptureMode.FULL)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertTrue(audio.inCallMode)
        audio.switch(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }
}
