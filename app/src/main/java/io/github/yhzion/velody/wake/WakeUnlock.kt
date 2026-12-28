package io.github.yhzion.velody.wake

import android.Manifest
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.hardware.display.DisplayManager
import android.media.AudioManager
import android.media.ToneGenerator
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.view.Display
import androidx.core.content.ContextCompat
import io.github.yhzion.velody.R
import java.util.Locale
import java.util.UUID

/** Main thread only. Neither the notification nor the activity can recreate a pending detection. The cue sounds only
 * while her voice may be [audible]; the notification asks in any case. */
internal class WakeUnlock(context: Context, private val audible: () -> Boolean = { true }) {
    private val app = context.applicationContext
    private val keyguard = app.getSystemService(KeyguardManager::class.java)
    private val power = app.getSystemService(PowerManager::class.java)
    private val displays = app.getSystemService(DisplayManager::class.java)

    private fun screenOn() = power.isInteractive &&
        displays.getDisplay(Display.DEFAULT_DISPLAY)?.state == Display.STATE_ON
    private fun unlocked() = !keyguard.isKeyguardLocked && !keyguard.isDeviceLocked
    private fun ready() = screenOn() && unlocked()

    fun detected(allowed: () -> Boolean, resume: (until: Long) -> Unit, cancelled: () -> Unit) {
        if (!allowed()) return cancelled()
        pending?.let {
            it.end(End.CANCEL)
            if (pending != null || !allowed()) return cancelled()
        }
        if (ready()) return resume(SystemClock.elapsedRealtime() + TIMEOUT_MS)
        val request = Request(allowed, resume, cancelled)
        pending = request
        request.start()
    }

    fun cancel() {
        pending?.takeIf { it.owner === this }?.end(End.STOP)
    }

    private enum class End { RESUME, CANCEL, STOP }

    private inner class Request(
        val allowed: () -> Boolean,
        val resume: (until: Long) -> Unit,
        val cancelled: () -> Unit,
    ) : BroadcastReceiver(), Runnable {
        val owner get() = this@WakeUnlock
        val id = UUID.randomUUID().toString()
        var activity: WakeUnlockActivity? = null
        private val deadline = SystemClock.elapsedRealtime() + TIMEOUT_MS
        private val main = Handler(Looper.getMainLooper())
        val cue = UnlockCue(main)
        private val notices = app.getSystemService(NotificationManager::class.java)
        private var tap: PendingIntent? = null
        private var swipe: PendingIntent? = null
        private var registered = false
        private var wasOn = screenOn()
        private var wasUnlocked = unlocked()

        fun start() {
            val posted = try { postNotice() } catch (_: SecurityException) { false }
            if (!posted) return end(End.CANCEL)
            run()
            if (pending === this && audible()) cue.start(app) { audible() && live() && !ready() }
        }

        private fun postNotice(): Boolean {
            if (Build.VERSION.SDK_INT >= 33 && app.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
                PackageManager.PERMISSION_GRANTED) return false
            if (!notices.areNotificationsEnabled()) return false
            notices.createNotificationChannel(NotificationChannel(CHANNEL, "Unlock requests", NotificationManager.IMPORTANCE_HIGH)
                .apply { setSound(null, null) })
            val channel = notices.getNotificationChannel(CHANNEL) ?: return false
            if (channel.importance == NotificationManager.IMPORTANCE_NONE) return false

            val filter = IntentFilter(Intent.ACTION_SCREEN_OFF).apply {
                addAction(Intent.ACTION_USER_PRESENT)
                addAction(DISMISS)
            }
            ContextCompat.registerReceiver(app, this, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
            registered = true
            // Only a user tap launches UI. Keep this neutral window out of the app's normal task.
            val open = Intent(app, WakeUnlockActivity::class.java).setIdentifier(id).addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_MULTIPLE_TASK or Intent.FLAG_ACTIVITY_EXCLUDE_FROM_RECENTS)
            val dismiss = Intent(DISMISS).setPackage(app.packageName).setIdentifier(id)
            val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_ONE_SHOT
            tap = PendingIntent.getActivity(app, 0, open, flags)
            swipe = PendingIntent.getBroadcast(app, 0, dismiss, flags)
            val remaining = deadline - SystemClock.elapsedRealtime()
            if (remaining <= 0) return false
            notices.notify(CHANNEL, 0, Notification.Builder(app, CHANNEL)
                .setSmallIcon(R.drawable.ic_velody_notify)
                .setContentTitle("Unlock to continue").setContentText("Tap to open the unlock screen.")
                .setVisibility(Notification.VISIBILITY_PUBLIC).setLocalOnly(true)
                .setContentIntent(tap).setDeleteIntent(swipe).setAutoCancel(true)
                .setTimeoutAfter(remaining).build())
            return true
        }

        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                Intent.ACTION_SCREEN_OFF -> end(End.CANCEL)
                DISMISS -> if (intent.identifier == id) end(End.CANCEL)
                // Once attached, only the system dismissal result can authorize this window.
                Intent.ACTION_USER_PRESENT -> if (activity == null) end(End.RESUME)
            }
        }

        fun live(): Boolean {
            if (pending !== this) return false
            val on = screenOn()
            val open = unlocked()
            if (!allowed() || SystemClock.elapsedRealtime() >= deadline || (wasOn && !on) || (wasUnlocked && !open)) {
                end(End.CANCEL)
                return false
            }
            wasOn = on
            wasUnlocked = open
            return true
        }

        override fun run() {
            // Relocking and revocation need not generate a screen-off broadcast.
            if (!live()) return
            // The display came on with nothing to unlock: no dismissal or broadcast will tell.
            if (activity == null && ready()) return end(End.RESUME)
            if (!audible()) cue.stop() // he has turned her voice off meanwhile
            main.postDelayed(this, minOf(250L, deadline - SystemClock.elapsedRealtime()))
        }

        fun end(reason: End) {
            if (pending !== this) return
            pending = null
            main.removeCallbacksAndMessages(null)
            cue.stop()
            if (registered) app.unregisterReceiver(this)
            tap?.cancel()
            swipe?.cancel()
            notices.cancel(CHANNEL, 0)
            val window = activity
            activity = null
            val leaving = window != null && (window.isFinishing || window.isDestroyed || window.isChangingConfigurations)
            if (!leaving) window?.finish()
            if (reason == End.STOP) return
            // Handler time excludes deep sleep. Check elapsed time and actual lock state even on success.
            if (reason == End.RESUME && !leaving && allowed() && SystemClock.elapsedRealtime() < deadline && ready()) {
                resume(deadline)
            } else cancelled()
        }
    }

    companion object {
        private const val TIMEOUT_MS = 20_000L
        private const val CHANNEL = "velody_unlock"
        private const val DISMISS = "io.github.yhzion.velody.wake.DISMISS"
        private var pending: Request? = null

        internal fun attach(window: WakeUnlockActivity, restored: Boolean): Boolean {
            val request = pending ?: return false
            if (window.intent.identifier != request.id) return false
            if (restored || request.activity != null) {
                request.end(End.CANCEL)
                return false
            }
            if (!request.live()) return false
            request.activity = window
            request.cue.stop()
            return true
        }

        internal fun mayAsk(window: WakeUnlockActivity): Boolean =
            pending?.let { it.activity === window && it.live() } == true

        internal fun result(window: WakeUnlockActivity, success: Boolean) {
            pending?.takeIf { it.activity === window }?.end(if (success) End.RESUME else End.CANCEL)
        }
    }
}

