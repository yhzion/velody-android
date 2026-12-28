package io.github.yhzion.velody.ui

import androidx.activity.ComponentActivity
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.yhzion.velody.voice.Choice
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.HerWords
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.Question
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceState
import io.github.yhzion.velody.voice.readingMs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h751dp-notnight-420dpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class WordsCardTest {
    private val compose = createAndroidComposeRule<ComponentActivity>().also { it.mainClock.autoAdvance = false }

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

    private val long = "오늘은 맑고 낮에는 따뜻해요. 저녁에는 바람이 불어요. ".repeat(20)
    private val controller = PreviewVoiceController(UiState(connection = Connection.ONLINE, heardNow = false))

    private fun pass(ms: Long) = compose.mainClock.advanceTimeBy(ms)

    private fun say(text: String, speaking: Boolean = false, answer: Int = 1) {
        controller.set(
            controller.ui.value.copy(words = HerWords(text, answer), state = if (speaking) VoiceState.SPEAKING else VoiceState.LISTENING),
        )
        pass(600)
    }

    private fun show() {
        compose.setContent { VelodyRoot(controller, false, {}, {}) }
        pass(100)
    }

    private val card get() = compose.onNodeWithTag("words")
    private val shown get() = compose.onAllNodesWithTag("words").fetchSemanticsNodes().isNotEmpty()
    private val away get() = controller.ui.value.words.away
    private fun SemanticsNodeInteraction.scrolled() = fetchSemanticsNode().config[SemanticsProperties.VerticalScrollAxisRange]
    private fun atEnd() = card.scrolled().let { it.value() >= it.maxValue() - 1 }

    @Test
    fun herWordsStandOnTheScreenOnlyWhileSheIsNotHeard() {
        controller.set(controller.ui.value.copy(heardNow = true))
        show()
        say("맑아요")
        assertFalse(shown)
        controller.set(controller.ui.value.copy(heardNow = false))
        pass(600)
        assertTrue(shown)
        val config = card.fetchSemanticsNode().config
        assertTrue("a screen reader reads it", config.contains(SemanticsProperties.LiveRegion))
    }

    @Test
    fun itStaysToBeReadCountedFromTheLastWordAndNotWhileSheSpeaks() {
        show()
        say("가".repeat(100), speaking = true)
        pass(60_000)
        assertFalse("she is not done", away)
        say("가".repeat(100))
        pass(readingMs("가".repeat(100)) - 2_000)
        assertFalse(away)
        say("가".repeat(101)) // another word: counted anew
        pass(readingMs("가".repeat(101)) - 2_000)
        assertFalse(away)
        pass(2_000)
        assertTrue(away)
        assertFalse(shown)
    }

    @Test
    fun aTouchPutsItAway() {
        show()
        say("맑아요")
        card.performTouchInput { down(center); up() }
        pass(600)
        assertTrue(away)
    }

    @Test
    fun aRestingFingerHoldsItAndPutsNothingAway() {
        show()
        say("맑아요")
        card.performTouchInput { down(center) }
        pass(60_000)
        assertFalse(away)
        card.performTouchInput { up() }
        pass(1_000)
        assertFalse("nor when it is lifted", away)
    }

    @Test
    fun scrollingHoldsIt() {
        show()
        say(long)
        card.performTouchInput { down(center); moveBy(Offset(0f, -60f)); moveBy(Offset(0f, -60f)) }
        pass(readingMs(long) + 5_000)
        assertFalse(away)
        card.performTouchInput { advanceEventTime(1_000); up() }
        pass(1_000)
        assertFalse(away)
    }

    @Test
    fun itFollowsTheEndWhileWordsComeUnlessHeHasScrolledUp() {
        show()
        say("가", speaking = true)
        say(long, speaking = true)
        assertTrue("long enough to scroll", card.scrolled().maxValue() > 0)
        assertTrue(atEnd())
        say(long + long.take(200), speaking = true)
        assertTrue(atEnd())
        card.performTouchInput { down(center); moveBy(Offset(0f, 200f)); moveBy(Offset(0f, 200f)); advanceEventTime(1_000); up() }
        pass(2_000)
        val at = card.scrolled().value()
        assertFalse(atEnd())
        say(long + long, speaking = true)
        assertEquals("where he reads", at, card.scrolled().value(), 1f)
        say("새 답 $long", speaking = true, answer = 2)
        assertEquals("a new answer from its top", 0f, card.scrolled().value(), 1f)
    }

    private fun layout(text: String): TextLayoutResult {
        val results = mutableListOf<TextLayoutResult>()
        compose.onNodeWithText(text.trim(), useUnmergedTree = true).fetchSemanticsNode().config[SemanticsActions.GetTextLayoutResult].action!!(results)
        return results.single()
    }

    @Test
    fun moreThanTwoLinesBeginAtTheLeftAndNoWordIsCut() {
        show()
        say("맑아요")
        assertEquals(TextAlign.Center, layout("맑아요").layoutInput.style.textAlign)
        say(long)
        val lines = layout(long)
        assertTrue(lines.lineCount > 2)
        assertEquals(TextAlign.Start, lines.layoutInput.style.textAlign)
        val drawn = lines.layoutInput.text.text
        for (line in 0 until lines.lineCount - 1) {
            val end = lines.getLineEnd(line)
            assertTrue("cut within a word: ${drawn.substring(end - 5, end + 5)}", drawn[end - 1].isWhitespace())
        }
    }

    private fun bounds(tag: String): Rect = compose.onNodeWithTag(tag).fetchSemanticsNode().boundsInRoot

    @Test
    fun itCoversNeitherTheQuestionNorTheTwoButtons() {
        show() // without the page the native question card is shown
        say(long)
        val mic = compose.onNodeWithContentDescription("Microphone").fetchSemanticsNode().boundsInRoot
        val voice = compose.onNodeWithContentDescription("Velody's voice").fetchSemanticsNode().boundsInRoot
        assertFalse(bounds("words").overlaps(mic))
        assertFalse(bounds("words").overlaps(voice))
        controller.set(controller.ui.value.copy(question = Question("q", "보낼까요? ".repeat(10), listOf(Choice("네", "yes"), Choice("아니요", "no")))))
        pass(600)
        assertFalse(bounds("words").overlaps(bounds("question")))
        assertTrue("and can still be read", bounds("words").height > 100)
    }

    @Test
    fun overASongItIsSmallAndKeepsOffThePlayersControls() {
        for ((w, h) in listOf(475.dp to 751.dp, 821.dp to 1088.dp, 751.dp to 475.dp, 1088.dp to 821.dp, 320.dp to 640.dp)) {
            for (asked in listOf(false, true)) {
                val place = wordsPlace(w, h, 2_000.dp, 2_000.dp, asked, player = true)
                val says = "$w x $h, asked $asked: $place"
                assertTrue(says, place.maxHeight <= 112.dp && place.maxHeight > 60.dp)
                val bottom: Dp = place.y + place.maxHeight
                val deck = 160.dp // the deck at the top left ends there
                if (!place.side) {
                    assertTrue(says, place.y >= deck)
                    assertTrue(says, bottom <= h - 166.dp) // the transport begins there
                } else {
                    assertTrue(says, bottom <= h - 88.dp) // transport or stop button at the foot
                    if (asked) assertTrue(says, place.y >= deck)
                }
            }
        }
    }
}
