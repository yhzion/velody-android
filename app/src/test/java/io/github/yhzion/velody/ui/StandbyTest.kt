package io.github.yhzion.velody.ui

import android.hardware.Sensor
import android.hardware.SensorManager
import android.view.MotionEvent
import android.view.View
import android.view.accessibility.AccessibilityManager
import androidx.activity.ComponentActivity
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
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
import org.robolectric.shadows.SensorEventBuilder
import org.robolectric.shadows.ShadowSensor
import kotlin.math.cos
import kotlin.math.sin

private const val G = 9.81f

/** One reading in about 60 ms, as [SensorManager.SENSOR_DELAY_UI] asks for. */
private const val STEP_NS = 60_000_000L

/** What the phone feels when it is tilted by so many degrees. */
private fun tilted(degrees: Double): FloatArray {
    val angle = Math.toRadians(degrees)
    return floatArrayOf(0f, G * sin(angle).toFloat(), G * cos(angle).toFloat())
}

/** When the wait begins, and what ends it. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class StandbyTest {
    private val standby = Standby()

    @Test
    fun theControlsGoOnceTheWaitIsOverAndNotBefore() = runTest {
        backgroundScope.launch { standby.watch { awaitCancellation() } }
        runCurrent()
        advanceTimeBy(STANDBY_MS - 1)
        runCurrent()
        assertFalse(standby.hidden)
        advanceTimeBy(1)
        runCurrent()
        assertTrue(standby.hidden)
    }

    @Test
    fun aTouchTooShortToBeSeenStillBeginsTheWaitAnew() = runTest {
        backgroundScope.launch { standby.watch { awaitCancellation() } }
        runCurrent()
        advanceTimeBy(STANDBY_MS - 1_000)
        standby.touched(true)
        standby.touched(false) // before anybody has looked
        advanceTimeBy(STANDBY_MS - 1_000)
        runCurrent()
        assertFalse(standby.hidden)
        advanceTimeBy(1_000)
        runCurrent()
        assertTrue(standby.hidden)
    }

    @Test
    fun aFingerThatComesWhenTheWaitEndsKeepsTheControls() = runTest {
        backgroundScope.launch { standby.watch { awaitCancellation() } }
        runCurrent()
        advanceTimeBy(STANDBY_MS) // the end of the wait is due now, and has not run
        standby.touched(true)
        runCurrent()
        assertFalse(standby.hidden)
    }

    @Test
    fun aMovementShowsThemForAnotherWait() = runTest {
        var movement = CompletableDeferred<Unit>()
        backgroundScope.launch { standby.watch { movement.await() } }
        runCurrent()
        advanceTimeBy(STANDBY_MS)
        runCurrent()
        assertTrue(standby.hidden)
        val first = movement
        movement = CompletableDeferred()
        first.complete(Unit)
        runCurrent()
        assertFalse(standby.hidden)
        advanceTimeBy(STANDBY_MS)
        runCurrent()
        assertTrue(standby.hidden)
    }

    @Test
    fun aKeyPressShowsThemAndBeginsTheWaitAnew() = runTest {
        backgroundScope.launch { standby.watch { awaitCancellation() } }
        runCurrent()
        advanceTimeBy(STANDBY_MS)
        runCurrent()
        assertTrue(standby.hidden)
        standby.wake()
        assertFalse(standby.hidden)
        advanceTimeBy(STANDBY_MS - 1)
        runCurrent()
        assertFalse(standby.hidden)
        advanceTimeBy(1)
        runCurrent()
        assertTrue(standby.hidden)
    }

    @Test
    fun aKeyPressDuringAHeldTouchDoesNotStartTheWait() = runTest {
        backgroundScope.launch { standby.watch { awaitCancellation() } }
        runCurrent()
        standby.touched(true)
        standby.wake()
        advanceTimeBy(STANDBY_MS * 2)
        runCurrent()
        assertFalse(standby.hidden)
        standby.touched(false)
        advanceTimeBy(STANDBY_MS)
        runCurrent()
        assertTrue(standby.hidden)
    }

    @Test
    fun theyAreShownWhenTheWatchEnds() = runTest {
        val watch = launch { standby.watch { awaitCancellation() } }
        runCurrent()
        advanceTimeBy(STANDBY_MS)
        runCurrent()
        assertTrue(standby.hidden)
        watch.cancel()
        runCurrent()
        assertFalse(standby.hidden)
    }

    /** Whether any of these readings, one after the other, counts as a movement of a phone that lay flat. */
    private fun feels(readings: List<FloatArray>): Boolean {
        val lift = Lift()
        return (List(20) { tilted(0.0) } + readings).withIndex().any { (i, values) -> lift.moved(values, i * STEP_NS) }
    }

    @Test
    fun aTiltIsFeltWithinHalfASecond() = assertTrue(feels(List(8) { tilted(20.0) }))

    @Test
    fun aPhoneLiftedFlatIsFeltToo() = assertTrue(feels(List(5) { floatArrayOf(0f, 0f, G + 2.5f) }))

    @Test
    fun aHummingTableIsNoMovement() =
        assertFalse(feels(List(1_000) { if (it % 2 == 0) floatArrayOf(0.4f, -0.4f, G + 0.4f) else floatArrayOf(-0.4f, 0.4f, G - 0.4f) }))

    @Test
    fun aKnockOnTheTableIsNoMovement() = assertFalse(feels(listOf(floatArrayOf(0f, 0f, G + 4f)) + List(20) { tilted(0.0) }))

    @Test
    fun aSmallTiltIsNoMovement() = assertFalse(feels(List(200) { tilted(4.0) }))
}

