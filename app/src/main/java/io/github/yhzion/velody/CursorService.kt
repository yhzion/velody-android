package io.github.yhzion.velody

import android.accessibilityservice.AccessibilityService
import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.res.Configuration
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.os.PowerManager
import android.view.Display
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager
import android.view.WindowManager.LayoutParams
import android.view.accessibility.AccessibilityEvent
import android.widget.ImageView
import androidx.core.content.ContextCompat
import androidx.core.view.doOnPreDraw
import io.github.yhzion.velody.phone.Box
import io.github.yhzion.velody.phone.PhoneTasks
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/** Only a window. Binding (including at boot) must never start a voice session. */
class CursorService : AccessibilityService() {
    private var subscription: Job? = null
    private var pointer: Pointer? = null

    companion object {
        private var overlay = java.lang.ref.WeakReference<ImageView>(null)
        internal fun ownsWindow(id: Int): Boolean {
            val view = overlay.get() ?: return false
            if (!view.isAttachedToWindow || id < 0) return false
            val own = view.createAccessibilityNodeInfo()
            return try { own.windowId == id } finally { if (android.os.Build.VERSION.SDK_INT < 33) own.recycle() }
        }
    }

    public override fun onServiceConnected() {
        super.onServiceConnected()
        disconnect()
        subscription = CoroutineScope(Dispatchers.Main.immediate).launch {
            VelodyRuntime.controllers.collectLatest { controller ->
                val ui = controller?.ui ?: return@collectLatest
                ui.map { it.powered && it.resident && !it.needsPermission }
                    .distinctUntilChanged()
                    .collectLatest { wanted -> if (wanted) Pointer().watch() }
            }
        }
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit

    override fun onInterrupt() {
        pointer?.hide()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        pointer?.refresh()
    }

    override fun onUnbind(intent: Intent): Boolean {
        disconnect()
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        disconnect()
        super.onDestroy()
    }

    private fun disconnect() {
        subscription?.cancel()
        subscription = null
        pointer?.hide()
        pointer = null
    }

    /** One owner per uninterrupted resident session, including its display and unlock callbacks. */
    private inner class Pointer : BroadcastReceiver(), DisplayManager.DisplayListener {
        private val displays = getSystemService(DisplayManager::class.java)
        private val power = getSystemService(PowerManager::class.java)
        private val lock = getSystemService(KeyguardManager::class.java)
        private val windows = getSystemService(WindowManager::class.java)
        private val avoid = WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout()
        private val frame = LayoutParams(
            LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            LayoutParams.FLAG_NOT_TOUCHABLE or LayoutParams.FLAG_NOT_FOCUSABLE,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.END
            setFitInsetsTypes(avoid)
            setFitInsetsIgnoringVisibility(true)
        }
        private var screenOff = false
        private var shown: ImageView? = null
        private var target: Box? = null

        suspend fun watch() {
            val changes = IntentFilter(Intent.ACTION_SCREEN_OFF).apply {
                addAction(Intent.ACTION_SCREEN_ON)
                addAction(Intent.ACTION_USER_PRESENT)
            }
            ContextCompat.registerReceiver(this@CursorService, this, changes, ContextCompat.RECEIVER_NOT_EXPORTED)
            displays.registerDisplayListener(this, null)
            pointer = this
            try {
                PhoneTasks.cursor.collect {
                    target = it
                    refresh()
                }
            } finally {
                if (pointer === this) pointer = null
                hide()
                displays.unregisterDisplayListener(this)
                unregisterReceiver(this)
            }
        }

        override fun onReceive(context: Context, intent: Intent) {
            screenOff = intent.action == Intent.ACTION_SCREEN_OFF
            refresh()
        }

        override fun onDisplayAdded(displayId: Int) = onDisplayChanged(displayId)

        override fun onDisplayChanged(displayId: Int) {
            if (displayId == Display.DEFAULT_DISPLAY) refresh()
        }

        override fun onDisplayRemoved(displayId: Int) {
            if (displayId == Display.DEFAULT_DISPLAY) hide()
        }

        fun refresh() {
            if (pointer !== this) return // a callback already queued before cancellation
            if (screenOff || !power.isInteractive || displays.getDisplay(Display.DEFAULT_DISPLAY)?.state != Display.STATE_ON ||
                lock.isKeyguardLocked || lock.isDeviceLocked
            ) return hide()

            // The system can revoke the overlay token or switch displays before unbind reaches us.
            try {
                place()
            } catch (_: WindowManager.BadTokenException) {
                hide()
            } catch (_: WindowManager.InvalidDisplayException) {
                hide()
            } catch (_: SecurityException) {
                hide()
            }
        }

        private fun place() {
            val metrics = windows.currentWindowMetrics
            val insets = metrics.windowInsets.getInsetsIgnoringVisibility(avoid)
            val width = metrics.bounds.width() - insets.left - insets.right
            val height = metrics.bounds.height() - insets.top - insets.bottom
            val density = resources.displayMetrics.density
            val side = minOf((36 * density).roundToInt(), width, height)
            if (side <= 0) return hide()
            // Fit insets already move the origin. Stay near the outer edge, away from a centre fold.
            val box = target
            val tip = (side * 3.8f / 48).roundToInt()
            val edge = if (box == null) minOf((12 * density).roundToInt(), width - side) else {
                val x = (box.left + box.right) / 2 - metrics.bounds.left - insets.left - tip
                (width - side - x).coerceIn(0, width - side)
            }
            val down = if (box == null) (height - side) / 4 else {
                ((box.top + box.bottom) / 2 - metrics.bounds.top - insets.top - tip).coerceIn(0, height - side)
            }
            val view = shown
            if (view != null && frame.width == side && frame.x == edge && frame.y == down) {
                acknowledge(view, box)
                return
            }
            PhoneTasks.placed(null)
            frame.width = side
            frame.height = side
            frame.x = edge
            frame.y = down
            if (view == null) {
                val image = ImageView(this@CursorService).apply {
                    setImageResource(R.drawable.ic_velody_cursor)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                    addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
                        override fun onViewAttachedToWindow(v: View) = Unit
                        override fun onViewDetachedFromWindow(v: View) {
                            if (shown === v) {
                                shown = null
                                PhoneTasks.placed(null)
                            }
                            if (CursorService.overlay.get() === v) CursorService.overlay.clear()
                        }
                    })
                }
                windows.addView(image, frame)
                shown = image
                overlay = java.lang.ref.WeakReference(image)
                acknowledge(image, box, afterLayout = true)
            } else {
                try {
                    windows.updateViewLayout(view, frame)
                } catch (_: IllegalArgumentException) {
                    return hide()
                }
                acknowledge(view, box, afterLayout = true)
            }
        }

        private fun acknowledge(view: ImageView, box: Box?, afterLayout: Boolean = false) {
            if (box == null) return
            fun post() {
                view.post {
                    // Acknowledge only the frame the task is still waiting for, once it is on screen.
                    if (pointer === this && shown === view && target == box && PhoneTasks.cursor.value == box &&
                        view.isAttachedToWindow && view.isLaidOut && !view.isLayoutRequested && view.isShown
                    ) PhoneTasks.placed(box)
                }
            }
            if (afterLayout || !view.isLaidOut || view.isLayoutRequested) view.doOnPreDraw { post() }
            else post()
        }

        fun hide() {
            PhoneTasks.placed(null)
            val view = shown ?: return
            shown = null
            if (overlay.get() === view) overlay.clear()
            try {
                windows.removeViewImmediate(view)
            } catch (_: IllegalArgumentException) {
                // The window was already detached with its token.
            }
        }
    }
}
