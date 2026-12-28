package io.github.yhzion.velody.wake

import android.app.Activity
import android.app.KeyguardManager
import android.os.Bundle
import android.view.Gravity
import android.widget.TextView

/** A notification tap may show this window, never the conversation, over the keyguard. */
class WakeUnlockActivity : Activity() {
    private var asked = false
    internal val dismissal = object : KeyguardManager.KeyguardDismissCallback() {
        override fun onDismissSucceeded() = WakeUnlock.result(this@WakeUnlockActivity, true)
        override fun onDismissCancelled() = WakeUnlock.result(this@WakeUnlockActivity, false)
        override fun onDismissError() = WakeUnlock.result(this@WakeUnlockActivity, false)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (!WakeUnlock.attach(this, savedInstanceState != null)) return finish()
        setShowWhenLocked(true)
        setTurnScreenOn(true)
        setContentView(TextView(this).apply {
            gravity = Gravity.CENTER
            setText(io.github.yhzion.velody.R.string.wake_unlock)
        })
    }

    override fun onPostResume() {
        super.onPostResume()
        if (asked || isFinishing || !WakeUnlock.mayAsk(this)) return
        asked = true
        val guard = getSystemService(KeyguardManager::class.java)
        // The system may have finished authenticating the tap before showing this window.
        if (!guard.isKeyguardLocked && !guard.isDeviceLocked) return dismissal.onDismissSucceeded()
        try {
            guard.requestDismissKeyguard(this, dismissal)
        } catch (_: SecurityException) {
            dismissal.onDismissError()
        }
    }

    override fun onStop() {
        WakeUnlock.result(this, false)
        super.onStop()
    }

    override fun onDestroy() {
        WakeUnlock.result(this, false)
        super.onDestroy()
    }
}
