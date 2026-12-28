package io.github.yhzion.velody.ui

import android.Manifest
import android.app.NotificationManager
import android.provider.Settings as AndroidSettings
import androidx.activity.ComponentActivity
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performSemanticsAction
import androidx.lifecycle.Lifecycle
import io.github.yhzion.velody.BuildConfig
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.Settings
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.WakeState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** Conversation, the optional cursor and screen sharing are independent choices in the settings. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h900dp")
class StandbySettingsTest {
    private val compose = createAndroidComposeRule<ComponentActivity>()

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

    private var requests = 0
    private val residentRequests = mutableListOf<List<String>>()
    private var starts = 0
    private var mutes = 0
    private val controller = object : PreviewVoiceController(UiState(settings = Settings(token = "open-sesame"))) {
        override fun startResident() {
            starts++ // The controller may refuse. Only its state can change the button to Stop.
        }

        override fun toggleMute() {
            error("A start or mute action must not toggle the microphone")
        }

        override fun mute() {
            mutes++
        }

        override fun power(on: Boolean) {
            assertFalse("Starting a resident conversation is not power on", on)
            super.power(on)
        }
    }
    private var broadcast by mutableStateOf<Broadcast?>(null)
    private var open by mutableStateOf(true)

    /** What was asked of the page, and whether the settings were still open then. */
    private val asked = mutableListOf<Pair<Boolean, Boolean>>()

    private fun show() = compose.setContent {
        val ui by controller.ui.collectAsState()
        if (open) VelodyTheme {
            SettingsSheet(
                ui = ui,
                controller = controller,
                broadcast = broadcast,
                onBroadcast = { asked += it to open },
                onDismiss = { open = false },
                onRequestPermissions = { requests++ },
                onRequestResidentPermissions = { residentRequests += it.toList() },
            )
        }
    }

    /** The whole screen never stops moving, so its clock is advanced by hand. */
    private fun showScreen() {
        compose.mainClock.autoAdvance = false
        compose.setContent { VelodyTheme { VelodyRoot(controller, false, {}, {}) } }
        drawn()
    }

    private fun drawn() = compose.mainClock.advanceTimeBy(200)

    private val cast get() = compose.onNodeWithContentDescription("Cast screen")
    private val start get() = compose.onNodeWithText("Start continuous conversation")
    private val app get() = shadowOf(compose.activity.application)

    @Test
    fun `only a resumed tap can start and only the resident state offers a full stop`() {
        app.grantPermissions(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS)
        controller.set(controller.ui.value.copy(mode = Mode.CONTINUOUS))
        show()
        compose.onNodeWithText("Stop").assertDoesNotExist()
        val tap = start.fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        compose.activityRule.scenario.moveToState(Lifecycle.State.STARTED)
        compose.runOnUiThread { tap() }
        compose.activityRule.scenario.moveToState(Lifecycle.State.RESUMED)
        compose.runOnIdle { assertEquals(0, starts) }

        start.performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle { assertEquals(1, starts) }
        start.assertExists()
        controller.set(controller.ui.value.copy(resident = true, mode = Mode.IDLE))
        start.assertDoesNotExist()
        compose.onNodeWithText("Stop").performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle {
            assertFalse(controller.ui.value.powered)
            assertFalse(open)
            assertEquals(0, requests)
            assertTrue(residentRequests.isEmpty())
            assertEquals(1, starts)
        }
    }

    @Test
    fun `granting permissions never opts into listening for a wake word`() {
        app.denyPermissions(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS)
        show()
        val wake = compose.onNodeWithText("Listen for ‘하이 벨로디’")
        wake.performSemanticsAction(SemanticsActions.OnClick)
        app.grantPermissions(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS)
        compose.runOnIdle {
            assertEquals(listOf(listOf(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS)), residentRequests)
            assertEquals(0, requests)
            assertFalse(controller.ui.value.resident)
        }
        wake.performSemanticsAction(SemanticsActions.OnClick)
        compose.onNodeWithText("Mute and stop wake detection").assertExists()
        compose.runOnIdle {
            assertEquals(1, residentRequests.size)
            assertFalse(controller.ui.value.phoneAccess)
            assertEquals(0, starts)
        }
    }

