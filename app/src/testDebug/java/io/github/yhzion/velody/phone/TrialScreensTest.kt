package io.github.yhzion.velody.phone

import android.Manifest
import android.app.Application
import android.app.KeyguardManager
import android.content.ComponentName
import android.graphics.Rect
import android.os.Bundle
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.view.accessibility.AccessibilityNodeInfo as Info
import android.view.accessibility.AccessibilityWindowInfo as Window
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.core.view.children
import androidx.lifecycle.lifecycleScope
import io.github.yhzion.velody.R
import io.github.yhzion.velody.VelodyRuntime
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadow.api.Shadow
import java.time.Duration

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [34])
class TrialScreensTest {
    @Test fun `two layouts swap field position but neither grants access to a secure or inactive screen`() {
        for (type in listOf(LibraryActivity::class.java, GalleryActivity::class.java)) {
            val host = Robolectric.buildActivity(type).setup().windowFocusChanged(true)
            try {
                val board = host.get()
                val field = board.findViewById<EditText>(R.id.trial_filter)
                val title = board.findViewById<TextView>(R.id.trial_title)
                val pick = board.findViewById<CheckBox>(R.id.trial_grid)
                val screen = TrialTarget(board, type)
                assertEquals(type == GalleryActivity::class.java, field.top < title.top)
                assertEquals(screen.expectedLabel(screen.steps.last().target), pick.text.toString())
                val root = board.window.decorView.createAccessibilityNodeInfo()
                assertFalse(screen.safeWindow(root.windowId + 1))
                assertFalse(TrialScreen.owns(ComponentName(board, TaskLab::class.java), root.windowId))
                board.window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
                assertFalse(screen.safeWindow(root.windowId))
                board.window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
                host.windowFocusChanged(false)
                assertFalse(screen.safeWindow(root.windowId))
                assertTrue(field.text.isEmpty() && !pick.isChecked)
            } finally {
                host.pause().stop().destroy()
            }
        }
    }

    @Test fun `the same plan uses real controls in both geometries`() {
        for (type in listOf(LibraryActivity::class.java, GalleryActivity::class.java)) {
            val host = Robolectric.buildActivity(type).setup()
            try {
                val board = host.get()
                val target = TrialTarget(board, type)
                val (_, read, input, scroll, select) = target.steps
                val title = board.findViewById<TextView>(R.id.trial_title)
                val field = board.findViewById<EditText>(R.id.trial_filter)
                val styles = board.findViewById<ScrollView>(R.id.trial_panel)
                val grid = board.findViewById<CheckBox>(R.id.trial_grid)
                main.idle() // the first layout sizes the spacer for the scroll viewport, the next one applies it
                assertEquals(listOf(read.target, input.target, scroll.target, select.target),
                    listOf(title, field, styles, grid).map { board.resources.getResourceName(it.id) })
                assertEquals(select.target, scroll.expected)
                assertEquals(type == GalleryActivity::class.java, field.top < title.top)
                assertEquals(target.expectedLabel(read.target), title.text.toString())
                assertEquals(target.expectedLabel(input.target), field.hint.toString())
                assertEquals(target.expectedLabel(scroll.target), styles.contentDescription.toString())
                assertEquals(target.expectedLabel(select.target), grid.text.toString())
                assertTrue(field.text.isEmpty())
                assertFalse(grid.isChecked)
                grid.performAccessibilityAction(Info.ACTION_SELECT, null)
                assertFalse(grid.isChecked)
                assertTrue(field.performAccessibilityAction(Info.ACTION_SET_TEXT, Bundle().apply {
                    putCharSequence(Info.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, input.value)
                }))
                assertEquals(input.value, field.text.toString())
                assertEquals(0, styles.scrollY)
                assertTrue(grid.top >= styles.height)
                styles.scrollBy(0, styles.height)
                assertTrue(styles.scrollY > 0)
                assertTrue(grid.bottom <= styles.scrollY + styles.height)
                assertTrue(grid.performAccessibilityAction(Info.ACTION_CLICK, null))
                assertTrue(grid.isChecked)
            } finally {
                host.pause().stop().destroy()
            }
        }
    }

