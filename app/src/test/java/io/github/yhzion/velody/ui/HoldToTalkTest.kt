package io.github.yhzion.velody.ui

import androidx.activity.ComponentActivity
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTouchInput
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** While the microphone is muted he talks for as long as he holds the screen; every other touch is for what lies there. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h751dp-notnight-420dpi")
class HoldToTalkTest {
    private val compose = createAndroidComposeRule<ComponentActivity>().also { it.mainClock.autoAdvance = false }

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

    private val done = mutableListOf<String>()
    private val controller = object : PreviewVoiceController(UiState(connection = Connection.ONLINE)) {
        override fun onHold() {
            done += "hold"
        }

        override fun onRelease() {
            done += "release"
        }

        override fun onOrbTap() {
            done += "tap"
        }

        override fun toggleMute() {
            done += "mute"
            set(ui.value.copy(mode = if (ui.value.mode == Mode.CONTINUOUS) Mode.IDLE else Mode.CONTINUOUS))
        }
    }

    /** The screen with a button as large as the screen under his finger. */
    private var shown by mutableStateOf(true)

    private fun overAButton() {
        compose.setContent {
            if (shown) Box(Modifier.fillMaxSize().testTag("screen").holdToTalk(controller)) {
                Box(Modifier.fillMaxSize().clickable { done += "click" })
            }
        }
        pass(50)
    }

    private fun pass(ms: Long) = compose.mainClock.advanceTimeBy(ms)

    @Test
    fun aLongTouchTalksUntilTheFingerIsLiftedAndPressesNothing() {
        overAButton()
        val screen = compose.onNodeWithTag("screen")
        screen.performTouchInput { down(center) }
        pass(HOLD_MS - 50)
        assertEquals("not yet", emptyList<String>(), done)
        pass(100)
        assertEquals(listOf("hold"), done)
        screen.performTouchInput { moveBy(Offset(300f, 0f)) } // a hand is not still while he speaks
        pass(5_000)
        assertEquals(listOf("hold"), done)
        screen.performTouchInput { up() }
        pass(500)
        assertEquals("and the button below was not pressed", listOf("hold", "release"), done)
    }

    @Test
    fun aShortTouchADragAndTwoFingersAreForWhatLiesBelow() {
        overAButton()
        val screen = compose.onNodeWithTag("screen")
        screen.performTouchInput {
            down(center)
            advanceEventTime(80)
            up()
        }
        pass(1_000)
        assertEquals(listOf("click"), done)
        done.clear()
        screen.performTouchInput {
            down(center)
            moveBy(Offset(0f, 200f))
        }
        pass(1_000)
        screen.performTouchInput { up() }
        screen.performTouchInput {
            down(0, center)
            down(1, center + Offset(200f, 0f))
        }
        pass(1_000)
        screen.performTouchInput { up(0); up(1) }
        pass(500)
        assertEquals(emptyList<String>(), done.filter { it != "click" })
    }

    @Test
    fun aTouchThatIsTakenAwayAndAScreenThatGoesEndTheTalk() {
        overAButton()
        val screen = compose.onNodeWithTag("screen")
        screen.performTouchInput { down(center) }
        pass(HOLD_MS + 50)
        screen.performTouchInput { cancel() }
        pass(50)
        assertEquals(listOf("hold", "release"), done)
        screen.performTouchInput { down(center) }
        pass(HOLD_MS + 50)
        compose.runOnUiThread {
            shown = false
            Snapshot.sendApplyNotifications()
        }
        pass(100)
        assertEquals(listOf("hold", "release", "hold", "release"), done)
    }

    private fun wholeScreen() {
        compose.setContent {
            VelodyRoot(controller, startWithPermissionIntro = false, onPermissionIntroDismissed = {}, onRequestPermissions = {})
        }
        pass(500)
    }

    @Test
    fun theScreenTalksOnlyWhileItIsMutedAndTheButtonChangesThat() {
        wholeScreen()
        val button = compose.onNodeWithContentDescription("마이크")
        button.assertIsOff()
        for (at in listOf(Offset(0.5f, 0.46f), Offset(0.1f, 0.8f))) { // on her, and beside her
            compose.onRoot().performTouchInput { down(Offset(width * at.x, height * at.y)) }
            pass(HOLD_MS + 50)
            compose.onRoot().performTouchInput { up() }
            pass(100)
            assertEquals("at $at", listOf("hold", "release"), done)
            done.clear()
        }
        button.performClick()
        pass(100)
        button.assertIsOn()
        assertEquals("the button is no place to talk", listOf("mute"), done)
        compose.onRoot().performTouchInput { down(Offset(width * 0.1f, height * 0.8f)) }
        pass(1_000)
        compose.onRoot().performTouchInput { up() }
        assertEquals("unmuted he is heard anyway", listOf("mute"), done)
    }

    @Test
    fun theEdgeIsLitForAsLongAsHeIsReallyHeard() {
        wholeScreen()
        compose.onNodeWithTag("held-edge").assertDoesNotExist()
        controller.set(controller.ui.value.copy(mode = Mode.TAP)) // held, but the microphone is not open yet
        pass(200)
        compose.onNodeWithTag("held-edge").assertDoesNotExist()
        controller.set(controller.ui.value.copy(hearing = true, micLevel = 0.4f))
        pass(200)
        compose.onNodeWithTag("held-edge").assertExists()
        controller.set(controller.ui.value.copy(hearing = false))
        pass(1_000)
        compose.onNodeWithTag("held-edge").assertDoesNotExist()
    }
}
