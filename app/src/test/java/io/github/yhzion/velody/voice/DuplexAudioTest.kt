package io.github.yhzion.velody.voice

import android.bluetooth.BluetoothClass
import android.bluetooth.BluetoothManager
import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.AudioEffect
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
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

/** The real audio path of [DuplexAudio] on Robolectric: the call audio mode of a conversation and what the phone tells the gateway. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [ShadowEchoCanceler::class, ShadowAudioEffectSwitch::class])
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

    private fun audio(): DuplexAudio = DuplexAudio(context).also {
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
    fun aWakeCallThatTheGatewayOpensKeepsTheReferenceThePhoneDeclared() {
        val audio = audio()
        audio.setCaptureMode(CaptureMode.GATED) // idle, waiting for "헤이 슬라임": `hello` is sent from here
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertFalse("the idle mode itself has no reference", audio.echoReference(CaptureMode.GATED))
        assertTrue("hello declares the reference a conversation has, not the mode of this moment", audio.declaredEchoReference)
        audio.setCaptureMode(CaptureMode.FULL) // the gateway opens the conversation by itself
        assertTrue("the conversation's session really cancels", audio.cancelsEcho)
        assertEquals("and the gateway is told what the phone has now, with no moment of none in between", listOf(false, true), told)
        audio.setCaptureMode(CaptureMode.OFF)
        assertEquals(listOf(false, true, false), told)
    }

    @Test
    fun theCallAudioModeIsEnteredOncePerConversationAndLeftWhenTheLinkOrTheConversationEnds() {
        val audio = audio()
        val normal = manager.mode
        audio.setCaptureMode(CaptureMode.FULL)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        repeat(20) { audio.enqueuePlayback(ByteArray(4800) { 1 }) } // her voice, frame after frame
        audio.setCaptureMode(CaptureMode.FULL) // the boss switches between push-to-talk and continuous
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        audio.setCaptureMode(CaptureMode.OFF) // the link is lost, or the conversation ends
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
        audio.setCaptureMode(CaptureMode.FULL)
        assertEquals("the conversation routes through the speaker", AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
        manager.mode = AudioManager.MODE_IN_CALL
        audio.onAudioModeChanged(AudioManager.MODE_IN_CALL)
        manager.mode = AudioManager.MODE_IN_COMMUNICATION // the call ends; the conversation goes on
        audio.onAudioModeChanged(AudioManager.MODE_IN_COMMUNICATION)
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
        audio.setCaptureMode(CaptureMode.OFF)
        assertNull("the route is given back with the conversation", manager.communicationDevice)

        audio.setCaptureMode(CaptureMode.FULL)
        manager.mode = AudioManager.MODE_IN_CALL
        audio.onAudioModeChanged(AudioManager.MODE_IN_CALL)
        audio.setCaptureMode(CaptureMode.OFF) // the conversation ends during the call
        manager.mode = AudioManager.MODE_IN_COMMUNICATION
        audio.onAudioModeChanged(AudioManager.MODE_IN_COMMUNICATION)
        assertNull("and after a call that outlived the conversation", manager.communicationDevice)
    }

    @Test
    fun aCancellerThatCannotBeSwitchedOnIsNoReference() {
        ShadowAudioEffectSwitch.switchesOn = false
        val audio = audio()
        audio.setCaptureMode(CaptureMode.FULL)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertFalse("it does not cancel", audio.cancelsEcho)
        assertEquals("and the gateway is told so", listOf(false), told)
        audio.setCaptureMode(CaptureMode.OFF)
        ShadowAudioEffectSwitch.switchesOn = true
    }

    @Test
    fun aPhoneCallTakesTheAudioModeAndAnOpenConversationGetsItBackAfterwards() {
        val audio = audio()
        audio.setCaptureMode(CaptureMode.FULL)
        assertTrue(audio.inCallMode)
        manager.mode = AudioManager.MODE_RINGTONE // as telephony does it: it takes the audio mode from Velody
        audio.onAudioModeChanged(AudioManager.MODE_RINGTONE)
        manager.mode = AudioManager.MODE_IN_CALL
        audio.onAudioModeChanged(AudioManager.MODE_IN_CALL)
        assertFalse("given up for the call", audio.inCallMode)
        assertTrue("and still listening for the call to end", audio.hearsAudioModes)
        assertEquals(AudioManager.MODE_IN_CALL, manager.mode) // Velody puts nothing of its own back over the call
        manager.mode = AudioManager.MODE_IN_COMMUNICATION // the call is over; the system returns to our own request
        audio.onAudioModeChanged(AudioManager.MODE_IN_COMMUNICATION)
        assertTrue("the conversation that is still open is a call again", audio.inCallMode)
        audio.setCaptureMode(CaptureMode.OFF)
        assertFalse("nothing listens once no conversation is open", audio.hearsAudioModes)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aConversationThatEndsDuringAPhoneCallLeavesNothingBehindAfterwards() {
        val audio = audio()
        audio.setCaptureMode(CaptureMode.FULL)
        manager.mode = AudioManager.MODE_IN_CALL
        audio.onAudioModeChanged(AudioManager.MODE_IN_CALL)
        audio.setCaptureMode(CaptureMode.OFF) // the link drops, or the boss goes idle, while the call lasts
        assertFalse(audio.inCallMode)
        manager.mode = AudioManager.MODE_IN_COMMUNICATION // the system would hand the mode back to a session that is gone
        audio.onAudioModeChanged(AudioManager.MODE_IN_COMMUNICATION)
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
        audio.setCaptureMode(CaptureMode.FULL)
        assertNull("its call link is never asked for", manager.communicationDevice)
        assertEquals("the call audio mode would take the music off it", AudioManager.MODE_NORMAL, manager.mode)
        assertFalse(audio.inCallMode)
        assertEquals(listOf(AudioInUse(false, "builtin_mic", "bt_a2dp")), inUse)
        audio.setCaptureMode(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aBluetoothHeadsetStillTalksThroughItsOwnMicrophone() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET)
        val audio = audio()
        audio.setCaptureMode(CaptureMode.FULL)
        assertEquals(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, manager.communicationDevice?.type)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertEquals(listOf(AudioInUse(true, "bt_sco", "bt_sco")), inUse)
        audio.setCaptureMode(CaptureMode.OFF)
        assertNull(manager.communicationDevice)
    }

    @Test
    fun aBluetoothDeviceThatDoesNotSayWhatItIsIsTakenForALoudspeaker() {
        connectBluetooth(null)
        val audio = audio()
        audio.setCaptureMode(CaptureMode.FULL)
        assertNull(manager.communicationDevice)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    private fun settle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))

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
        audio.setCaptureMode(CaptureMode.FULL)
        settle()
        inUse.clear()
        switchBluetoothOff()
        settle()
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, manager.communicationDevice?.type)
        assertEquals("told once, with no moment of nothing", listOf(AudioInUse(true, "builtin_mic", "builtin_speaker")), inUse)
        audio.setCaptureMode(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aHeadsetPutOnDuringAConversationTakesOverFromTheLoudspeaker() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val audio = audio()
        audio.setCaptureMode(CaptureMode.FULL)
        settle()
        switchBluetoothOff() // the headset takes the music, then the calls
        val worn = BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET
        shadow.addOutputDevice(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, worn), true)
        val calls = bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, worn)
        shadow.addAvailableCommunicationDevice(calls, true)
        shadow.addOutputDevice(calls, true)
        settle()
        assertEquals(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, manager.communicationDevice?.type)
        assertEquals(AudioInUse(true, "bt_sco", "bt_sco"), inUse.last())
    }

    @Test
    fun aLoudspeakerSwitchedOnDuringAConversationGetsTheMusicBack() {
        shadow.addAvailableCommunicationDevice(speaker(), false)
        val audio = audio()
        audio.setCaptureMode(CaptureMode.FULL)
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
        audio.setCaptureMode(CaptureMode.FULL)
        settle()
        manager.mode = AudioManager.MODE_IN_CALL
        audio.onAudioModeChanged(AudioManager.MODE_IN_CALL)
        switchBluetoothOff() // the loudspeaker goes during the call
        settle()
        assertEquals("nothing of ours over the call", AudioManager.MODE_IN_CALL, manager.mode)
        manager.mode = AudioManager.MODE_NORMAL
        audio.onAudioModeChanged(AudioManager.MODE_NORMAL)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertEquals(AudioInUse(true, "builtin_mic", "builtin_speaker"), inUse.last())
        audio.setCaptureMode(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun herVoiceFromALoudspeakerDoesNotReachTheGatewayAndHisVoiceBeforeAndAfterDoes() {
        connectBluetooth(BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        val heard = java.util.concurrent.ConcurrentLinkedQueue<Boolean>()
        val audio = DuplexAudio(context)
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
            audio.setCaptureMode(CaptureMode.FULL)
            waitFor(true)
            repeat(3) { audio.enqueuePlayback(ByteArray(6400) { 20 }) }
            waitFor(false)
            waitFor(true)
        } finally {
            DuplexAudio.debugCapture = null
            audio.release()
        }
    }

    @Test
    fun aRingingPhoneLeavesAConversationThatBeginsAnywayNormalAtItsEnd() {
        val audio = audio()
        manager.mode = AudioManager.MODE_RINGTONE // saved by nobody: the conversation opens during the ring
        audio.onAudioModeChanged(AudioManager.MODE_RINGTONE)
        audio.setCaptureMode(CaptureMode.FULL)
        audio.setCaptureMode(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }
}

/** Android 11: the mode listener exists since API 31 only; a conversation must still open there. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [30], application = android.app.Application::class, shadows = [ShadowEchoCanceler::class, ShadowAudioEffectSwitch::class]) // the app class registers a receiver that Android 11 wants a permission for
class DuplexAudioOnAndroid11Test {
    @Test
    fun aConversationOpensOnAndroid11() {
        val context: Context = ApplicationProvider.getApplicationContext()
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).grantPermissions(android.Manifest.permission.RECORD_AUDIO)
        val manager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
        val audio = DuplexAudio(context)
        audio.setCaptureMode(CaptureMode.FULL)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertTrue(audio.inCallMode)
        audio.setCaptureMode(CaptureMode.OFF)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }
}
