package io.github.yhzion.velody.phone

import android.accessibilityservice.AccessibilityService
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.view.accessibility.AccessibilityEvent
import androidx.core.content.ContextCompat

/** Binding grants no session. Events are stop signals, never a source of screen data. */
internal class PhoneService : AccessibilityService() {
    private var connected = false
    private val screenOff = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (connected && intent.action == Intent.ACTION_SCREEN_OFF) {
                PhoneTasks.cancel()
                io.github.yhzion.velody.VelodyRuntime.instance?.allowPhoneTasks(false)
            }
        }
    }

    public override fun onServiceConnected() {
        super.onServiceConnected()
        if (Build.VERSION.SDK_INT >= 33) setCacheEnabled(false)
        if (!connected) {
            ContextCompat.registerReceiver(
                this, screenOff, IntentFilter(Intent.ACTION_SCREEN_OFF), ContextCompat.RECEIVER_NOT_EXPORTED,
            )
            connected = true
        }
        PhoneTasks.bind(this)
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) {
        if (event?.eventType == AccessibilityEvent.TYPE_TOUCH_INTERACTION_START ||
            event?.eventType == AccessibilityEvent.TYPE_TOUCH_EXPLORATION_GESTURE_START) PhoneTasks.cancel()
    }

    override fun onInterrupt() {
        PhoneTasks.cancel()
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
        if (!connected) return
        connected = false
        PhoneTasks.unbind(this)
        unregisterReceiver(screenOff)
    }
}
