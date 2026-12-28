package io.github.yhzion.velody.ui

import androidx.activity.ComponentActivity
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.text.TextLayoutResult
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.HerWords
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.ExternalResource
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import kotlin.math.abs

/** Font scale 1.5 as the phone applies it: large sizes grow less than small ones. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h751dp-notnight-420dpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class WordsCardLargeLettersTest {
    private val compose = createAndroidComposeRule<ComponentActivity>().also { it.mainClock.autoAdvance = false }
    private val large = object : ExternalResource() {
        override fun before() = RuntimeEnvironment.setFontScale(1.5f)
    }

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(large).around(HostActivityRule()).around(compose)

    @Test
    fun itKeepsOffTheButtonsAndShowsWholeLines() {
        val long = "오늘은 맑고 낮에는 따뜻해요. 저녁에는 바람이 불어요. ".repeat(20).trim()
        val controller = PreviewVoiceController(UiState(connection = Connection.ONLINE, heardNow = false, words = HerWords(long, 1)))
        compose.setContent { MaterialTheme { VelodyRoot(controller, false, {}, {}) } }
        compose.mainClock.advanceTimeBy(1_000)
        val words = compose.onNodeWithTag("words").fetchSemanticsNode().boundsInRoot
        for (button in listOf("Microphone", "Velody's voice")) {
            assertFalse(button, words.overlaps(compose.onNodeWithContentDescription(button).fetchSemanticsNode().boundsInRoot))
        }
        val results = mutableListOf<TextLayoutResult>()
        compose.onNodeWithText(long, useUnmergedTree = true).fetchSemanticsNode().config[SemanticsActions.GetTextLayoutResult].action!!(results)
        val text = results.single()
        val inside = words.height - 24 * compose.density.density
        val ends = (0 until text.lineCount).map { text.getLineBottom(it) }
        assertTrue("half a line: $inside, $ends", ends.any { abs(it - inside) <= 1.5f })
    }

    @Test
    fun theTwoButtonsStandSideBySideThoughOneWordHasToShrinkMore() {
        val controller = PreviewVoiceController(UiState(connection = Connection.ONLINE, mode = Mode.CONTINUOUS))
        compose.setContent { MaterialTheme { VelodyRoot(controller, false, {}, {}) } }
        compose.mainClock.advanceTimeBy(1_000)
        val mic = compose.onNodeWithContentDescription("Microphone").fetchSemanticsNode().boundsInRoot
        val voice = compose.onNodeWithContentDescription("Velody's voice").fetchSemanticsNode().boundsInRoot
        assertEquals("$mic $voice", mic.top, voice.top, 1f)
        assertEquals("$mic $voice", mic.bottom, voice.bottom, 1f)
    }
}