    @Test
    @Config(shadows = [PhoneWindowSource::class, PhoneLayer::class, PhoneConnection::class])
    fun `touching empty padding or pressing a hardware key cancels a pointed task`() {
        val host = Robolectric.buildActivity(LibraryActivity::class.java).setup().windowFocusChanged(true)
        try {
            val board = host.get()
            val target = TrialTarget(board, LibraryActivity::class.java)
            val step = target.steps.last()
            val node = Info.obtain().apply {
                packageName = target.app
                viewIdResourceName = step.target
                className = CheckBox::class.java.name
                isVisibleToUser = true
                isEnabled = true
                isClickable = true
                isCheckable = true
                text = "Grid"
                setBoundsInScreen(Rect(20, 48, 120, 96))
                addAction(Info.AccessibilityAction.ACTION_CLICK)
            }
            val window = Window.obtain().also { Shadow.extract<PhoneLayer>(it).content = node }
            withGrant { service ->
                Shadow.extract<PhoneWindowSource>(service).layers = listOf(window)
                val outcomes = mutableListOf<Result>()
                fun start() {
                    board.lifecycleScope.launch { outcomes.add(PhoneTasks.run(target, listOf(step))) }
                    main.idle()
                    assertNotNull(PhoneTasks.cursor.value)
                    PhoneTasks.placed(PhoneTasks.cursor.value)
                    main.idle()
                }

                start()
                val panel = trialColumn(board)
                val origin = IntArray(2).also(panel::getLocationInWindow)
                assertTrue(panel.paddingLeft > 0 && panel.paddingTop > 0)
                val now = SystemClock.uptimeMillis()
                val down = MotionEvent.obtain(now, now, MotionEvent.ACTION_DOWN,
                    origin[0] + panel.paddingLeft / 2f, origin[1] + panel.paddingTop / 2f, 0)
                try {
                    board.dispatchTouchEvent(down)
                    assertNull(PhoneTasks.cursor.value)
                } finally {
                    down.recycle()
                }
                main.idleFor(Duration.ofSeconds(2))
                assertEquals(listOf(Result.CANCELLED), outcomes)

                start()
                val keyTime = SystemClock.uptimeMillis()
                board.dispatchKeyEvent(KeyEvent(keyTime, keyTime, KeyEvent.ACTION_DOWN,
                    KeyEvent.KEYCODE_SHIFT_LEFT, 0, 0, 0, 0, 0, InputDevice.SOURCE_KEYBOARD))
                assertNull(PhoneTasks.cursor.value)
                main.idleFor(Duration.ofSeconds(2))
                assertEquals(listOf(Result.CANCELLED, Result.CANCELLED), outcomes)
                assertTrue(Shadow.extract<PhoneConnection>(node).actions.isEmpty())
            }
        } finally {
            host.pause().stop().destroy()
        }
    }

    @Test
    @Config(shadows = [PhoneWindowSource::class, PhoneLayer::class, PhoneConnection::class])
    fun `a new request never shows the outcome of an earlier one`() {
        val lab = Robolectric.buildActivity(TaskLab::class.java).setup().windowFocusChanged(true)
        val previous = VelodyRuntime.instance
        try {
            val panel = (lab.get().findViewById<ViewGroup>(android.R.id.content).getChildAt(0) as ScrollView).getChildAt(0) as LinearLayout
            fun ask(layout: String): String {
                panel.children.filterIsInstance<Button>().first { it.text.toString() == layout }.performClick()
                main.idle()
                return (panel.getChildAt(1) as TextView).text.toString()
            }
            // Allowed, but the accessibility service is gone: the user has to look.
            VelodyRuntime.instance = PreviewVoiceController(UiState(resident = true, mode = Mode.CONTINUOUS, phoneAccess = true))
            assertEquals("Review the control yourself. No automatic approval.", ask("Library"))
            VelodyRuntime.instance = PreviewVoiceController(UiState(resident = true, mode = Mode.CONTINUOUS))
            assertEquals("Not allowed on this screen.", ask("Gallery"))
            withGrant {
                assertEquals("while it runs there is no outcome", "", ask("Library"))
                PhoneTasks.cancel()
                main.idleFor(Duration.ofSeconds(2))
                assertEquals("Check the screen before trying again.", (panel.getChildAt(1) as TextView).text.toString())
            }
        } finally {
            VelodyRuntime.instance = previous
            lab.pause().stop().destroy()
        }
    }

