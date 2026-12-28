package io.github.yhzion.velody.voice

import android.bluetooth.BluetoothClass
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest as FocusRequest
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.audiofx.AcousticEchoCanceler
import android.os.Handler
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import java.time.Duration
import java.util.concurrent.CountDownLatch
import java.util.concurrent.ConcurrentHashMap
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.annotation.RealObject
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.AudioDeviceInfoBuilder
import org.robolectric.shadows.ShadowAudioManager
import org.robolectric.shadows.ShadowAudioTrack
import org.robolectric.shadows.ShadowMediaPlayer

/** Every call into the audio system while [watching], and the ones that came from the main thread. */
private object AudioCalls {
    @Volatile
    var watching = false
    val all: MutableSet<String> = ConcurrentHashMap.newKeySet()
    val onMain: MutableSet<String> = ConcurrentHashMap.newKeySet()

    fun note(name: String) {
        if (!watching) return
        all.add(name)
        if (Looper.myLooper() == Looper.getMainLooper()) onMain.add(name)
    }
}

/** Tells of devices on the handler that was asked for, as the phone does and Robolectric does not. Its lists are read by the audio thread while a test changes them: one at a time. */
@Implements(AudioManager::class)
class WatchedAudioManager : ShadowAudioManager() {
    @Implementation
    public override fun setMode(mode: Int) = AudioCalls.note("setMode").also { if (!late) super.setMode(mode) }

    /** The phone has not followed yet when Velody looks at its mode again. */
    @Volatile var late = false

    @Implementation
    public override fun setCommunicationDevice(device: AudioDeviceInfo): Boolean {
        AudioCalls.note("setCommunicationDevice")
        return super.setCommunicationDevice(device)
    }

    @Implementation
    public override fun clearCommunicationDevice() = AudioCalls.note("clearCommunicationDevice").also { super.clearCommunicationDevice() }

    @Implementation
    public override fun getCommunicationDevice(): AudioDeviceInfo? {
        AudioCalls.note("getCommunicationDevice")
        return super.getCommunicationDevice()
    }

    @Synchronized
    override fun addOutputDevice(device: AudioDeviceInfo, notify: Boolean) = super.addOutputDevice(device, notify)

    @Synchronized
    override fun removeOutputDevice(device: AudioDeviceInfo, notify: Boolean) = super.removeOutputDevice(device, notify)

    @Synchronized
    override fun addAvailableCommunicationDevice(device: AudioDeviceInfo, notify: Boolean) = super.addAvailableCommunicationDevice(device, notify)

    @Synchronized
    override fun removeAvailableCommunicationDevice(device: AudioDeviceInfo, notify: Boolean) = super.removeAvailableCommunicationDevice(device, notify)

    @Implementation
    @Synchronized
    public override fun getAvailableCommunicationDevices(): MutableList<AudioDeviceInfo> {
        AudioCalls.note("getAvailableCommunicationDevices")
        return super.getAvailableCommunicationDevices().toMutableList()
    }

    @Implementation
    @Synchronized
    override fun getDevices(flags: Int): Array<AudioDeviceInfo> {
        AudioCalls.note("getDevices")
        return super.getDevices(flags)
    }

    @Implementation
    public override fun getAudioDevicesForAttributes(attributes: AudioAttributes): MutableList<AudioDeviceInfo> {
        AudioCalls.note("getAudioDevicesForAttributes")
        return super.getAudioDevicesForAttributes(attributes)
    }

