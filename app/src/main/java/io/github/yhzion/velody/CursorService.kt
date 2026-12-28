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
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/** Only a window. Binding (including at boot) must never start a voice session. */
class CursorService : AccessibilityService() {
    private var subscription: Job? = null
    private var pointer: Pointer? = null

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

        suspend fun watch() {
            val changes = IntentFilter(Intent.ACTION_SCREEN_OFF).apply {
                addAction(Intent.ACTION_SCREEN_ON)
                addAction(Intent.ACTION_USER_PRESENT)
            }
            ContextCompat.registerReceiver(this@CursorService, this, changes, ContextCompat.RECEIVER_NOT_EXPORTED)
            displays.registerDisplayListener(this, null)
            pointer = this
            try {
                refresh()
                awaitCancellation()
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
            val edge = minOf((12 * density).roundToInt(), width - side)
            val down = (height - side) / 4
            val view = shown
            if (view != null && frame.width == side && frame.x == edge && frame.y == down) return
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
                            if (shown === v) shown = null
                        }
                    })
                }
                windows.addView(image, frame)
                shown = image
            } else {
                try {
                    windows.updateViewLayout(view, frame)
                } catch (_: IllegalArgumentException) {
                    if (shown === view) shown = null
                }
            }
        }

        fun hide() {
            val view = shown ?: return
            shown = null
            try {
                windows.removeViewImmediate(view)
            } catch (_: IllegalArgumentException) {
                // The window was already detached with its token.
            }
        }
    }
}
