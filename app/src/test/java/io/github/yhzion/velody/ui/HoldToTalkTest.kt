package io.github.yhzion.velody.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.MotionEvent
import android.view.RoundedCorner
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import androidx.activity.ComponentActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.assertHasNoClickAction
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.hasAnyDescendant
import androidx.compose.ui.test.hasContentDescription
import androidx.compose.ui.test.hasScrollAction
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceMode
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
import kotlin.math.abs
import kotlin.math.hypot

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
            set(ui.value.copy(mode = Mode.TAP))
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

    /** The gateway ends the exchange. */
    private fun ended() = controller.set(controller.ui.value.copy(mode = Mode.IDLE))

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
    fun aDeliberatePressIsNoHoldYetAndHeNeedNotWaitLongToBeHeard() {
        overAButton()
        compose.onNodeWithTag("screen").performTouchInput { down(center) }
        compose.mainClock.advanceTimeBy(200, ignoreFrameDuration = true)
        assertEquals("a press on a button is often as long", emptyList<String>(), done)
        compose.mainClock.advanceTimeBy(200, ignoreFrameDuration = true)
        assertEquals("he already speaks", listOf("hold"), done)
        compose.onNodeWithTag("screen").performTouchInput { up() }
    }

    /** The screen with a view under his finger, as the page is one. Returns what the view gets of his touches. */
    private fun overAView(): List<Int> {
        val seen = mutableListOf<Int>()
        compose.setContent {
            Box(Modifier.fillMaxSize().testTag("screen").holdToTalk(controller)) {
                AndroidView(
                    factory = { context ->
                        object : View(context) {
                            override fun onTouchEvent(event: MotionEvent): Boolean {
                                seen += event.actionMasked
                                return true
                            }
                        }
                    },
                    modifier = Modifier.fillMaxSize(),
                )
            }
        }
        pass(50)
        return seen
    }

    @Test
    fun aHoldIsTakenAwayFromThePageAndNeverEndsAsATouchOfIt() {
        val seen = overAView()
        val screen = compose.onNodeWithTag("screen")
        screen.performTouchInput { down(center) }
        pass(HOLD_MS + 50)
        screen.performTouchInput { moveBy(Offset(100f, 0f)) }
        pass(1_000)
        screen.performTouchInput { up() }
        pass(100)
        assertEquals(listOf("hold", "release"), done)
        assertEquals(listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_CANCEL), seen)
    }

    @Test
    fun thePageGetsAllOfADrag() {
        val seen = overAView()
        val screen = compose.onNodeWithTag("screen")
        screen.performTouchInput {
            down(center)
            moveBy(Offset(0f, 5f))
            repeat(3) { moveBy(Offset(0f, 100f)) }
        }
        pass(1_000)
        screen.performTouchInput {
            moveBy(Offset(0f, 100f))
            up()
        }
        assertEquals(listOf(MotionEvent.ACTION_DOWN) + List(5) { MotionEvent.ACTION_MOVE } + MotionEvent.ACTION_UP, seen)
        assertEquals(emptyList<String>(), done)
    }

    @Test
    fun thePageGetsBothFingersOfAPinch() {
        val seen = overAView()
        val screen = compose.onNodeWithTag("screen")
        screen.performTouchInput {
            down(0, center)
            down(1, center + Offset(200f, 0f))
        }
        pass(1_000)
        screen.performTouchInput {
            moveBy(1, Offset(100f, 0f))
            moveBy(0, Offset(-100f, 0f))
            up(1)
            up(0)
        }
        assertEquals(
            listOf(
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_MOVE,
                MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_UP,
            ),
            seen,
        )
        assertEquals(emptyList<String>(), done)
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

    /** Down to the last button of the settings and onto it. The sheet is half open, so a finger would not reach it yet. */
    private fun askToTurnOff() {
        compose.onNode(hasScrollAction() and hasAnyDescendant(hasContentDescription("Turn off Velody")))
            .performSemanticsAction(SemanticsActions.ScrollBy) { it(0f, 10_000f) }
        pass(1_000)
        compose.onNodeWithContentDescription("Turn off Velody").performSemanticsAction(SemanticsActions.OnClick)
        pass(300)
    }

    @Test
    fun turningOffIsInTheSettingsAndLeavesOnlyTheOnButton() {
        wholeScreen()
        compose.onNodeWithContentDescription("Turn off Velody").assertDoesNotExist()
        compose.onNodeWithContentDescription("Settings").performClick()
        pass(500)
        compose.onNodeWithTag("standby-clock").assertDoesNotExist()
        compose.onNodeWithContentDescription("Settings").assertDoesNotExist()
        askToTurnOff()
        assertTrue("not before he has confirmed it", controller.ui.value.powered)
        compose.onNodeWithText("Cancel").performClick()
        pass(300)
        assertTrue(controller.ui.value.powered)
        compose.onNodeWithText("Turn off Velody?").assertDoesNotExist()
        askToTurnOff() // he is still in the settings
        compose.onNodeWithText("Turn off").performClick()
        pass(300)
        assertFalse(controller.ui.value.powered)
        compose.onNodeWithContentDescription("Microphone").assertDoesNotExist()
        compose.onNodeWithText("Turn on Velody").performClick()
        pass(300)
        compose.onNodeWithContentDescription("Microphone").assertExists()
        compose.onNodeWithContentDescription("Turn off Velody").assertDoesNotExist()
        assertTrue("and the microphone was not touched", done.isEmpty())
    }

    @Test
    fun theVoiceButtonSaysItsModeAndWhatATouchDoesWithoutOpeningTheMicrophone() {
        wholeScreen()
        val speaker = compose.onNodeWithContentDescription("Velody's voice")
        for ((told, next) in listOf("Always" to "Switch to Headset only", "Headset only" to "Switch to Muted", "Muted" to "Switch to Always", "Always" to "Switch to Headset only")) {
            val node = speaker.fetchSemanticsNode().config
            assertTrue(node[SemanticsProperties.StateDescription].startsWith("$told."))
            assertEquals(next, node[SemanticsActions.OnClick].label)
            speaker.performClick()
            pass(100)
        }
        assertTrue(done.isEmpty())
    }

    @Test
    fun theScreenTalksOnlyWhileItIsMutedAndTheButtonChangesThat() {
        wholeScreen()
        val button = compose.onNodeWithContentDescription("Microphone")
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
    fun aHoldGoesOnWhateverBecomesOfTheModeUntilTheFingerIsLifted() {
        wholeScreen()
        compose.onRoot().performTouchInput { down(Offset(width * 0.5f, height * 0.46f)) }
        pass(HOLD_MS + 50)
        assertEquals(Mode.TAP, controller.ui.value.mode)
        pass(4_000)
        assertEquals(listOf("hold"), done)
        ended()
        pass(2_000)
        assertEquals(listOf("hold"), done)
        compose.onRoot().performTouchInput { up() }
        pass(500)
        assertEquals(listOf("hold", "release"), done)
    }

    @Test
    fun aMissingPermissionIsNotMistakenForAMutedMicrophone() {
        wholeScreen()
        compose.onNodeWithText("Microphone permission required").assertDoesNotExist()
        controller.set(controller.ui.value.copy(needsPermission = true))
        pass(200)
        compose.onNodeWithText("Microphone permission required").assertExists()
    }

    @Test
    fun aLongPressOnTheMuteButtonTalksAndTogglesNothing() {
        wholeScreen()
        val button = compose.onNodeWithContentDescription("Microphone")
        button.performTouchInput { down(center) }
        pass(2_000)
        assertEquals(listOf("hold"), done)
        button.performTouchInput { up() }
        pass(500)
        assertEquals(listOf("hold", "release"), done)
        button.assertIsOff()
    }

    @Test
    fun sheIsAButtonOnlyWhileATapDoesSomething() {
        wholeScreen()
        val velody = compose.onNodeWithContentDescription("Velody.", substring = true)
        velody.assertHasNoClickAction()
        controller.set(controller.ui.value.copy(mode = Mode.TAP))
        pass(100)
        velody.assertHasClickAction()
        velody.performClick()
        pass(100)
        assertEquals(listOf("tap"), done)
        ended()
        pass(100)
        velody.assertHasNoClickAction()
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

/** What he sees of it, really drawn. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w475dp-h751dp-notnight-420dpi")
class HoldToTalkPictureTest {
    private val compose = createAndroidComposeRule<ComponentActivity>().also { it.mainClock.autoAdvance = false }

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

    private val density get() = compose.density.density

    private fun picture(): Bitmap = compose.runOnUiThread {
        val view = compose.activity.findViewById<ViewGroup>(android.R.id.content).getChildAt(0)
        Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888).also { view.draw(Canvas(it)) }
    }

    private fun Bitmap.channels(x: Int, y: Int): List<Int> = getPixel(x, y).let { listOf(it shr 16 and 0xFF, it shr 8 and 0xFF, it and 0xFF) }

    private fun Bitmap.light(x: Int, y: Int): Int = channels(x, y).sum() / 3

    /**
     * A window with corners of these radii, in the order of [CORNERS]. The platform's builder writes them into the constant
     * that all windows without round corners share, so they are taken out again.
     */
    private fun withCorners(vararg radii: Int, test: (WindowInsets) -> Unit) {
        try {
            val window = WindowInsets.Builder()
            for ((corner, radius) in CORNERS.zip(radii.toList())) {
                if (radius > 0) window.setRoundedCorner(corner, RoundedCorner(corner, radius, radius, radius))
            }
            test(window.build())
        } finally {
            WindowInsets.Builder().apply { for (corner in CORNERS) setRoundedCorner(corner, null) }
        }
    }

    /** The edge over a black screen, before and while he is heard, in a window with [insets]. */
    private fun assertTheLightFallsOff(insets: WindowInsets) {
        val controller = PreviewVoiceController(UiState(connection = Connection.ONLINE, mode = Mode.TAP))
        compose.setContent {
            val context = LocalContext.current
            val window = remember {
                object : View(context) {
                    override fun getRootWindowInsets() = insets
                }
            }
            Box(Modifier.fillMaxSize().background(Color.Black)) {
                CompositionLocalProvider(LocalView provides window) { HeldEdge(controller) }
            }
        }
        pass(100)
        val dark = picture()
        val (w, h) = dark.width to dark.height
        assertEquals("no light while he is not heard", 0, dark.light(1, h / 2))

        controller.set(controller.ui.value.copy(hearing = true, micLevel = 1f))
        pass(500)
        val lit = picture()
        for ((x, y) in listOf(1 to h / 2, w - 2 to h / 2, w / 2 to 1, w / 2 to h - 2)) {
            assertTrue("the line at $x, $y", lit.light(x, y) > 200)
        }

        val edge = screenEdge(Size(w.toFloat(), h.toFloat()), insets)

        /** How far a point of the upper left quarter of the screen lies from the border; [radius]: of its corner. */
        fun depth(x: Int, y: Int, radius: Float): Float =
            if (x < radius && y < radius) radius - hypot(radius - x, radius - y) else minOf(x, y).toFloat()

        /** Every point beside the lines, from there to where the screen is itself again, is at most a small step darker than the last. */
        fun assertFalls(way: String, radius: Float, at: (Int) -> Pair<Int, Int>, light: (Int, Int) -> Int) {
            val points = (0..(radius + 50 * density).toInt()).map(at).filter { (x, y) -> depth(x, y, radius) >= 7 * density }
            val falls = points.map { (x, y) -> light(x, y) }.zipWithNext { a, b -> a - b }
            assertTrue("$way, corner of $radius: $falls", falls.isNotEmpty() && falls.all { it in -2..6 })
        }
        val strip = (20 * density).toInt()
        val quarters = listOf<Pair<Float, (Int, Int) -> Int>>( // each seen from its own corner
            edge.topLeftCornerRadius.x to { x, y -> lit.light(x, y) },
            edge.topRightCornerRadius.x to { x, y -> lit.light(w - 1 - x, y) },
            edge.bottomRightCornerRadius.x to { x, y -> lit.light(w - 1 - x, h - 1 - y) },
            edge.bottomLeftCornerRadius.x to { x, y -> lit.light(x, h - 1 - y) },
        )
        for ((radius, light) in quarters) {
            assertFalls("from the side", radius, { it to h / 3 }, light)
            assertFalls("from the top or bottom", radius, { w / 3 to it }, light)
            assertFalls("out of the corner", radius, { it to it }, light)
            assertFalls("from the corner along the side", radius, { strip to it }, light)
            assertFalls("from the corner along the top or bottom", radius, { it to strip }, light)
            assertTrue("it is a glow", light((7 * density).toInt(), h / 3) > 60)
            assertEquals("and it ends", 0, light((50 * density).toInt(), h / 3))
        }
        assertEquals("the screen itself stays as it is", 0, lit.light(w / 2, h / 2))
    }

    @Test
    fun theLightIsAtTheBorderAndFallsOffInwardsWithoutAStep() = withCorners(0, 0, 0, 0) { assertTheLightFallsOff(it) }

    @Test
    fun itFallsOffAsSmoothlyInRoundCorners() = withCorners(90, 90, 90, 90) { assertTheLightFallsOff(it) }

    @Test
    fun andInAWindowThatHasOnlySomeOfTheDisplaysCorners() = withCorners(90, 0, 0, 60) { assertTheLightFallsOff(it) }

    @Test
    fun onlyTheCornersOfTheDisplayItselfAreRound() {
        fun corners(insets: WindowInsets?) = screenEdge(Size(300f, 460f), insets).run {
            listOf(topLeftCornerRadius.x, topRightCornerRadius.x, bottomRightCornerRadius.x, bottomLeftCornerRadius.x)
        }
        withCorners(90, 0, 0, 60) { assertEquals("the left one of two windows", listOf(90f, 0f, 0f, 60f), corners(it)) }
        withCorners(0, 0, 0, 0) { assertEquals("and nothing of it stays", listOf(0f, 0f, 0f, 0f), corners(it)) }
        assertEquals(listOf(0f, 0f, 0f, 0f), corners(null))
    }

    @Test
    fun theHeadphonesAreBlueOnlyWhileSheIsHeard() {
        val without = UiState(connection = Connection.ONLINE, voiceMode = VoiceMode.HEADSET, heardNow = false)
        val controller = PreviewVoiceController(without)
        compose.setContent { VelodyRoot(controller, false, {}, {}) }
        pass(500)
        val speaker = compose.onNodeWithContentDescription("Velody's voice")
        val box = speaker.fetchSemanticsNode().boundsInRoot
        // The middle of the left ear pad.
        fun blue() = picture().channels((box.center.x - 6.5f * density).toInt(), (box.top + 32 * density).toInt()).let { (red, _, blue) -> blue - red }
        fun told() = speaker.fetchSemanticsNode().config[SemanticsProperties.StateDescription]
        assertTrue("plain ink: ${blue()}", blue() in -10..10)
        assertEquals("Headset only. No headset connected. Replies appear as text for now", told())
        controller.set(without.copy(heardNow = true))
        pass(500)
        assertTrue("blue: ${blue()}", blue() > 60)
        assertEquals("Headset only. You can hear Velody only through your Bluetooth headset", told())
    }

    private fun labels(text: String): List<TextLayoutResult> =
        compose.onAllNodesWithText(text, useUnmergedTree = true).fetchSemanticsNodes().map { node ->
            mutableListOf<TextLayoutResult>().also { node.config[SemanticsActions.GetTextLayoutResult].action!!(it) }.single()
        }

    @Test
    fun theTwoSwitchesFitBetweenTheDockButtonsAndTheThreeModesDifferInShape() {
        val controller = PreviewVoiceController(UiState(connection = Connection.ONLINE))
        compose.setContent { VelodyRoot(controller, false, {}, {}) }
        pass(500)
        val mic = compose.onNodeWithContentDescription("Microphone").fetchSemanticsNode().boundsInRoot
        val speaker = compose.onNodeWithContentDescription("Velody's voice")
        val box = speaker.fetchSemanticsNode().boundsInRoot
        val half = 23 * density
        fun icon() = picture().let { shot ->
            // What is drawn, not how bright or of which colour it is.
            (-12..12).flatMap { dy ->
                (-12..12).map { dx -> shot.light((box.center.x + dx * density).toInt(), (box.top + 4 * density + half + dy * density).toInt()) > 110 }
            }
        }
        assertTrue(mic.right <= box.left + 1)
        assertTrue(mic.left >= picture().width / 2f - 52 * density - 1)
        assertTrue(box.right <= picture().width / 2f + 52 * density + 1)
        val icons = mutableListOf(icon())
        repeat(2) {
            speaker.performTouchInput { down(center); up() }
            pass(500)
            icons.add(icon())
        }
        for ((a, b) in listOf(0 to 1, 1 to 2, 0 to 2)) {
            val changed = icons[a].indices.count { icons[a][it] != icons[b][it] }
            assertTrue("modes $a and $b look alike: $changed", changed > 20)
        }
        for (word in listOf("Muted", "Always", "Headset only")) { // from the mode the two touches have left it in
            val label = labels(word).single()
            val needed = label.multiParagraph.intrinsics.maxIntrinsicWidth
            assertTrue("all of $word can be read", needed <= label.size.width)
            speaker.performClick()
            pass(100)
        }
    }

    @Test
    fun theMuteButtonFitsBetweenThePagesButtonsWithLargeTextTooAndIsWrittenInThePagesInk() {
        val ink = Color(0xFF203040)
        val scales = listOf(1f, 1.3f)
        compose.setContent {
            Column {
                for (scale in scales) for (muted in listOf(true, false)) {
                    CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, scale)) {
                        Box(Modifier.testTag("$muted $scale")) { MuteButton(muted, ink, onToggle = {}) }
                    }
                }
            }
        }
        pass(100)
        for (scale in scales) for (muted in listOf(true, false)) {
            val bounds = compose.onNodeWithTag("$muted $scale").getUnclippedBoundsInRoot()
            assertTrue("muted $muted at $scale: ${bounds.right - bounds.left}", bounds.right - bounds.left <= 88.dp)
            assertTrue("microphone leaves room for the player: $bounds", bounds.bottom - bounds.top <= 82.dp)
        }
        for (text in listOf("Mic off", "Mic on")) {
            val shown = labels(text)
            assertEquals(scales.size, shown.size)
            for (label in shown) {
                // Compose lays the text out in all the room there is and calls it overflowing when it needs less of it.
                val needed = label.multiParagraph.intrinsics.maxIntrinsicWidth
                assertTrue("all of $text can be read: $needed", needed <= label.layoutInput.constraints.maxWidth && needed <= label.size.width)
                assertEquals(ink.copy(alpha = 0.82f), label.layoutInput.style.color)
            }
        }
    }

    @Test
    fun thePlayerMicrophoneIsOneCircleAndStillTogglesListening() {
        var muted by mutableStateOf(true)
        compose.setContent {
            MuteButton(muted, Color.White, { muted = !muted }, inPlayer = true)
        }
        pass(100)
        val mic = compose.onNodeWithContentDescription("Microphone")
        val bounds = mic.getUnclippedBoundsInRoot()
        assertTrue(kotlin.math.abs((bounds.right - bounds.left).value - 62f) < 0.5f)
        assertEquals(bounds.right - bounds.left, bounds.bottom - bounds.top)
        compose.onNodeWithText("Mic off").assertDoesNotExist()
        mic.assertIsOff().performTouchInput { down(center); up() }
        compose.runOnUiThread { Snapshot.sendApplyNotifications() }
        assertFalse(muted)
        pass(100)
        mic.assertIsOn()
    }

    @Test
    fun theGapBesideTheSlashShowsWhatLiesBehindTheIcon() {
        compose.setContent {
            Box(Modifier.fillMaxSize().background(Color.White)) { MuteButton(muted = true, ink = Color.Black, onToggle = {}) }
        }
        pass(100)
        val shown = picture()
        val button = compose.onNodeWithContentDescription("Microphone").fetchSemanticsNode().boundsInRoot
        val centerY = button.top + (4 + 23) * density
        fun at(x: Float, y: Float) = shown.channels((button.center.x + x * density).toInt(), (centerY + y * density).toInt())
        val circle = at(0f, -17f)
        assertTrue("the slash itself", at(0f, 0f).all { it > 200 })
        for (gap in listOf(at(1.4f, -1.4f), at(-3.4f, -0.6f))) { // inside of the microphone, and where the slash crosses its outline
            assertTrue("$gap is the circle's own $circle", gap.zip(circle).all { (a, b) -> abs(a - b) <= 3 })
        }
    }

    private fun pass(ms: Long) = compose.mainClock.advanceTimeBy(ms)

    private companion object {
        val CORNERS = listOf(
            RoundedCorner.POSITION_TOP_LEFT, RoundedCorner.POSITION_TOP_RIGHT,
            RoundedCorner.POSITION_BOTTOM_RIGHT, RoundedCorner.POSITION_BOTTOM_LEFT,
        )
    }
}