    @Implementation
    public override fun registerAudioDeviceCallback(callback: AudioDeviceCallback, handler: Handler?) {
        AudioCalls.note("registerAudioDeviceCallback")
        val on = handler ?: Handler(Looper.getMainLooper())
        super.registerAudioDeviceCallback(
            object : AudioDeviceCallback() {
                override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) {
                    on.post { callback.onAudioDevicesAdded(added) }
                }

                override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) {
                    on.post { callback.onAudioDevicesRemoved(removed) }
                }
            },
            handler,
        )
    }

    @Implementation
    public override fun registerAudioRecordingCallback(callback: AudioManager.AudioRecordingCallback, handler: Handler?) {
        AudioCalls.note("registerAudioRecordingCallback")
        super.registerAudioRecordingCallback(callback, handler)
    }

    @Implementation
    public override fun unregisterAudioRecordingCallback(callback: AudioManager.AudioRecordingCallback) {
        AudioCalls.note("unregisterAudioRecordingCallback")
        super.unregisterAudioRecordingCallback(callback)
    }

    @Implementation
    public override fun requestAudioFocus(request: FocusRequest): Int {
        AudioCalls.note("requestAudioFocus")
        return super.requestAudioFocus(request)
    }

    @Implementation
    public override fun abandonAudioFocusRequest(request: FocusRequest): Int {
        AudioCalls.note("abandonAudioFocusRequest")
        return super.abandonAudioFocusRequest(request)
    }
}

@Implements(AudioRecord.Builder::class)
class WatchedRecordBuilder {
    @RealObject
    private lateinit var real: AudioRecord.Builder

    @Implementation
    fun build(): AudioRecord {
        AudioCalls.note("AudioRecord")
        return Shadow.directlyOn<AudioRecord, AudioRecord.Builder>(real, AudioRecord.Builder::class.java, "build")
    }
}

@Implements(AudioTrack::class)
class WatchedAudioTrack : ShadowAudioTrack() {
    @RealObject
    private lateinit var real: AudioTrack

    @Implementation
    public override fun play() = AudioCalls.note("AudioTrack.play").also { super.play() }

    @Implementation
    fun pause() = AudioCalls.note("AudioTrack.pause").also { Shadow.directlyOn<Any?, AudioTrack>(real, AudioTrack::class.java, "pause") }

    @Implementation
    fun release() = AudioCalls.note("AudioTrack.release").also { Shadow.directlyOn<Any?, AudioTrack>(real, AudioTrack::class.java, "release") }
}

@Implements(AcousticEchoCanceler::class)
class WatchedCanceller : EffectSwitch() {
    companion object {
        @JvmStatic
        @Implementation
        fun isAvailable(): Boolean = true.also { AudioCalls.note("AcousticEchoCanceler.isAvailable") }

        @JvmStatic
        @Implementation
        fun create(audioSession: Int): AcousticEchoCanceler? {
            AudioCalls.note("AcousticEchoCanceler.create")
            return Shadow.newInstanceOf(AcousticEchoCanceler::class.java)
        }
    }
}

@Implements(android.media.MediaPlayer::class)
class WatchedMediaPlayer : ShadowMediaPlayer() {
    @Implementation
    public override fun prepareAsync() = AudioCalls.note("MediaPlayer.prepareAsync").also { super.prepareAsync() }

    @Implementation
    public override fun start() = AudioCalls.note("MediaPlayer.start").also { super.start() }

    @Implementation
    public override fun _pause() = AudioCalls.note("MediaPlayer.pause").also { super._pause() }

    @Implementation
    public override fun _release() = AudioCalls.note("MediaPlayer.release").also { super._release() }

    @Implementation
    public override fun setVolume(left: Float, right: Float) = AudioCalls.note("MediaPlayer.setVolume").also { super.setVolume(left, right) }

    @Implementation
    public override fun getCurrentPosition(): Int {
        AudioCalls.note("MediaPlayer.getCurrentPosition")
        return super.getCurrentPosition()
    }
}

/**
 * The stage's page is drawn through the main thread, and opening the call streams took 463 ms on the boss's phone: the
 * main thread asks for audio and never waits for it.
 */