/** The same on a real screen, with its fingers, its sensor and its lifecycle. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h751dp-notnight-420dpi")
class StandbyOnScreenTest {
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
    }

    private lateinit var standby: Standby
    private var enabled by mutableStateOf(true)
    private var watched by mutableStateOf(true)
    private var shown by mutableStateOf(true)

    private val sensors get() = shadowOf(compose.activity.getSystemService(SensorManager::class.java))
    private val screen get() = compose.onNodeWithTag("screen")
    private val accelerometer by lazy { ShadowSensor.newInstance(Sensor.TYPE_ACCELEROMETER) }

    private fun pass(ms: Long) = compose.mainClock.advanceTimeBy(ms)

    private fun change(block: () -> Unit) {
        compose.runOnUiThread {
            block()
            Snapshot.sendApplyNotifications()
        }
        pass(100)
    }

    /** The screen as it is put together: the standby around everything, holding to talk within it, a button below. */
    private fun show(sensor: Boolean = true) {
        if (sensor) sensors.addSensor(accelerometer)
        compose.setContent {
            if (shown) {
                standby = rememberStandby(enabled)
                Box(Modifier.fillMaxSize().testTag("screen").then(if (watched) Modifier.standbyTouches(standby) else Modifier)) {
                    Box(Modifier.fillMaxSize().holdToTalk(controller)) {
                        Box(Modifier.fillMaxSize().clickable { done += "click" })
                    }
                }
            }
        }
        pass(100)
    }

    private fun feel(values: FloatArray, step: Int) = compose.runOnUiThread {
        sensors.sendSensorEventToListeners(
            SensorEventBuilder.newBuilder(accelerometer, values).setTimestamp(step * STEP_NS).build(),
        )
    }

    private fun assertGoesAfterAWait() {
        pass(STANDBY_MS - 500)
        assertFalse("not yet", standby.hidden)
        pass(1_000)
        assertTrue("and now", standby.hidden)
    }

    @Test
    fun theFirstTouchShowsTheControlsAtOnceAndStillReachesWhatLiesThere() {
        show()
        assertGoesAfterAWait()
        screen.performTouchInput { down(center) }
        assertFalse("already with the finger down", standby.hidden)
        screen.performTouchInput { up() }
        pass(100)
        assertEquals(listOf("click"), done)
        assertGoesAfterAWait()
    }

    @Test
    fun theyStayForAsLongAsHeHoldsTheScreenToTalk() {
        show()
        screen.performTouchInput { down(center) }
        pass(3 * STANDBY_MS)
        assertFalse(standby.hidden)
        assertEquals(listOf("hold"), done)
        screen.performTouchInput { up() }
        pass(100)
        assertEquals(listOf("hold", "release"), done)
        assertGoesAfterAWait()
    }

    @Test
    fun theLastOfSeveralFingersCounts() {
        show()
        screen.performTouchInput {
            down(0, center)
            down(1, centerLeft)
            up(0)
        }
        pass(2 * STANDBY_MS)
        assertFalse(standby.hidden)
        screen.performTouchInput { up(1) }
        assertGoesAfterAWait()
    }

    @Test
    fun aTouchTheSystemTakesAwayIsOver() {
        show()
        screen.performTouchInput { down(center) }
        pass(1_000)
        screen.performTouchInput { cancel() }
        assertGoesAfterAWait()
    }

    @Test
    fun aFingerDoesNotCountForeverWhenTheScreenStopsWatchingIt() {
        show()
        screen.performTouchInput { down(center) }
        change { watched = false }
        assertGoesAfterAWait()
    }

    @Test
    fun aViewBelowGetsAllOfTheTouchThatShowsTheControls() {
        val seen = mutableListOf<Int>()
        compose.setContent {
            standby = rememberStandby(true)
            Box(Modifier.fillMaxSize().testTag("screen").standbyTouches(standby)) {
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
        pass(STANDBY_MS + 500)
        assertTrue(standby.hidden)
        screen.performTouchInput {
            down(center)
            up()
        }
        assertFalse(standby.hidden)
        assertEquals(listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP), seen)
    }

    @Test
    fun disabledItShowsThemAndEnabledAgainItWaitsAllOver() {
        show()
        assertGoesAfterAWait()
        change { enabled = false }
        assertFalse(standby.hidden)
        assertEquals("no sensor runs for nothing", 0, sensors.listeners.size)
        pass(2 * STANDBY_MS)
        assertFalse(standby.hidden)
        change { enabled = true }
        assertGoesAfterAWait()
    }

    @Test
    fun theSensorRunsOnlyWhileTheyAreHiddenAndATiltShowsThemWithoutPressingAnything() {
        show()
        assertEquals(0, sensors.listeners.size)
        assertGoesAfterAWait()
        assertEquals(1, sensors.listeners.size)
        repeat(10) { feel(tilted(0.0), it) }
        pass(100)
        assertTrue("it lies still", standby.hidden)
        repeat(10) { feel(tilted(30.0), 10 + it) }
        pass(100)
        assertFalse(standby.hidden)
        assertEquals(0, sensors.listeners.size)
        assertEquals(emptyList<String>(), done)
        assertGoesAfterAWait()
    }

    @Test
    fun theSensorStopsWhenTheScreenGoes() {
        show()
        assertGoesAfterAWait()
        change { shown = false }
        assertEquals(0, sensors.listeners.size)
    }

    @Test
    fun withoutASensorATouchStillShowsThem() {
        show(sensor = false)
        assertGoesAfterAWait()
        screen.performTouchInput { down(center) }
        assertFalse(standby.hidden)
        screen.performTouchInput { up() }
    }

    @Test
    fun behindAnotherAppNothingIsHiddenAndNoSensorRuns() {
        show()
        assertGoesAfterAWait()
        compose.activityRule.scenario.moveToState(Lifecycle.State.STARTED)
        pass(100)
        assertFalse(standby.hidden)
        assertEquals(0, sensors.listeners.size)
        pass(2 * STANDBY_MS)
        assertFalse(standby.hidden)
        compose.activityRule.scenario.moveToState(Lifecycle.State.RESUMED)
        pass(100)
        assertGoesAfterAWait()
    }

    @Test
    fun whoExploresTheScreenByTouchAlwaysFindsThem() {
        show()
        assertGoesAfterAWait()
        val accessibility = shadowOf(compose.activity.getSystemService(AccessibilityManager::class.java))
        change { accessibility.setTouchExplorationEnabled(true) }
        assertFalse(standby.hidden)
        pass(2 * STANDBY_MS)
        assertFalse(standby.hidden)
        change { accessibility.setTouchExplorationEnabled(false) }
        assertGoesAfterAWait()
    }
}
