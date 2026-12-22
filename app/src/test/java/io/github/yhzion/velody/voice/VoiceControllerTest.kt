package io.github.yhzion.velody.voice

import android.content.Context
import android.content.Intent
import io.github.yhzion.velody.VelodyService
import android.media.AudioManager
import android.media.audiofx.AcousticEchoCanceler
import androidx.test.core.app.ApplicationProvider
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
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
    val sent = mutableListOf<JSONObject>()
    override var isOnline = false

    override fun connect(host: String, token: String) {}

    override fun sendText(text: String): Boolean {
        sent.add(JSONObject(text))
        return isOnline
    }

    override fun sendBinary(bytes: ByteArray): Boolean = isOnline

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

    private fun goOnline() {
        link.isOnline = true
        hooks.onConnection(Connection.ONLINE)
        hooks.onOpen()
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
        goOnline() // idle, waiting for the wake call: the gateway may open the conversation itself
        val hello = link.sent("hello").single()
        assertEquals("idle", hello.getString("mode"))
        assertTrue("declared for a conversation, not for the idle mode of this moment", hello.getBoolean("aecho"))
    }

    @Test
    fun thePhoneTellsTheGatewayWhatItsAudioReallyHasWheneverASessionStartsOrEnds() {
        goOnline()
        assertEquals("the idle session has no canceller", listOf(false), link.sent("aecho").map { it.getBoolean("aecho") })
        controller.onOrbLongPress()
        val told = link.sent("aecho").map { it.getBoolean("aecho") }
        assertEquals("the idle session has none and the conversation's has, with no moment of none in between", listOf(false, true), told)
        assertTrue(link.sent("set_mode").last().getBoolean("aecho"))
    }

    @Test
    fun theServiceIsStartedWhileTheGatewayIsStillUnreachable() {
        // Nothing was said to the link yet: the app opened with the gateway away.
        assertTrue("the microphone service is there before the boss leaves the app", isService(app.peekNextStartedService()))
    }

    @Test
    fun aLostLinkKeepsTheServiceRunningSoItNeedNotBeStartedFromTheBackgroundLater() {
        goOnline()
        controller.onOrbLongPress()
        drainStarted()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        goOnline()
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertFalse("the service was never started again: it ran through the drop", isService(app.peekNextStartedService()))
    }

    @Test
    fun resumingTheAppWhileTheLinkIsDownDoesNotOpenTheMicrophoneOrTheCallMode() {
        goOnline()
        controller.onOrbLongPress()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        controller.onPermissionsChanged() // every onResume
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun theOrbWhileTheLinkIsDownDoesNotOpenTheCallMode() {
        goOnline()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        controller.onOrbLongPress()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        controller.onOrbTap()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun afterAReconnectHelloComesBeforeWhatTheAudioReports() {
        goOnline()
        controller.onOrbLongPress()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        link.sent.clear()
        goOnline()
        val types = link.sent.map { it.optString("type") }
        assertTrue("hello is the first word of the new link", types.first() == "hello")
        assertTrue("the real state of the audio session follows the declaration", types.indexOf("hello") < types.indexOfFirst { it == "aecho" })
    }
}