@RunWith(RobolectricTestRunner::class)
@Config(
    sdk = [34],
    shadows = [WatchedAudioManager::class, WatchedRecordBuilder::class, WatchedAudioTrack::class, WatchedCanceller::class,
        EffectSwitch::class, WatchedMediaPlayer::class],
)
class AudioOffMainThreadTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val phone get() = shadowOf(context.getSystemService(Context.AUDIO_SERVICE) as AudioManager)
    private lateinit var hooks: VoiceLinkHooks
    private var online = false
    private val sent = java.util.concurrent.CopyOnWriteArrayList<String>()

    @Before
    fun up() {
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>())
            .grantPermissions(android.Manifest.permission.RECORD_AUDIO)
        AudioCalls.all.clear()
        AudioCalls.onMain.clear()
        phone.addAvailableCommunicationDevice(AudioDeviceInfoBuilder.newBuilder().setType(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER).build(), false)
    }

    private fun controller() = VoiceController(context) { h ->
        hooks = h
        object : VoiceLink {
            override val isOnline get() = online
            override fun connect(host: String, token: String) {}
            override fun disconnect() { online = false }
            override fun sendText(text: String) = sent.add(text)
            override fun sendBinary(bytes: ByteArray) = online
        }
    }

    private fun VoiceController.pass(ms: Long) = shadowOf(audioThread.looper).idleFor(Duration.ofMillis(ms))

    @Test
    fun nothingTheMainThreadDoesCallsTheAudioSystem() {
        ShadowMediaPlayer.setMediaInfoProvider { ShadowMediaPlayer.MediaInfo(200_000, 0) }
        AudioCalls.watching = true
        try {
            val controller = controller()
            controller.pass(0)
            online = true
            hooks.onConnection(Connection.ONLINE)
            hooks.onOpen()
            hooks.onEvent(ServerEvent.Music("play", Track("t1", 200_000, "http://bridge/media/t1"), emptyList()))
            controller.pass(1_000)
            controller.onHold()
            controller.pass(1_000)
            controller.toggleMute()
            controller.music("pause")
            controller.music("resume")
            controller.onPermissionsChanged()
            controller.pass(1_000)
            val loudspeaker = bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
            phone.addOutputDevice(loudspeaker, true)
            controller.pass(1_000)
            phone.removeOutputDevice(loudspeaker, true)
            controller.pass(1_000)
            hooks.onEvent(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
            controller.pass(1_500)
            hooks.onConnection(Connection.OFFLINE)
            controller.music("stop")
            controller.stopFromService()
            controller.pass(1_000)
        } finally {
            AudioCalls.watching = false
        }
        assertEquals("called from the main thread", emptySet<String>(), AudioCalls.onMain)
        val expected = setOf(
            "setMode", "setCommunicationDevice", "clearCommunicationDevice", "getAvailableCommunicationDevices", "getDevices",
            "registerAudioDeviceCallback", "registerAudioRecordingCallback", "unregisterAudioRecordingCallback", "requestAudioFocus",
            "abandonAudioFocusRequest", "AudioRecord", "AudioTrack.play", "AudioTrack.release", "AcousticEchoCanceler.create",
            "MediaPlayer.start", "MediaPlayer.pause", "MediaPlayer.setVolume", "MediaPlayer.release", "MediaPlayer.getCurrentPosition",
        )
        assertEquals("the test really went through all of it", emptySet<String>(), expected - AudioCalls.all)
    }

    @Test
    fun theOrbAnswersWhileTheAudioSystemIsStillBusy() {
        val controller = controller()
        controller.pass(0)
        online = true
        hooks.onConnection(Connection.ONLINE)
        hooks.onOpen()
        controller.pass(0)
        val slow = CountDownLatch(1)
        controller.audioThread.handler.post { slow.await() }
        controller.onHold()
        assertEquals(Mode.TAP, controller.ui.value.mode)
        assertTrue("the gateway knows as well", sent.last { "set_mode" in it }.contains("\"tap\""))
        controller.onOrbTap()
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        slow.countDown()
        controller.pass(0)
        assertEquals("an exchange taken back ends closed", AudioManager.MODE_NORMAL, (context.getSystemService(Context.AUDIO_SERVICE) as AudioManager).mode)
        controller.stopFromService() // a recorder that is left running reads on through the tests after this one
        controller.pass(0)
    }
}
