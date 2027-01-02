package io.github.yhzion.velody.voice

import android.Manifest
import android.bluetooth.BluetoothA2dp
import android.bluetooth.BluetoothClass
import android.bluetooth.BluetoothProfile
import android.content.Context
import android.content.Intent
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.AudioDeviceInfoBuilder
import org.robolectric.shadows.ShadowAudioTrack
import org.robolectric.util.ReflectionHelpers
import java.util.concurrent.CopyOnWriteArrayList

/** Her voice track: where the phone says it plays, and everything that was done with it, in order. */
@Implements(AudioTrack::class)
class HeadsetTrack : ShadowAudioTrack() {
    companion object {
        @Volatile var routed: AudioDeviceInfo? = null
        @Volatile var gain = 1f
        @Volatile var state = AudioTrack.PLAYSTATE_STOPPED

        /** So many of the next volumes are refused, as a track that has died or is not ready does. */
        @Volatile var refuses = 0
        val done = CopyOnWriteArrayList<String>()

        fun reset() {
            routed = null
            gain = 1f
            refuses = 0
            state = AudioTrack.PLAYSTATE_STOPPED
            done.clear()
        }
    }

    @Implementation
    fun setVolume(value: Float): Int {
        if (refuses > 0) {
            refuses--
            done.add("refused=$value")
            return AudioTrack.ERROR_INVALID_OPERATION
        }
        gain = value
        done.add("gain=$value")
        return AudioTrack.SUCCESS
    }

    @Implementation
    public override fun play() {
        state = AudioTrack.PLAYSTATE_PLAYING
        super.play()
    }

    @Implementation
    fun pause() {
        state = AudioTrack.PLAYSTATE_PAUSED
        done.add("pause")
    }

    @Implementation
    public override fun flush() {
        done.add("flush")
    }

    @Implementation
    fun getPlayState(): Int = state

    @Implementation
    public override fun getRoutedDevice(): AudioDeviceInfo? = routed

    @Implementation
    fun setBufferSizeInFrames(frames: Int): Int {
        done.add("buffer=$frames")
        return frames
    }

    @Implementation
    fun write(data: ShortArray, offset: Int, size: Int): Int = write(data, offset, size, AudioTrack.WRITE_BLOCKING)

    @Implementation
    fun write(data: ShortArray, offset: Int, size: Int, mode: Int): Int {
        val sound = (offset until offset + size).any { data[it].toInt() != 0 }
        done.add(if (sound) "sound@$gain" else "silence")
        return size
    }
}

