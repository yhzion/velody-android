package io.github.yhzion.velody.ui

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
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performSemanticsAction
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
import org.robolectric.annotation.Config

/** Showing the screen on the web page is asked for in the settings, which must not be seen there themselves. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h900dp")
class StandbySettingsTest {
    private val compose = createComposeRule()

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

    private val controller = PreviewVoiceController(UiState(settings = Settings(token = "open-sesame")))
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
                onRequestPermissions = {},
            )
        }
    }

    private val cast get() = compose.onNodeWithContentDescription("Cast screen")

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
