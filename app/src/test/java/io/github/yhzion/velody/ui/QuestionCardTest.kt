package io.github.yhzion.velody.ui

import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import androidx.activity.ComponentActivity
import androidx.compose.ui.Modifier
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.ui.test.getBoundsInRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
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

/** The native question card, drawn over the orb's own place. The window is the screen: one class per orientation. */
abstract class QuestionCardCase {
    protected abstract val screen: Pair<Dp, Dp>
    private val w get() = screen.first
    private val h get() = screen.second

    private val compose = createComposeRule()

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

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
        compose.setContent { QuestionCard(question, PreviewVoiceController(UiState(question = question)), Modifier.requiredSize(w, h)) }
        compose.waitForIdle()
        return compose.onNodeWithTag("question").getBoundsInRoot()
    }

    @Test
    fun cardCoversNeitherTheOrbNorItsTouchAreaAndStaysOnTheScreen() {
        val card = render(asked)
        assertTrue("card $card does not touch the orb or its touch area", !overlaps(card, orb(touch = true)))
        assertTrue("card $card stays on the screen", card.left >= 0.dp && card.top >= 0.dp && card.right <= w && card.bottom <= h)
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
        List(5) { Choice("세션 ${it + 1}의 브랜치를 main에 올려 줘", "세션 ${it + 1}") },
    )

    @Test
    fun fiveLongButtonsStayUsableAtTheDensityOfThePhone() {
        val controller = PreviewVoiceController(UiState(question = many))
        compose.setContent { QuestionCard(many, controller, Modifier.requiredSize(w, h)) }
        compose.waitForIdle()
        val card = compose.onNodeWithTag("question").getBoundsInRoot()
        assertTrue("card $card does not touch the orb or its touch area", !overlaps(card, orb(touch = true)))
        assertTrue("card $card stays on the screen", card.left >= 0.dp && card.top >= 0.dp && card.right <= w && card.bottom <= h)
        for (button in many.buttons) {
            val bounds = compose.onNodeWithTag("answer:${button.answer}").getBoundsInRoot()
            assertTrue("button ${button.answer} $bounds has room", (bounds.right - bounds.left) > 40.dp && (bounds.bottom - bounds.top) > 30.dp)
        }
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
        compose.setContent { QuestionCard(asked, controller, Modifier.requiredSize(w, h)) }
        compose.waitForIdle()
        val button = compose.onNodeWithTag("answer:전달해 줘")
        button.performClick()
        button.performClick()
        assertEquals("one touch, one answer, until the question ends", listOf("q7" to "전달해 줘"), controller.answers)
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h960dp-notnight-420dpi")
class PortraitQuestionCardTest : QuestionCardCase() {
    override val screen = 411.dp to 960.dp
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w960dp-h411dp-notnight-420dpi")
class LandscapeQuestionCardTest : QuestionCardCase() {
    override val screen = 960.dp to 411.dp
}

/** The whole native screen, before the page is there: a waiting question is on it. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h960dp-notnight-420dpi")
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

