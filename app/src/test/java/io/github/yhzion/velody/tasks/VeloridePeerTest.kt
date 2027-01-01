package io.github.yhzion.velody.tasks

import android.app.Activity
import android.content.Intent
import androidx.activity.result.ActivityResult
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class VeloridePeerTest {
    private val own = "io.github.yhzion.velody"
    private val peer = "io.github.yhzion.veloride"
    private val pin = "3174ed872b3dc1771e87e1e2d5a22f9ca5235255a9ee67b653628449d761d013"

    @Test
    fun releaseUsesTheWholeShippedCertificateAndDebugOnlyItsOwnSigner() {
        fun trusted(client: String, server: String, actual: String, same: Boolean) = VeloridePeer.trusted(
            client, server, { digest -> digest.joinToString("") { "%02x".format(it) } == actual }, { same },
        )
        assertTrue(trusted(own, peer, pin, false))
        assertFalse(trusted(own, peer, pin.dropLast(1) + "4", true))
        assertTrue(trusted("$own.debug", "$peer.debug", "", true))
        assertFalse(trusted("$own.debug", "$peer.debug", pin, false))
        assertFalse(trusted(own, "$peer.debug", pin, true))
        assertFalse(trusted("$own.debug", peer, pin, true))
        assertFalse(trusted("$own.dev", peer, pin, true))
        assertFalse(trusted(own, "$peer.other", pin, true))
    }

    @Test
    fun bothIntentsStayInTaskAndOnlyTheTypedResultCanReturnACode() {
        val goal = "  확인\n원래 내용  "
        val nonce = "a".repeat(32)
        for (suffix in listOf("", ".debug")) {
            val intent = VeloridePeer.intent(own + suffix, TaskOffer(nonce, goal, true))
            assertEquals(peer + suffix, intent.`package`)
            assertEquals("$peer.action.HAND_OFF_TASK", intent.action)
            assertTrue(intent.hasCategory(Intent.CATEGORY_DEFAULT))
            assertEquals(0, intent.flags and Intent.FLAG_ACTIVITY_NEW_TASK)
            assertEquals(1, intent.getIntExtra("v", 0))
            assertEquals(goal, intent.getStringExtra("text"))
            assertEquals(nonce, intent.getStringExtra("launch"))
            assertTrue(intent.getBooleanExtra("spoken", false))
        }
        val result = Intent().putExtra("launch", nonce).putExtra("invitation", "code")
        fun from(code: Int) = VeloridePeer.result(ActivityResult(code, result))
        assertEquals("code", from(Activity.RESULT_OK)?.invitation)
        assertNull(from(Activity.RESULT_CANCELED)?.invitation)
        result.putExtra("invitation", 7)
        assertNull(from(Activity.RESULT_OK)?.invitation)
        result.putExtra("invitation", "code").putExtra("extra", "secret")
        assertNull(from(Activity.RESULT_OK))
        assertNull(VeloridePeer.result(ActivityResult(Activity.RESULT_OK, null)))
    }
}
