package io.github.yhzion.velody.voice

import android.content.Context
import android.content.Intent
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
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowApplication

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

    private fun stopped(): Intent? = shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).nextStoppedService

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
        assertEquals("the idle session has none, its end says so, the conversation's has", listOf(false, false, true), told)
        assertTrue(link.sent("set_mode").last().getBoolean("aecho"))
    }

    @Test
    fun aLostLinkEndsTheCallModeButKeepsTheServiceForWhenTheLinkReturns() {
        goOnline()
        controller.onOrbLongPress()
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertNull("nothing was stopped", stopped())
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertNull("the foreground service outlives the link: a background app could not start it again", stopped())
        // While the link is down nothing asks for the call mode: not the app resuming, not the orb.
        controller.onPermissionsChanged()
        controller.onOrbTap()
        controller.onOrbLongPress()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        goOnline()
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
    }
}
