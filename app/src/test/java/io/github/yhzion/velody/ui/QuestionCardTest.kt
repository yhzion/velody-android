package io.github.yhzion.velody.ui

import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import androidx.activity.ComponentActivity
import androidx.compose.ui.Modifier
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.getBoundsInRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.swipeUp
import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.click
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.performClick
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpRect
import androidx.compose.ui.unit.dp
import io.github.yhzion.velody.voice.Choice
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.Question
import io.github.yhzion.velody.voice.UiState
import org.junit.Test
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.rules.ExternalResource
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** The native question card, drawn over the orb's own place. The window is the screen: one class per orientation. */
abstract class QuestionCardCase {
    protected abstract val screen: Pair<Dp, Dp>
    protected open val fontScale: Float = 1f
    private val w get() = screen.first
    private val h get() = screen.second

    private val compose = createComposeRule()

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

    /** What lies under the card, counting the touches that reach it: the whole card takes a touch, only a button answers. */
    private class Behind(question: Question) : PreviewVoiceController(UiState(question = question)) {
        var touches = 0
    }

    private val asked = Question(
        "q7", "지금 확인한 내용으로 세션에 명령을 전달할까요, 아니면 먼저 더 확인해 볼까요?",
        listOf(Choice("전달해 줘", "전달해 줘"), Choice("먼저 더 확인해 줘", "먼저 더 확인해 줘"), Choice("아니요", "아니요")),
    )

    /** The page's own Velody, and the native orb's rest: centre of the width, 46 % of the height, 13 % of the short side. */
    private fun orb(touch: Boolean = false): DpRect {
        val r = minOf(w, h).value * 0.13f * (if (touch) 1.15f else 1f)
        val cx = w.value / 2f
        val cy = h.value * 0.46f
        return DpRect((cx - r).dp, (cy - r).dp, (cx + r).dp, (cy + r).dp)
    }

    private fun overlaps(a: DpRect, b: DpRect): Boolean =
        a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom

    private fun render(question: Question?): DpRect {
        compose.setContent { Scaled { QuestionCard(question, PreviewVoiceController(UiState(question = question)), Modifier.requiredSize(w, h)) } }
        compose.waitForIdle()
        return compose.onNodeWithTag("question").getBoundsInRoot()
    }

    @Test
    fun cardCoversNeitherTheOrbNorItsTouchAreaAndStaysOnTheScreen() {
        val card = render(asked)
        val whole = compose.onNodeWithTag("question").getUnclippedBoundsInRoot()
        assertTrue("card $card does not touch the orb or its touch area", !overlaps(card, orb(touch = true)))
        assertTrue("card $card stays below the strip of the clock and the gear and on the screen", card.left >= 0.dp && card.top >= 48.dp && card.right <= w && card.bottom <= h)
        val wholeW = whole.right - whole.left
        val wholeH = whole.bottom - whole.top
        assertTrue("card $whole is no taller than the room it has", wholeH <= questionPlace(w, h, wholeW, wholeH).maxHeight + 0.5.dp)
    }

    @Test
    fun cardWithVeryLongTextStillStaysClearOfTheOrb() {
        val card = render(asked.copy(text = List(4) { asked.text }.joinToString(" ")))
        assertTrue("card $card does not touch the orb or its touch area", !overlaps(card, orb(touch = true)))
        assertTrue(card.right <= w && card.bottom <= h)
    }

    @Test
    fun underAPortraitScreenTheCardSitsAboveTheModeSwitchAndOnAWideScreenItIsARightColumn() {
        val card = render(asked)
        if (w > h) {
            assertTrue("card $card is a column at the right, 300 dp wide, not a strip over the screen",
                (card.right - card.left) in 280.dp..301.dp && card.right > w / 2)
        } else {
            assertTrue("card $card keeps clear of the mode switch", card.bottom <= h - 110.dp)
        }
    }

    /** Five long answers, as an order confirmation may carry: every one is a button of its own with room for its words. */
    private val many = Question(
        "q8", "어느 세션에 전달할까요?",
        List(8) { Choice("세션 ${it + 1}의 브랜치를 main에 올리고 릴리스까지 확인해 줘", "세션 ${it + 1}") },
    )