    @Test
    fun `missing microphone or notification permission requires another tap after the grant`() {
        val mic = Manifest.permission.RECORD_AUDIO
        val post = Manifest.permission.POST_NOTIFICATIONS
        app.denyPermissions(mic)
        app.grantPermissions(post)
        show()
        start.performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle {
            assertEquals(listOf(listOf(mic)), residentRequests)
            assertEquals(0, starts)
        }
        app.grantPermissions(mic)
        app.denyPermissions(post)
        start.performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle {
            assertEquals(listOf(listOf(mic), listOf(post)), residentRequests)
            assertEquals(0, requests)
        }
        compose.onNodeWithText("Open notification settings").assertExists()
        compose.activityRule.scenario.moveToState(Lifecycle.State.STARTED)
        app.grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        compose.activityRule.scenario.moveToState(Lifecycle.State.RESUMED)
        compose.runOnIdle { assertEquals(0, starts) }
        start.performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle {
            assertEquals(1, starts)
            assertEquals(listOf(listOf(mic), listOf(post)), residentRequests)
        }
    }

    @Test
    fun `an already drawn wake mute action still mutes after wake detection stops`() {
        controller.set(controller.ui.value.copy(resident = true, wake = WakeState.WAITING))
        show()
        val mute = compose.onNodeWithText("Mute and stop wake detection")
            .fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        compose.runOnIdle {
            controller.set(controller.ui.value.copy(wake = WakeState.OFF, mode = Mode.IDLE))
            mute()
            assertEquals(1, mutes)
        }
    }

    @Test
    fun `the microphone action follows what was drawn not the newer controller state`() {
        controller.set(controller.ui.value.copy(resident = true, wake = WakeState.WAITING))
        showScreen()
        val microphone = compose.onNodeWithContentDescription("Microphone").assertIsOn()
        val mute = microphone.fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
        compose.runOnIdle {
            controller.set(controller.ui.value.copy(wake = WakeState.OFF, mode = Mode.IDLE))
            mute()
            assertEquals(1, mutes)
        }
        drawn()
        microphone.assertIsOff()
    }

    @Test
    fun `settings distinguish wake detection unlock and reconnection`() {
        controller.set(controller.ui.value.copy(resident = true, wake = WakeState.WAITING))
        show()
        val waiting = compose.onNodeWithText("Listening for ‘하이 벨로디’ on this phone only. Unlock to talk. Muting also turns off wake detection.")
        val unlocking = compose.onNodeWithText("Waiting for unlock. No voice is sent.")
        waiting.assertExists()
        controller.set(controller.ui.value.copy(wake = WakeState.UNLOCKING))
        waiting.assertDoesNotExist()
        unlocking.assertExists()
        controller.set(controller.ui.value.copy(wake = WakeState.OFF, mode = Mode.CONTINUOUS, connection = Connection.OFFLINE))
        unlocking.assertDoesNotExist()
        compose.onNodeWithText("Reconnecting. No voice is sent until the connection is back.").assertExists()
    }

    @Test
    fun `the microphone describes wake detection unlock and reconnection separately`() {
        controller.set(controller.ui.value.copy(resident = true, wake = WakeState.WAITING))
        showScreen()
        val microphone = compose.onNodeWithContentDescription("Microphone")
        fun assertDescription(text: String) {
            drawn()
            assertEquals(text, microphone.assertIsOn().fetchSemanticsNode().config[SemanticsProperties.StateDescription])
        }
        assertDescription("On-device wake word. Tap to mute.")
        controller.set(controller.ui.value.copy(wake = WakeState.UNLOCKING))
        assertDescription("Waiting for unlock. Tap to mute.")
        controller.set(controller.ui.value.copy(wake = WakeState.OFF, mode = Mode.CONTINUOUS, connection = Connection.CONNECTING))
        assertDescription("Reconnecting. No voice is sent.")
        controller.set(controller.ui.value.copy(connection = Connection.ONLINE))
        assertDescription("On. Listening continuously")
    }

