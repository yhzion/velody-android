package io.github.yhzion.velody

import android.app.Application
import android.app.KeyguardManager
import android.content.Intent
import android.os.Looper
import android.os.PowerManager
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.view.inspector.WindowInspector
import io.github.yhzion.velody.phone.Box
import io.github.yhzion.velody.phone.PhoneTasks
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import java.time.Duration
import kotlin.math.roundToInt

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [34], qualifiers = "w420dp-h840dp")
class CursorServiceTest {
    private val lifecycle = Robolectric.buildService(CursorService::class.java).create()
    private val service = lifecycle.get()
    private val active = UiState(powered = true, resident = true)
    private val controller = PreviewVoiceController(active)

    @After
    fun down() {
        lifecycle.destroy()
        VelodyRuntime.instance = null
    }

    private fun bind() {
        VelodyRuntime.instance = controller
        service.onServiceConnected()
    }

    private fun overlays(): List<View> {
        shadowOf(Looper.getMainLooper()).idle()
        return WindowInspector.getGlobalWindowViews().filter {
            (it.layoutParams as? LayoutParams)?.type == LayoutParams.TYPE_ACCESSIBILITY_OVERLAY
        }
    }

    private fun one() = overlays().single()
    private fun none() = assertTrue("the cursor must be detached", overlays().isEmpty())

    @Test
    fun `cold binding starts nothing but follows the controller that arrives and releases the one that leaves`() {
        VelodyRuntime.instance = null
        service.onServiceConnected()
        none()
        assertNull(VelodyRuntime.instance)
        VelodyRuntime.instance = controller
        one()
        val next = PreviewVoiceController(active.copy(resident = false))
        VelodyRuntime.instance = next
        none()
        controller.set(active.copy(resident = false))
        controller.set(active)
        none()
        next.set(active)
        one()
        VelodyRuntime.instance = null
        none()
    }

    @Test
    fun `power alone is insufficient and losing any prerequisite removes the window`() {
        controller.set(active.copy(resident = false))
        bind()
        none()
        for (off in listOf(active.copy(powered = false), active.copy(needsPermission = true), active.copy(resident = false))) {
            controller.set(active)
            one()
            controller.set(off)
            none()
        }
    }

    @Test
    fun `screen off wins even before power updates and waking is not unlocking`() {
        bind()
        one()
        service.sendBroadcast(Intent(Intent.ACTION_SCREEN_OFF))
        none()
        service.onConfigurationChanged(service.resources.configuration)
        none()
        val lock = shadowOf(service.getSystemService(KeyguardManager::class.java))
        lock.setKeyguardLocked(true)
        service.sendBroadcast(Intent(Intent.ACTION_SCREEN_ON))
        none()
        lock.setKeyguardLocked(false)
        service.sendBroadcast(Intent(Intent.ACTION_USER_PRESENT))
        one()
        val power = shadowOf(service.getSystemService(PowerManager::class.java))
        power.setIsInteractive(false)
        service.onConfigurationChanged(service.resources.configuration)
        none()
        power.setIsInteractive(true)
        service.sendBroadcast(Intent(Intent.ACTION_SCREEN_ON))
        one()
    }

    @Test
    fun `unbound cursor stays gone through unlock and state changes and rebind never doubles it`() {
        bind()
        one()
        service.onUnbind(Intent())
        none()
        controller.set(active.copy(resident = false))
        controller.set(active)
        service.sendBroadcast(Intent(Intent.ACTION_USER_PRESENT))
        none()
        service.onServiceConnected()
        one()
        service.onServiceConnected()
        one()
        service.onInterrupt()
        none()
    }

    @Test
    fun `a detached pointer is replaced when the display changes`() {
        bind()
        service.getSystemService(WindowManager::class.java).removeViewImmediate(one())
        none()
        service.onConfigurationChanged(service.resources.configuration)
        one()
    }

    @Test
    fun `one passive pointer stays in the safe area when the display changes shape`() {
        bind()
        val view = one()
        val frame = view.layoutParams as LayoutParams
        val passive = LayoutParams.FLAG_NOT_TOUCHABLE or LayoutParams.FLAG_NOT_FOCUSABLE
        assertEquals(passive, frame.flags and passive)
        assertEquals(0, frame.flags and LayoutParams.FLAG_KEEP_SCREEN_ON)
        val portraitY = frame.y
        controller.set(active.copy(micLevel = 0.4f))
        assertSame(view, one())
        RuntimeEnvironment.setQualifiers("w840dp-h360dp-land")
        service.onConfigurationChanged(service.resources.configuration)
        assertSame(view, one())
        val moved = view.layoutParams as LayoutParams
        val screen = service.getSystemService(WindowManager::class.java).currentWindowMetrics
        val edges = screen.windowInsets.getInsetsIgnoringVisibility(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
        assertTrue(moved.y < portraitY)
        assertTrue(moved.width > 0 && moved.x in 0..(screen.bounds.width() - edges.left - edges.right - moved.width))
        assertTrue(moved.height > 0 && moved.y in 0..(screen.bounds.height() - edges.top - edges.bottom - moved.height))
    }

    @Test
    fun `only the current laid out box is acknowledged and hiding clears it`() {
        // Make the simulated window manager honor requested size and gravity.
        val property = "robolectric.windowManager.useRequestedSize"
        val previous = System.setProperty(property, "true")
        val wanted = pointerFlow("target")
        val placed = pointerFlow("placement")
        val acknowledgements = mutableListOf<Box>()
        val watch = CoroutineScope(Dispatchers.Unconfined).launch {
            placed.collect { if (it != null) acknowledgements += it }
        }
        try {
            bind()
            val view = one()
            val looper = shadowOf(Looper.getMainLooper())
            val screen = service.getSystemService(WindowManager::class.java).currentWindowMetrics.bounds
            val x = screen.centerX() + 20
            val y = screen.centerY() + 30
            val current = Box(x - 20, y - 16, x + 20, y + 16)
            val stale = Box(x - 80, y - 16, x - 40, y + 16)

            wanted.value = stale
            assertNull("requesting layout is not an acknowledgment", placed.value)
            wanted.value = current
            looper.idleFor(Duration.ofMillis(48))
            assertEquals(listOf(current), acknowledgements)
            assertTrue(view.isAttachedToWindow && view.isLaidOut && view.isShown)
            val location = IntArray(2).also(view::getLocationOnScreen)
            val tip = (view.width * 3.8f / 48).roundToInt()
            assertEquals(x, location[0] + tip)
            assertEquals(y, location[1] + tip)

            placed.value = null
            val sameTip = Box(x - 10, y - 8, x + 10, y + 8)
            wanted.value = sameTip
            looper.idle()
            assertEquals(sameTip, placed.value)
            service.onInterrupt()
            assertNull(placed.value)
            none()
        } finally {
            wanted.value = null
            PhoneTasks.placed(null)
            watch.cancel()
            if (previous == null) System.clearProperty(property) else System.setProperty(property, previous)
        }
    }

    // Drive the cursor contract directly, without building an accessibility tree in this service test.
    @Suppress("UNCHECKED_CAST")
    private fun pointerFlow(name: String): MutableStateFlow<Box?> = PhoneTasks::class.java.getDeclaredField(name)
        .apply { isAccessible = true }.get(PhoneTasks) as MutableStateFlow<Box?>
}