/** Only a fixed phrase goes to a locally installed Korean voice. Bound even a hung engine's startup. */
private class UnlockCue(private val main: Handler) : UtteranceProgressListener() {
    private var needed: (() -> Boolean)? = null
    private var speaker: TextToSpeech? = null
    private var tone: ToneGenerator? = null
    private val fallback = Runnable { beep() }

    fun start(context: Context, current: () -> Boolean) {
        needed = current
        main.postDelayed(fallback, 2_500L)
        try {
            speaker = TextToSpeech(context) { status -> main.post { initialized(status) } }
        } catch (_: SecurityException) {
            beep()
        }
    }

    private fun initialized(status: Int) {
        val engine = speaker ?: return
        if (needed?.invoke() != true) return stop()
        if (status != TextToSpeech.SUCCESS) return beep()
        val korean = engine.voices?.firstOrNull {
            it.locale.language == Locale.KOREAN.language && !it.isNetworkConnectionRequired &&
                TextToSpeech.Engine.KEY_FEATURE_NOT_INSTALLED !in it.features
        }
        if (korean == null || engine.setVoice(korean) != TextToSpeech.SUCCESS ||
            engine.setOnUtteranceProgressListener(this) != TextToSpeech.SUCCESS ||
            engine.speak("계속하려면 잠금을 해제해 주세요.", TextToSpeech.QUEUE_FLUSH, null, "unlock") != TextToSpeech.SUCCESS
        ) beep()
    }

    override fun onStart(utteranceId: String?) = main.removeCallbacks(fallback)
    override fun onDone(utteranceId: String?) { main.post { stop() } }
    override fun onError(utteranceId: String?) { main.post(fallback) }

    private fun beep() {
        val current = needed ?: return
        stop()
        if (!current()) return
        try {
            tone = ToneGenerator(AudioManager.STREAM_MUSIC, 50)
            tone?.startTone(ToneGenerator.TONE_PROP_BEEP, 200)
            main.postDelayed({ stop() }, 300L)
        } catch (_: RuntimeException) {
            // No audio output available; the tap remains usable.
            stop()
        }
    }

    fun stop() {
        needed = null
        main.removeCallbacks(fallback)
        speaker?.stop()
        speaker?.shutdown()
        speaker = null
        tone?.release()
        tone = null
    }
}