    @Test
    fun `phone tasks are one named switch and are disabled while muted`() {
        controller.set(controller.ui.value.copy(resident = true, mode = Mode.CONTINUOUS, phoneAccess = true))
        show()
        val title = "Phone tasks · test screens only"
        val toggle = compose.onNodeWithText(title)
        if (!BuildConfig.DEBUG) {
            toggle.assertDoesNotExist()
            return
        }
        val namedSwitch = hasText(title) and SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Switch)
        compose.onAllNodes(namedSwitch).assertCountEquals(1)
        toggle.assertIsEnabled().assertIsOn()
        controller.set(controller.ui.value.copy(mode = Mode.IDLE, phoneAccess = false))
        compose.onAllNodes(namedSwitch).assertCountEquals(1)
        toggle.assertIsNotEnabled().assertIsOff()
    }

    @Test
    fun `blocked notifications and the optional cursor lead to separate Android settings without starting`() {
        app.grantPermissions(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS)
        shadowOf(compose.activity.getSystemService(NotificationManager::class.java)).setNotificationsEnabled(false)
        show()
        start.performSemanticsAction(SemanticsActions.OnClick)
        compose.onNodeWithText("Open notification settings").performSemanticsAction(SemanticsActions.OnClick)
        val notifications = app.nextStartedActivity
        assertEquals(AndroidSettings.ACTION_APP_NOTIFICATION_SETTINGS, notifications.action)
        assertEquals(compose.activity.packageName, notifications.getStringExtra(AndroidSettings.EXTRA_APP_PACKAGE))
        compose.onNodeWithText("Open accessibility settings").performSemanticsAction(SemanticsActions.OnClick)
        assertEquals(AndroidSettings.ACTION_ACCESSIBILITY_SETTINGS, app.nextStartedActivity.action)
        compose.runOnIdle {
            assertEquals(0, requests)
            assertEquals(0, starts)
            assertTrue(asked.isEmpty())
        }
    }

    @Test
    fun `it can be switched on once the page is ready and the settings are gone before it starts`() {
        show()
        cast.assertIsNotEnabled().assertIsOff()
        compose.onNodeWithText("Available when the screen is ready").assertExists()
        broadcast = Broadcast(enabled = false, watching = false)
        cast.assertIsEnabled().assertIsOff().performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle { assertEquals(listOf(true to false), asked) }
        cast.assertDoesNotExist()
    }

    @Test
    fun `the switch follows the page and not the touch`() {
        broadcast = Broadcast(enabled = true, watching = false)
        show()
        compose.onNodeWithText("Waiting for the presentation display to connect").assertExists()
        broadcast = Broadcast(enabled = true, watching = true)
        compose.onNodeWithText("Casting to the presentation display").assertExists()
        cast.assertIsOn().performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle { assertEquals("turning it off leaves the settings open", listOf(false to true), asked) }
        cast.assertIsOn()
        broadcast = Broadcast(enabled = false, watching = false)
        cast.assertIsOff()
    }

    @Test
    fun `another setting starts nothing`() {
        broadcast = Broadcast(enabled = false, watching = false)
        show()
        compose.onNodeWithContentDescription("Show date and time").assertIsOn().performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle {
            assertFalse(controller.ui.value.settings.showClock)
            assertTrue(open)
            assertTrue(asked.isEmpty())
        }
    }

    @Test
    fun `the token is a password that cannot be read`() {
        show()
        val field = compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.Password)).fetchSemanticsNode()
        val written = field.config[SemanticsProperties.EditableText].text
        assertEquals("open-sesame".length, written.length)
        assertEquals("one sign for every letter", 1, written.toSet().size)
    }
}