    @Test
    fun fiveLongButtonsStayUsableAtTheDensityOfThePhone() {
        val controller = PreviewVoiceController(UiState(question = many))
        compose.setContent { Scaled { QuestionCard(many, controller, Modifier.requiredSize(w, h)) } }
        compose.waitForIdle()
        val card = compose.onNodeWithTag("question").getBoundsInRoot()
        val whole = compose.onNodeWithTag("question").getUnclippedBoundsInRoot()
        val wholeW = whole.right - whole.left
        val wholeH = whole.bottom - whole.top
        assertTrue("card $card does not touch the orb or its touch area", !overlaps(card, orb(touch = true)))
        assertTrue("card $card stays on the screen", card.left >= 0.dp && card.top >= 48.dp && card.right <= w && card.bottom <= h)
                        assertTrue("card $whole is no taller than the room it has", wholeH <= questionPlace(w, h, wholeW, wholeH).maxHeight + 0.5.dp)
        for (button in many.buttons) {
            val node = compose.onNodeWithTag("answer:${button.answer}")
            node.performScrollTo()
            val shown = node.getBoundsInRoot()
            val whole = node.getUnclippedBoundsInRoot()
            assertTrue("button ${button.answer} is on the screen: $shown of $whole", (shown.right - shown.left) > 40.dp && (shown.bottom - shown.top) > 30.dp)
            assertTrue("button ${button.answer} $whole is not cut off by the card's edge", whole.bottom <= card.bottom + 0.5.dp)
            node.assertIsDisplayed()
        }
    }

    @Composable
    private fun Scaled(content: @Composable () -> Unit) {
        val density = LocalDensity.current
        CompositionLocalProvider(LocalDensity provides Density(density.density, fontScale * density.fontScale), content = content)
    }

    @Test
    fun aTouchOnTheCardThatIsNotAButtonReachesNothingBehindIt() {
        val controller = Behind(asked)
        compose.setContent {
            Scaled {
                Box(Modifier.requiredSize(w, h)) {
                    // What may lie under the card: the orb, whose tap changes the mode.
                    Box(Modifier.fillMaxSize().testTag("behind").clickable { controller.touches++ })
                    QuestionCard(asked, controller, Modifier.requiredSize(w, h))
                }
            }
        }
        compose.waitForIdle()
        compose.onNodeWithText(asked.text, useUnmergedTree = true).performTouchInput { click() }
        assertEquals("a touch on the question's words stays on the card", 0, controller.touches)
        assertEquals("and is not an answer", emptyList<Pair<String, String>>(), controller.answers)
        compose.onNodeWithTag("question").performTouchInput { click(centerLeft + Offset(6f, 0f)) } // its own left margin, no button
        assertEquals("and one on the card's empty margin too", 0, controller.touches)
        compose.onNodeWithTag("answer:전달해 줘").performScrollTo().assertIsDisplayed().performTouchInput { click() }
        assertEquals(listOf("q7" to "전달해 줘"), controller.answers)
        assertEquals("and the touch on a button reaches nothing behind the card either", 0, controller.touches)
    }

    @Test
    fun aNewerQuestionOpensAtTheTopWhateverTheOneBeforeWasScrolledTo() {
        val first = Question("a", "첫 질문입니다", List(8) { Choice("세션 ${it + 1}의 브랜치를 main에 올리고 릴리스까지 확인해 줘", "세션 ${it + 1}") })
        val second = first.copy(id = "b", text = "두 번째 질문입니다")
        var shown by mutableStateOf(first)
        compose.setContent { Scaled { QuestionCard(shown, PreviewVoiceController(UiState(question = shown)), Modifier.requiredSize(w, h)) } }
        compose.waitForIdle()
        val card = compose.onNodeWithTag("question")
        card.performTouchInput { swipeUp() }
        compose.waitForIdle()
        assertTrue("the first question is scrolled down", compose.onNodeWithText(first.text).getBoundsInRoot().bottom < card.getBoundsInRoot().top + 4.dp)
        shown = second // its end and the newer question arrive within one frame
        compose.waitForIdle()
        val top = card.getBoundsInRoot().top
        assertTrue("the newer question starts at its top", compose.onNodeWithText(second.text).getBoundsInRoot().top - top in 0.dp..40.dp)
        compose.onNodeWithText(second.text).assertIsDisplayed()
    }

    @Test
    fun nothingIsDrawnWithoutAQuestion() {
        compose.setContent { QuestionCard(null, PreviewVoiceController(), Modifier.requiredSize(w, h)) }
        compose.waitForIdle()
        compose.onNodeWithTag("question").assertDoesNotExist()
    }

