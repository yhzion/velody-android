package io.github.yhzion.velody.ui

import android.Manifest
import android.app.NotificationManager
import android.provider.Settings as AndroidSettings
import androidx.activity.ComponentActivity
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performSemanticsAction
import androidx.lifecycle.Lifecycle
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.Settings
import io.github.yhzion.velody.voice.UiState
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
    private var starts = 0
    private val controller = object : PreviewVoiceController(UiState(settings = Settings(token = "open-sesame"))) {
        override fun startResident() {
            starts++ // The controller may refuse. Only its state can change the button to Stop.
        }

        override fun toggleMute() {
            error("Starting a resident conversation is not a mute toggle")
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
            )
        }
    }

    private val cast get() = compose.onNodeWithContentDescription("화면 송출")
    private val start get() = compose.onNodeWithText("연속 대화 시작")
    private val app get() = shadowOf(compose.activity.application)

    @Test
    fun `only a resumed tap can start and only the resident state offers a full stop`() {
        app.grantPermissions(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS)
        controller.set(controller.ui.value.copy(mode = Mode.CONTINUOUS))
        show()
        compose.onNodeWithText("중지").assertDoesNotExist()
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
        compose.onNodeWithText("중지").performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle {
            assertFalse(controller.ui.value.powered)
            assertFalse(open)
            assertEquals(0, requests)
            assertEquals(1, starts)
        }
    }

    @Test
    fun `missing microphone or notification permission requires another tap after the grant`() {
        app.denyPermissions(Manifest.permission.RECORD_AUDIO)
        app.grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        show()
        start.performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle { assertEquals(1, requests) }
        app.grantPermissions(Manifest.permission.RECORD_AUDIO)
        app.denyPermissions(Manifest.permission.POST_NOTIFICATIONS)
        start.performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle { assertEquals(2, requests) }
        compose.onNodeWithText("알림 설정 열기").assertExists()
        compose.activityRule.scenario.moveToState(Lifecycle.State.STARTED)
        app.grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        compose.activityRule.scenario.moveToState(Lifecycle.State.RESUMED)
        compose.runOnIdle { assertEquals(0, starts) }
        start.performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle { assertEquals(1, starts) }
    }

    @Test
    fun `blocked notifications and the optional cursor lead to separate Android settings without starting`() {
        app.grantPermissions(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS)
        shadowOf(compose.activity.getSystemService(NotificationManager::class.java)).setNotificationsEnabled(false)
        show()
        start.performSemanticsAction(SemanticsActions.OnClick)
        compose.onNodeWithText("알림 설정 열기").performSemanticsAction(SemanticsActions.OnClick)
        val notifications = app.nextStartedActivity
        assertEquals(AndroidSettings.ACTION_APP_NOTIFICATION_SETTINGS, notifications.action)
        assertEquals(compose.activity.packageName, notifications.getStringExtra(AndroidSettings.EXTRA_APP_PACKAGE))
        compose.onNodeWithText("접근성 설정 열기").performSemanticsAction(SemanticsActions.OnClick)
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
        compose.onNodeWithText("화면이 준비되면 켤 수 있어요").assertExists()
        broadcast = Broadcast(enabled = false, watching = false)
        cast.assertIsEnabled().assertIsOff().performSemanticsAction(SemanticsActions.OnClick)
        compose.runOnIdle { assertEquals(listOf(true to false), asked) }
        cast.assertDoesNotExist()
    }

    @Test
    fun `the switch follows the page and not the touch`() {
        broadcast = Broadcast(enabled = true, watching = false)
        show()
        compose.onNodeWithText("발표 화면 연결을 기다리고 있어요").assertExists()
        broadcast = Broadcast(enabled = true, watching = true)
        compose.onNodeWithText("발표 화면에 송출하고 있어요").assertExists()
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
        compose.onNodeWithContentDescription("날짜와 시간 표시").assertIsOn().performSemanticsAction(SemanticsActions.OnClick)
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