    @Test
    @Config(shadows = [PhoneWindowSource::class, PhoneLayer::class, PhoneConnection::class])
    fun `unverified open shows UNKNOWN on the trial screen and survives recreation`() {
        val lab = Robolectric.buildActivity(TaskLab::class.java).setup().windowFocusChanged(true)
        try {
            withGrant {
                val board = lab.get()
                val content = board.findViewById<ViewGroup>(android.R.id.content)
                val scroll = content.getChildAt(0) as ScrollView
                val panel = scroll.getChildAt(0) as LinearLayout
                val start = panel.children.filterIsInstance<Button>().first { it.text.toString() == "Library" }
                start.performClick()
                main.idle()
                val app = shadowOf(RuntimeEnvironment.getApplication())
                val launch = app.nextStartedActivity
                assertEquals(ComponentName(board, LibraryActivity::class.java), launch.component)
                lab.windowFocusChanged(false)
                val trial = Robolectric.buildActivity(LibraryActivity::class.java, launch).setup()
                try {
                    val unknown = "Check the screen before trying again."
                    fun status() = trialColumn(trial.get()).children.last() as TextView
                    main.idle()
                    assertTrue(status().text.toString() != unknown)
                    val height = status().height
                    assertTrue(height > 0)
                    // OPEN was sent but no accessibility observation confirms the new window.
                    main.idleFor(Duration.ofSeconds(2))
                    assertEquals(unknown, status().text.toString())
                    assertEquals(View.NO_ID, status().id)
                    assertTrue(status().isShown)
                    assertEquals(height, status().height)
                    assertTrue(panel.children.filterIsInstance<TextView>().any { it.text.toString() == unknown })
                    trial.recreate()
                    main.idle()
                    assertEquals(unknown, status().text.toString())
                    assertTrue(status().isShown)
                    assertNull(app.nextStartedActivity)
                } finally {
                    trial.pause().stop().destroy()
                }
            }
        } finally {
            lab.pause().stop().destroy()
        }
    }

    private fun trialColumn(screen: TrialScreen): LinearLayout =
        screen.findViewById<ViewGroup>(android.R.id.content).getChildAt(0) as LinearLayout

    private val main get() = shadowOf(Looper.getMainLooper())

    private fun withGrant(test: (PhoneService) -> Unit) {
        val app = RuntimeEnvironment.getApplication()
        shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS, Manifest.permission.RECORD_AUDIO)
        shadowOf(app.getSystemService(PowerManager::class.java)).setIsInteractive(true)
        shadowOf(app.getSystemService(KeyguardManager::class.java)).setKeyguardLocked(false)
        val controller = PreviewVoiceController(UiState(resident = true, mode = Mode.CONTINUOUS))
        val owner = Robolectric.buildService(PhoneService::class.java).create()
        val service = owner.get()
        val previous = VelodyRuntime.instance
        VelodyRuntime.instance = controller
        PhoneTasks.bind(service)
        controller.allowPhoneTasks(true)
        try {
            test(service)
        } finally {
            PhoneTasks.unbind(service)
            main.idleFor(Duration.ofSeconds(2))
            owner.destroy()
            VelodyRuntime.instance = previous
        }
    }
}