    @Test
    fun aButtonAnswersOnceUntilTheQuestionEnds() {
        val controller = PreviewVoiceController(UiState(question = asked))
        compose.setContent { Scaled { QuestionCard(asked, controller, Modifier.requiredSize(w, h)) } }
        compose.waitForIdle()
        val button = compose.onNodeWithTag("answer:전달해 줘")
        button.performClick()
        button.performClick()
        assertEquals("one touch, one answer, until the question ends", listOf("q7" to "전달해 줘"), controller.answers)
    }
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE) // text is measured as on the phone, so long answers take their real room
@Config(sdk = [34], qualifiers = "w411dp-h960dp-notnight-420dpi")
class PortraitQuestionCardTest : QuestionCardCase() {
    override val screen = 411.dp to 960.dp
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE) // text is measured as on the phone, so long answers take their real room
@Config(sdk = [34], qualifiers = "w960dp-h411dp-notnight-420dpi")
class LandscapeQuestionCardTest : QuestionCardCase() {
    override val screen = 960.dp to 411.dp
}

/** The Fold8's cover, where five long answers do not fit under the orb: the card scrolls instead of covering her. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE) // text is measured as on the phone, so long answers take their real room
@Config(sdk = [34], qualifiers = "w475dp-h751dp-notnight-420dpi")
class CoverQuestionCardTest : QuestionCardCase() {
    override val screen = 475.dp to 751.dp
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE) // text is measured as on the phone, so long answers take their real room
@Config(sdk = [34], qualifiers = "w344dp-h829dp-notnight-420dpi")
class NarrowCoverQuestionCardTest : QuestionCardCase() {
    override val screen = 344.dp to 829.dp
}

/** Larger text, as the boss may have set it: nothing of the answers may disappear. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE) // text is measured as on the phone, so long answers take their real room
@Config(sdk = [34], qualifiers = "w960dp-h411dp-notnight-420dpi")
class LargeTextLandscapeQuestionCardTest : QuestionCardCase() {
    override val screen = 960.dp to 411.dp
    override val fontScale = 1.3f
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE) // text is measured as on the phone, so long answers take their real room
@Config(sdk = [34], qualifiers = "w475dp-h751dp-notnight-420dpi")
class LargeTextCoverQuestionCardTest : QuestionCardCase() {
    override val screen = 475.dp to 751.dp
    override val fontScale = 1.3f
}

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE) // text is measured as on the phone, so long answers take their real room
@Config(sdk = [34], qualifiers = "w829dp-h344dp-notnight-420dpi")
class LargeTextSmallLandscapeQuestionCardTest : QuestionCardCase() {
    override val screen = 829.dp to 344.dp
    override val fontScale = 1.3f
}

/** The whole native screen, before the page is there: a waiting question is on it. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE) // text is measured as on the phone, so long answers take their real room
@Config(sdk = [34], qualifiers = "w475dp-h751dp-notnight-420dpi")
class VelodyRootQuestionTest {
    private val compose = createAndroidComposeRule<ComponentActivity>().also { it.mainClock.autoAdvance = false }

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

    @Test
    fun aWaitingQuestionIsOnTheNativeScreen() {
        val asked = Question("q7", "정말 할까요?", listOf(Choice("네", "네 하세요"), Choice("아니요", "아니요 하지 마세요")))
        compose.setContent {
            VelodyRoot(PreviewVoiceController(UiState(question = asked)), startWithPermissionIntro = false, onPermissionIntroDismissed = {}, onRequestPermissions = {})
        }
        compose.waitForIdle()
        compose.onNodeWithTag("question").assertExists()
        compose.onNodeWithTag("answer:네 하세요").assertExists()
    }
}

/** Compose's test activity, registered for Robolectric, whose package manager reads no library manifest. */
class HostActivityRule : ExternalResource() {
    override fun before() {
        val app = RuntimeEnvironment.getApplication()
        val name = ComponentName(app, ComponentActivity::class.java)
        val pm = shadowOf(app.packageManager)
        pm.addActivityIfNotPresent(name)
        pm.addIntentFilterForActivity(name, IntentFilter(Intent.ACTION_MAIN).apply { addCategory(Intent.CATEGORY_LAUNCHER) })
    }
}

