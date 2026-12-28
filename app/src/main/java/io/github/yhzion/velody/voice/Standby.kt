package io.github.yhzion.velody.voice

import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Handler
import android.os.PowerManager
import androidx.core.content.ContextCompat
import io.github.yhzion.velody.wake.WakeUnlock

/** Local capture is a distinct recording lifetime, not muted conversation audio. */
internal class Standby(
    private val context: Context,
    private val main: Handler,
    private val owner: VoiceController,
    private val newEar: (Context) -> WakeEar,
) {
    private val lock = context.getSystemService(KeyguardManager::class.java)
    private val power = context.getSystemService(PowerManager::class.java)
    // While nothing sounds it is not known whether a headset would really play it: only a voice that is always on may ask.
    private val unlock = WakeUnlock(context) { owner.ui.value.voiceMode == VoiceMode.ALWAYS }
    private var ear: WakeEar? = null
    @Volatile private var attempt: Any? = null
    @Volatile private var recording: Any? = null
    @Volatile private var source = Any()

    @Volatile private var screen: BroadcastReceiver? = null

    fun present(): Boolean = power.isInteractive && !lock.isDeviceLocked && !lock.isKeyguardLocked

    fun begin() {
        if (screen == null) {
            val next = object : BroadcastReceiver() {
                override fun onReceive(context: Context, intent: Intent) {
                    if (screen === this && intent.action == Intent.ACTION_SCREEN_OFF) owner.returnToStandby()
                }
            }
            screen = next
            ContextCompat.registerReceiver(context, next, IntentFilter(Intent.ACTION_SCREEN_OFF), ContextCompat.RECEIVER_NOT_EXPORTED)
        }
        recording = Any()
    }

    /** Called before the microphone opens: the first time it reads the model, and a phone takes a moment for that. */
    fun prepare(): Boolean {
        if (ear != null) return true
        try {
            ear = newEar(context)
        } catch (e: IllegalArgumentException) { // no model
            android.util.Log.e("Standby", "the wake word model is missing", e)
        } catch (e: LinkageError) { // nothing that runs it
            android.util.Log.e("Standby", "the wake word model cannot run here", e)
        }
        return ear != null
    }

    /** Called on the local capture path only. The ear keeps no sound between sessions. */
    fun accept(samples: ShortArray, count: Int) {
        val current = recording ?: return
        val input = source
        val readyAtRead = owner.linkReady()
        val ear = ear ?: return
        if (ear.accept(samples, count) && current === recording && readyAtRead) {
            val heard = android.os.SystemClock.elapsedRealtime()
            main.post {
                if (android.os.SystemClock.elapsedRealtime() - heard < 2_000L) {
                    owner.detectedWake(current, input)
                }
            }
        }
    }

    fun listening(token: Any): Boolean = recording === token

    fun listening(token: Any, input: Any): Boolean = listening(token) && input === source

    fun invalidateDetections() {
        source = Any()
    }

    fun reset() {
        invalidateDetections()
        ear?.reset()
    }

    fun failure() {
        val current = recording ?: return
        main.post { if (recording === current) owner.wakeUnavailable(current) }
    }

    fun requestUnlock() {
        recording = null
        val token = Any()
        attempt = token
        unlock.detected(
            allowed = { attempt === token && owner.ui.value.wake == WakeState.UNLOCKING && owner.linkReady() &&
                context.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) == android.content.pm.PackageManager.PERMISSION_GRANTED },
            resume = { until -> owner.finishWake(token, true, until) },
            cancelled = { owner.finishWake(token, false, 0L) },
        )
    }

    fun consume(token: Any): Boolean {
        if (attempt !== token) return false
        attempt = null
        return true
    }

    fun end() {
        recording = null
        if (attempt != null) {
            attempt = null
            // The audio controller also receives events off main. Do not cancel a later challenge.
            main.post { if (attempt == null) unlock.cancel() }
        }
        screen?.let {
            screen = null
            context.unregisterReceiver(it)
        }
    }
}
