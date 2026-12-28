package io.github.yhzion.velody.voice

import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Handler
import android.os.PowerManager
import android.util.AtomicFile
import androidx.core.content.ContextCompat
import io.github.yhzion.velody.wake.WakeUnlock
import java.io.File
import java.io.IOException

/** Local capture is a distinct recording lifetime, not muted conversation audio. */
internal class Standby(
    private val context: Context,
    private val main: Handler,
    private val thread: AudioThread,
    private val owner: VoiceController,
) {
    private val lock = context.getSystemService(KeyguardManager::class.java)
    private val power = context.getSystemService(PowerManager::class.java)
    // While nothing sounds it is not known whether a headset would really play it: only a voice that is always on may ask.
    private val unlock = WakeUnlock(context) { owner.ui.value.voiceMode == VoiceMode.ALWAYS }
    private val ownFile = AtomicFile(File(context.noBackupFilesDir, OWN_VOICE))
    private var detector: WakeDetector? = null
    @Volatile private var attempt: Any? = null
    @Volatile private var recording: Any? = null
    @Volatile private var source = Any()
    private class LessonToken {
        // Only the audio thread reads or changes the session.
        var session: OwnVoice.Lesson? = null
    }
    @Volatile private var lesson: LessonToken? = null

    @Volatile private var screen: BroadcastReceiver? = null

    fun present(): Boolean = power.isInteractive && !lock.isDeviceLocked && !lock.isKeyguardLocked

    fun begin() {
        watchScreen()
        recording = Any()
    }

    /** He teaches his call: the detector starts over, so nothing of before is in his first call. */
    fun beginLesson() {
        watchScreen()
        val token = LessonToken()
        lesson = token
        thread.run {
            if (lesson === token) spotter(token)?.let { spotter ->
                spotter.reset()
                token.session = OwnVoice.Lesson(spotter)
            }
        }
    }

    /** Called on the local capture path only. The detector never retains PCM between sessions. */
    fun accept(samples: ShortArray, count: Int) {
        lesson?.let { return learn(it, samples, count) }
        val current = recording ?: return
        val input = source
        val readyAtRead = owner.linkReady()
        val spotter = spotter(current) ?: return
        if (spotter.accept(samples, count) && current === recording && readyAtRead) {
            val heard = android.os.SystemClock.elapsedRealtime()
            main.post {
                if (android.os.SystemClock.elapsedRealtime() - heard < 2_000L) {
                    owner.detectedWake(current, input)
                }
            }
        }
    }

    /** While a lesson runs the read goes to it alone: only what the call was worth leaves the audio thread. */
    private fun learn(token: LessonToken, samples: ShortArray, count: Int) {
        val session = token.session ?: return
        val heard = session.hear(samples, count) ?: return
        val own = if (heard == OwnVoice.Lesson.Heard.DONE) session.result().also { token.session = null } else null
        val heardCount = session.count
        main.post { owner.lessonHeard(token, heard, heardCount, own) }
    }

    /** The spotter, read the first time it is needed, with his own calls beside the built-in ones. */
    private fun spotter(token: Any): WakeDetector? {
        detector?.let { return it }
        return try {
            context.assets.open("wake-ko.bin").use { WakeDetector.load(it.readBytes()) }.also {
                it.own = own()
                detector = it
            }
        } catch (_: IllegalArgumentException) {
            postFailure(token)
            null
        } catch (_: IOException) {
            postFailure(token)
            null
        }
    }

    /** His taught calls as the file has them. What cannot be read is no voice, and goes. */
    fun own(): OwnVoice? = try {
        ownFile.openRead().use { OwnVoice.read(it.readBytes()) }
    } catch (_: IllegalArgumentException) {
        ownFile.delete()
        null
    } catch (_: IOException) {
        ownFile.delete()
        null
    }

    /** What a finished lesson found is his voice, in the file and in the detector; whether it could be written is told. */
    fun keep(own: OwnVoice) = thread.run {
        val kept = try {
            ownFile.startWrite().let { out ->
                try {
                    out.write(own.toBytes())
                    ownFile.finishWrite(out)
                    true
                } catch (_: IOException) {
                    ownFile.failWrite(out)
                    false
                }
            }
        } catch (_: IOException) {
            false
        }
        if (kept) detector?.own = own
        owner.voiceKept(kept)
    }

    /** No voice of his own is kept, in the file or in the detector, whatever else is going on. */
    fun forget() {
        invalidateDetections()
        thread.run {
            invalidateDetections()
            detector?.own = null
            ownFile.delete()
            owner.voiceForgotten()
        }
    }

    fun listening(token: Any): Boolean = recording === token || lesson === token

    fun listening(token: Any, input: Any): Boolean = listening(token) && input === source

    fun invalidateDetections() {
        source = Any()
    }

    fun reset() {
        invalidateDetections()
        detector?.reset()
    }

    fun failure() {
        val current = recording ?: lesson ?: return
        postFailure(current)
    }

    /** Somebody else has the microphone. Waiting for the call goes on when it is free; a lesson says so at once. */
    fun busy() {
        postFailure(lesson ?: return)
    }

    private fun postFailure(token: Any) {
        main.post { owner.wakeUnavailable(token) }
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
        lesson = null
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

    private fun watchScreen() {
        if (screen == null) {
            val next = object : BroadcastReceiver() {
                override fun onReceive(context: Context, intent: Intent) {
                    if (screen === this && intent.action == Intent.ACTION_SCREEN_OFF) owner.returnToStandby()
                }
            }
            screen = next
            ContextCompat.registerReceiver(context, next, IntentFilter(Intent.ACTION_SCREEN_OFF), ContextCompat.RECEIVER_NOT_EXPORTED)
        }
    }

    companion object {
        const val OWN_VOICE = "wake-own.bin"
    }
}
