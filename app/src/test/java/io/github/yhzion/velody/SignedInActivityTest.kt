package io.github.yhzion.velody

import android.app.Application
import android.content.Intent
import android.net.Uri
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.core.app.ApplicationProvider
import io.github.yhzion.velody.ui.HostActivityRule
import io.github.yhzion.velody.ui.VelodyRoot
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** The way to a sign-in page in the browser and back. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h751dp")
class SignedInActivityTest {
    private val compose = createComposeRule()

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

    private class Heard : PreviewVoiceController(UiState()) {
        val brought = mutableListOf<Map<String, String>>()
        override fun signedIn(answer: Map<String, String>) {
            brought.add(answer)
        }
    }

    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val heard = Heard()

    @Before
    fun up() {
        VelodyRuntime.instance = heard
    }

    @After
    fun down() {
        VelodyRuntime.instance = null
    }

    private fun back(address: String) = Intent(Intent.ACTION_VIEW, Uri.parse(address)).setPackage(app.packageName)

    @Test
    fun `the browser finds the way back and what it brings goes to the gateway alone`() {
        val intent = back("msauth://${app.packageName}/kV2GU8xT7ZPyjzpLzuv8%2F%2B9mDoA%3D?code=0.AX%2Bb&state=microsoft.s_1&session_state=x")
        val found = app.packageManager.resolveActivity(intent.addCategory(Intent.CATEGORY_BROWSABLE), 0)
        assertEquals(SignedInActivity::class.java.name, found?.activityInfo?.name)
        val activity = Robolectric.buildActivity(SignedInActivity::class.java, intent).create().get()
        assertEquals(listOf(mapOf("state" to "microsoft.s_1", "code" to "0.AX+b")), heard.brought)
        assertTrue(activity.isFinishing)
        val shown = shadowOf(activity).nextStartedActivity
        assertEquals(MainActivity::class.java.name, shown.component?.className)
        val flags = Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP
        assertEquals("the tab over the app goes, the app itself stays", flags, shown.flags and flags)
        assertNull(shown.data)
        assertNull(shown.extras)
    }

    @Test
    fun `a refusal comes back too and what is no answer is passed to nobody`() {
        Robolectric.buildActivity(SignedInActivity::class.java, back("msauth://x/y?state=s&error=access_denied&error_description=AADSTS90095%3A+no&other=1")).create()
        assertEquals(mapOf("state" to "s", "error" to "access_denied", "error_description" to "AADSTS90095: no"), heard.brought.single())
        for (address in listOf("msauth://x/y", "msauth://x/y?code=c", "msauth:opaque?state=s")) {
            Robolectric.buildActivity(SignedInActivity::class.java, back(address)).create()
        }
        assertEquals(1, heard.brought.size)
    }

    @Test
    fun `an answer is passed on once though the system makes the activity anew`() {
        val state = android.os.Bundle()
        Robolectric.buildActivity(SignedInActivity::class.java, back("msauth://x/y?state=s&code=c")).create().saveInstanceState(state)
        Robolectric.buildActivity(SignedInActivity::class.java, back("msauth://x/y?state=s&code=c")).create(state)
        assertEquals(1, heard.brought.size)
    }

    @Test
    fun `the page opens in the browser and only once though the app is made anew`() {
        compose.mainClock.autoAdvance = false // the orb never comes to rest
        val restoration = StateRestorationTester(compose)
        restoration.setContent { VelodyRoot(heard, startWithPermissionIntro = false, onPermissionIntroDismissed = {}, onRequestPermissions = {}) }
        compose.mainClock.advanceTimeBy(100)
        assertNull(shadowOf(app).nextStartedActivity)
        heard.set(heard.ui.value.copy(signIn = "https://login.example/authorize?state=s"))
        compose.mainClock.advanceTimeBy(500)
        val opened = shadowOf(app).nextStartedActivity
        assertEquals(Intent.ACTION_VIEW to "https://login.example/authorize?state=s", opened.action to opened.dataString)
        assertNull("the system chooses the browser: it is no view of this app", opened.component)
        restoration.emulateSavedInstanceStateRestore()
        compose.mainClock.advanceTimeBy(500)
        assertNull(shadowOf(app).nextStartedActivity)
        assertNull(heard.ui.value.signIn)
        assertFalse(heard.brought.isNotEmpty())
    }
}