/** Her voice for a headset only, through the real controller and playback thread. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [Canceller::class, EffectSwitch::class, HeadsetTrack::class])
class HeadsetVoiceTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val app get() = shadowOf(context as android.app.Application)
    private val manager get() = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private lateinit var hooks: VoiceLinkHooks
    private lateinit var controller: VoiceController
    private val sent = CopyOnWriteArrayList<String>()
    private val ui get() = controller.ui.value

    @Before
    fun up() {
        HeadsetTrack.reset()
        app.grantPermissions(Manifest.permission.RECORD_AUDIO, Manifest.permission.BLUETOOTH_CONNECT)
        context.getSharedPreferences(VoiceController.PREFS, Context.MODE_PRIVATE).edit().putString("voice_mode", "HEADSET").apply()
    }

    @After
    fun down() {
        controller.stopFromService()
        idle()
    }

    private fun idle() {
        val audio = ReflectionHelpers.getField<DuplexAudio>(controller, "audio")
        shadowOf(controller.audioThread.looper).idle()
        shadowOf(audio.ears.looper).idle()
        shadowOf(Looper.getMainLooper()).idle()
    }

    /** A link that keeps what is sent. */
    private inner class Silent : VoiceLink {
        override var isOnline = true
        override fun connect(host: String, token: String) {}
        override fun disconnect() {}
        override fun sendText(text: String): Boolean = sent.add(text)
        override fun sendBinary(bytes: ByteArray) = true
    }

    /** Starts the app and opens a conversation. */
    private fun talk() {
        controller = VoiceController(context) { h -> hooks = h; Silent() }
        idle()
        hooks.onConnection(Connection.ONLINE)
        hooks.onOpen()
        idle()
        controller.toggleMute()
        idle()
        hooks.onEvent(1L, ServerEvent.StateChanged(VoiceState.SPEAKING))
    }

    private val headset by lazy {
        bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET)
    }

    private fun says(text: String) = hooks.onEvent(1L, ServerEvent.AssistantText(text))

    /** The gateway sends more of her voice, and the playback thread has written some of it, or silence for it. */
    private fun sounds() {
        val before = writes().size
        val loud = AudioMath.shortBytes(ShortArray(1920) { 8_000 })
        repeat(3) { hooks.onAudio(loud) }
        val until = System.currentTimeMillis() + 3_000
        while (writes().size < before + 4) {
            assertTrue("nothing was written: ${HeadsetTrack.done}", System.currentTimeMillis() < until)
            Thread.sleep(5)
        }
        Thread.sleep(100)
        idle()
    }

    private fun writes() = HeadsetTrack.done.filter { it == "silence" || it.startsWith("sound") }

    private fun audible() = writes().filter { it == "sound@1.0" }

    @Test
    fun startedForAHeadsetOnlyNothingSoundsBeforeOneIsKnown() {
        talk()
        says("들려요?")
        sounds()
        assertEquals("not a sample of hers", listOf("silence"), writes().distinct())
        assertFalse(HeadsetTrack.done.contains("gain=1.0"))
        assertEquals(0f, HeadsetTrack.gain)
        assertFalse(ui.heardNow)
        assertFalse("and her words stand in", ui.words.away)
    }

    @Test
    fun onAHeadsetSheIsHeardAndLittleIsQueued() {
        HeadsetTrack.routed = headset
        talk()
        says("네")
        sounds()
        assertTrue(audible().isNotEmpty())
        assertTrue(ui.heardNow)
        assertTrue("60 ms: ${HeadsetTrack.done}", HeadsetTrack.done.contains("buffer=1440"))
    }

    @Test
    fun withoutTheBluetoothPermissionNoDeviceIsAHeadset() {
        app.denyPermissions(Manifest.permission.BLUETOOTH_CONNECT)
        HeadsetTrack.routed = headset
        talk()
        sounds()
        assertTrue(audible().isEmpty())
        assertFalse(ui.heardNow)
    }

    /** Android tells of it while it still says she plays on the headset. */
    private fun goes(sign: () -> Unit) {
        HeadsetTrack.routed = headset
        shadowOf(manager).addOutputDevice(headset, false)
        talk()
        says("오늘은 ")
        sounds()
        assertTrue(ui.heardNow)
        says("맑아요.")
        HeadsetTrack.done.clear()
        sign()
        idle()
        val after = HeadsetTrack.done.toList()
        assertTrue("gain, pause and flush at once: $after", after.indexOf("gain=0.0") in 0 until after.indexOf("pause"))
        assertTrue(after.indexOf("pause") < after.indexOf("flush"))
        sounds()
        assertTrue("nothing with a sound after the sign: ${HeadsetTrack.done}", writes().none { it.startsWith("sound") })
        assertFalse(ui.heardNow)
        assertEquals("the whole answer", "오늘은 맑아요.", ui.words.text)
        assertFalse(ui.words.away)
    }

    @Test
    fun theNoiseWarningStopsHer() = goes { context.sendBroadcast(Intent(AudioManager.ACTION_AUDIO_BECOMING_NOISY)) }

    @Test
    fun theHeadsetProfileStopsHer() = goes {
        context.sendBroadcast(
            Intent(BluetoothA2dp.ACTION_CONNECTION_STATE_CHANGED).putExtra(BluetoothProfile.EXTRA_STATE, BluetoothProfile.STATE_DISCONNECTING),
        )
    }

    @Test
    fun theDeviceThatIsRemovedStopsHer() = goes { shadowOf(manager).removeOutputDevice(headset, true) }

    @Test
    fun aRouteThatHasMovedWithoutAnySignIsSeenBeforeTheWrite() {
        HeadsetTrack.routed = headset
        talk()
        sounds()
        HeadsetTrack.done.clear()
        HeadsetTrack.routed = bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        sounds()
        assertTrue(writes().none { it.startsWith("sound") })
        assertTrue(HeadsetTrack.done.contains("flush"))
        assertFalse(ui.heardNow)
    }

    @Test
    fun aVolumeThatIsRefusedIsAskedAgainAndOnlySilenceIsWritten() {
        HeadsetTrack.routed = headset
        talk()
        sounds()
        assertEquals(1f, HeadsetTrack.gain)
        HeadsetTrack.done.clear()
        HeadsetTrack.refuses = 1
        context.sendBroadcast(Intent(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
        idle()
        sounds()
        assertTrue("${HeadsetTrack.done}", HeadsetTrack.done.contains("refused=0.0"))
        assertEquals("and taken the next time", 0f, HeadsetTrack.gain)
        assertTrue(writes().none { it.startsWith("sound") })
    }

    @Test
    fun whenTheHeadsetIsBackSheIsHeardFromThatMomentOn() {
        HeadsetTrack.routed = headset
        shadowOf(manager).addOutputDevice(headset, false)
        talk()
        sounds()
        shadowOf(manager).removeOutputDevice(headset, true)
        idle()
        sounds()
        assertFalse(ui.heardNow)
        HeadsetTrack.done.clear()
        shadowOf(manager).addOutputDevice(headset, true)
        idle()
        sounds()
        assertTrue(ui.heardNow)
        assertTrue(audible().isNotEmpty())
    }

    @Test
    fun beforeAConversationTheScreenKnowsWhetherAHeadsetIsConnected() {
        shadowOf(manager).addOutputDevice(headset, false)
        controller = VoiceController(context) { h -> hooks = h; Silent() }
        idle()
        assertTrue(ui.heardNow)
        shadowOf(manager).removeOutputDevice(headset, true)
        idle()
        assertFalse(ui.heardNow)
        shadowOf(manager).addOutputDevice(headset, true)
        idle()
        assertTrue(ui.heardNow)
    }

    @Test
    fun aModeChangedInTheMiddleShowsTheAnswerFromItsBeginning() {
        context.getSharedPreferences(VoiceController.PREFS, Context.MODE_PRIVATE).edit().remove("voice_mode").apply()
        talk()
        says("처음부터 ")
        sounds()
        says("끝까지")
        assertTrue(ui.heardNow)
        controller.nextVoiceMode()
        controller.nextVoiceMode()
        idle()
        assertFalse(ui.heardNow)
        assertEquals("처음부터 끝까지", ui.words.text)
        assertFalse(ui.words.away)
        HeadsetTrack.done.clear()
        sounds()
        assertEquals("muted: silence in her place", listOf("silence"), writes().distinct())
    }

    /** What the gateway was last told of the phone's audio. */
    private fun told(type: String) = JSONObject(sent.last { JSONObject(it).getString("type") == type })

    @Test
    fun unheardHerVoiceCannotComeBackThroughTheMicrophone() {
        // A loudspeaker has no echo canceller: heard on it, she would come back through the microphone.
        val speaker = bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        shadowOf(manager).addOutputDevice(speaker, false)
        HeadsetTrack.routed = speaker
        talk()
        sounds()
        assertTrue("declared", told("hello").getBoolean("aecho"))
        assertTrue("and reported", told("aecho").getBoolean("aecho"))
        val audio = ReflectionHelpers.getField<DuplexAudio>(controller, "audio")
        val voice = ReflectionHelpers.getField<HerVoice>(audio, "herVoice")
        assertFalse("nothing holds back his words", voice.sounds(0, Long.MAX_VALUE))
        controller.nextVoiceMode() // muted
        controller.nextVoiceMode() // always: the same loudspeaker, and now she is in the room
        sounds()
        assertFalse(told("aecho").getBoolean("aecho"))
    }

    @Test
    fun aSilentVoiceIsNotSaidToComeOutOfTheCar() {
        val car = bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, BluetoothClass.Device.AUDIO_VIDEO_CAR_AUDIO)
        shadowOf(manager).addAvailableCommunicationDevice(car, false)
        HeadsetTrack.routed = car
        talk()
        sounds()
        assertFalse(told("aecho").optBoolean("car"))
        controller.nextVoiceMode() // muted
        controller.nextVoiceMode() // always
        sounds()
        assertTrue(told("aecho").getBoolean("car"))
    }

    @Test
    fun withoutAHeadsetTheCallGoesToTheEarpieceUnlessASongPlays() {
        for (type in listOf(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, AudioDeviceInfo.TYPE_BUILTIN_EARPIECE)) {
            shadowOf(manager).addAvailableCommunicationDevice(AudioDeviceInfoBuilder.newBuilder().setType(type).build(), false)
        }
        talk()
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE, manager.communicationDevice?.type)
        controller.video(true) // a film of the page
        idle()
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
        controller.video(false)
        idle()
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE, manager.communicationDevice?.type)
        controller.nextVoiceMode() // muted: as it always was
        idle()
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
    }
}
