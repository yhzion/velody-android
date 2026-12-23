package io.github.yhzion.velody.voice

import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.AudioEffect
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

/** The real audio path of [DuplexAudio] on Robolectric: the call audio mode of a conversation and what the phone tells the gateway. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [ShadowEchoCanceler::class, ShadowAudioEffectSwitch::class])
class DuplexAudioTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val shadow get() = shadowOf(context.getSystemService(Context.AUDIO_SERVICE) as AudioManager)
    private val manager get() = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val told = mutableListOf<Boolean>()


    @Before
    fun up() {
        ShadowLog.stream = System.out
        told.clear()
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).grantPermissions(android.Manifest.permission.RECORD_AUDIO)
    }

    private fun audio(): DuplexAudio = DuplexAudio(context).also {
        it.listener = object : DuplexAudio.Listener {
            override fun onEchoReference(on: Boolean) {
                told.add(on)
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
