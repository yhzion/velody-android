package io.github.yhzion.velody.cast

import android.app.Activity
import android.content.Context
import android.graphics.RectF
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import android.widget.Toast
import io.github.yhzion.velody.MainActivity
import androidx.activity.result.ActivityResult
import androidx.annotation.RequiresApi
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import io.github.yhzion.velody.ui.StageAddress
import io.github.yhzion.velody.voice.VoiceController

/** Only the native switch can start this. A fresh WebView inherits the switch, not vice versa. */
@RequiresApi(37)
internal class Caster private constructor(private val owner: Context, private val controller: VoiceController) {
    companion object {
        private var shared: Caster? = null
        fun attach(activity: MainActivity, controller: VoiceController): Caster {
            val caster = shared ?: Caster(activity.applicationContext, controller).also { shared = it }
            caster.windows.attach(activity)
            return caster
        }
    }
    private val handoff = Handoff()
    private val windows = CastWindows<MainActivity>()
    private val focused get() = windows.focused { it.hasWindowFocus() }
    private val pages = mutableMapOf<MainActivity, (Boolean) -> Unit>()
    fun detach(activity: MainActivity) {
        pages.remove(activity)
        val last = windows.detach(activity)
        if (last || asking === activity) stop()
        if (last) shared = null else focusChanged()
    }

    private val main = Handler(Looper.getMainLooper())
    private val volume = PhoneVolume(owner)
    private val side = SoundSide()
    private var link by mutableStateOf<CastLink?>(null)
    private var wanted by mutableStateOf(false)

    fun broadcast(ready: Boolean) = nativeBroadcast(link != null, wanted, ready)

    private var asking: MainActivity? = null
    private var service = false
    private var address: String? = null
    private var projection: MediaProjection? = null
    private var gate = Gate()
    private var screen: ScreenEncoder? = null
    @Volatile private var audio: SoundCapture? = null
    private var matched = false
    private var quiet = false
    private var delay: Long? = null
    @Volatile private var sending = false
    private var generation = 0L

    fun granted(activity: MainActivity, result: ActivityResult) {
        if (asking !== activity) return
        asking = null
        val data = result.data
        if (controller.tasks.blocksCast || result.resultCode != Activity.RESULT_OK || data == null) {
            stop()
        } else guard {
            service = true
            CastService.begin(owner, data) { granted ->
                guard {
                    share(checkNotNull(granted))
                }
            }
        }
    }

    fun toggle(on: Boolean, stage: StageAddress?) {
        if (!on) return stop()
        if (link != null || stage == null || !controller.tasks.casting(this, true)) return
        address = stage.cast
        pages.values.forEach { it(true) }
        link = CastLink(stage.cast, ::order).also { it.connect() }
        main.post(heartbeat)
    }

    fun pageOpened(activity: MainActivity, stage: StageAddress, page: (Boolean) -> Unit) {
        if (address != null && address != stage.cast) stop()
        pages[activity] = page
        if (link != null && !controller.tasks.blocksCast) page(true)
    }

    fun front(activity: MainActivity, on: Boolean) {
        windows.front(activity, on)
        focusChanged()
    }

    fun focusChanged() {
        updateWindow()
        if (sending && !gate.open) guard { sync() }
    }

    private fun updateWindow() {
        val decor = focused?.window?.decorView
        if (decor == null || decor.width <= 0 || decor.height <= 0) {
            gate.window = null
            return
        }
        val window = Shape(decor.width, decor.height)
        val inner = decor.resources.configuration.smallestScreenWidthDp >= 600
        val turn = decor.display?.rotation ?: 0
        val cutout = decor.rootWindowInsets?.displayCutout
        val hole = cutout?.cutoutPath?.takeIf { !it.isEmpty }?.let { path -> RectF().apply { path.computeBounds(this) } }
            ?: cutout?.boundingRects?.firstOrNull()?.let { RectF(it) } ?: RectF()
        gate.geometry = Geometry.of(turn, inner, window, hole.left, hole.top, hole.right, hole.bottom)
        gate.window = window
    }

    private fun requestIfNeeded() {
        if (controller.tasks.blocksCast) return stop()
        if (!wanted || asking != null || service || projection != null) return
        val activity = focused ?: return
        val config = MediaProjectionConfig.Builder()
            .setSourceEnabled(MediaProjectionConfig.PROJECTION_SOURCE_DISPLAY, false)
            .setInitiallySelectedSource(MediaProjectionConfig.PROJECTION_SOURCE_APP)
            .setAudioRequested(true).build()
        val ask = owner.getSystemService(MediaProjectionManager::class.java).createScreenCaptureIntent(config)
        asking = activity
        activity.requestShare(ask)
    }

    private fun share(grant: MediaProjection) {
        projection = grant
        if (controller.tasks.blocksCast) return stop()
        val current = gate
        val version = generation
        val failed: (Exception) -> Unit = { error ->
            main.post { if (version == generation) fail(error) }
        }
        grant.registerCallback(object : MediaProjection.Callback() {
            override fun onStop() { if (projection === grant) stop() }
            override fun onCapturedContentResize(width: Int, height: Int) {
                if (width > 0 && height > 0) current.captured = Shape(width, height)
            }
            override fun onCapturedContentVisibilityChanged(isVisible: Boolean) { current.visible = isVisible }
        }, main)
        val socket = checkNotNull(link)
        val video = ScreenEncoder(grant, owner.resources.displayMetrics.densityDpi, current,
            { socket.queued }, { kind, at, bytes ->
                (sending && current.open && !controller.tasks.blocksCast).also { if (it) socket.send(kind, at, bytes) }
            }, failed)
        screen = video
        val bounds = windows.latest.windowManager.currentWindowMetrics.bounds
        video.start(Shape(bounds.width(), bounds.height()))
        main.postDelayed({
            if (!matched && projection === grant) {
                Log.w("Cast", "window mismatch: visible=${gate.visible} view=${gate.window} capture=${gate.captured}")
                Toast.makeText(owner, "Select Velody as the app to share.", Toast.LENGTH_LONG).show()
                stop()
            }
        }, 3000)
    }

    private fun sync() {
        if (controller.tasks.blocksCast) return stop()
        if (!matched && gate.open) {
            matched = true
            Log.i("Cast", "window matched ${gate.window}")
        }
        val active = wanted && matched && gate.open
        if (handoff.hold(sending && wanted && !active, SystemClock.elapsedRealtime())) return
        if (active == sending) return
        sending = active
        screen?.active = active
        if (active) {
            val socket = checkNotNull(link)
            controller.sharing(true, delay)
            socket.tell(CastCodec.state(true))
            socket.tell(CastCodec.quiet(quiet, nowUs()))
            screen?.key()
            val version = generation
            val current = gate
            lateinit var capture: SoundCapture
            capture = SoundCapture(checkNotNull(projection),
                { k, at, bytes ->
                    (sending && current.open && audio === capture && !controller.tasks.blocksCast && socket.queued < 1_875_000)
                        .also { if (it) socket.send(k, at, bytes) }
                },
                { e -> main.post { if (version == generation && audio === capture) fail(e) } })
            audio = capture
            capture.start()
        } else {
            audio?.stop()
            audio = null
            if (!gate.open) {
                side.hear(false, SystemClock.elapsedRealtime())
                route()
            }
            link?.tell(CastCodec.state(false))
        }
    }

    private fun order(command: CastOrder?) = guard {
        when (command) {
            null -> wanted = false
            is CastOrder.Wanted -> {
                wanted = command.on
                requestIfNeeded()
            }
            is CastOrder.Hears -> if (!command.on || sending) {
                delay = command.delayMs
                side.hear(command.on, SystemClock.elapsedRealtime())
                route()
            }
            is CastOrder.Clock -> link?.tell(CastCodec.clock(command.id, nowUs()))
            CastOrder.Key -> {
                screen?.key()
                audio?.config()
            }
        }
        sync()
    }

    private fun route() {
        if (side.quiet) volume.silence()
        if (side.quiet != quiet) {
            if (!side.quiet) volume.restore()
            quiet = side.quiet
            link?.tell(CastCodec.quiet(quiet, nowUs()))
            Log.i("Cast", "phone silent=$quiet")
        }
        controller.sharing(sending || quiet, delay)
    }

    private val heartbeat = object : Runnable {
        override fun run() = guard {
            if (link == null) return@guard
            // A voice draft can arrive while the activity (and Compose) is paused.
            if (controller.tasks.blocksCast) return@guard stop()
            updateWindow()
            requestIfNeeded()
            sync()
            side.tick(SystemClock.elapsedRealtime())
            route()
            main.postDelayed(this, 100)
        }
    }

    private fun guard(action: () -> Unit) {
        try { action() } catch (e: Exception) { fail(e) }
    }

    private fun fail(e: Exception) {
        Log.w("Cast", "capture stopped", e)
        Toast.makeText(owner, "Couldn't start casting the screen.", Toast.LENGTH_LONG).show()
        stop()
    }

    fun stop() {
        handoff.hold(false, 0)
        generation++
        main.removeCallbacksAndMessages(null)
        asking = null
        wanted = false
        sending = false
        matched = false
        screen?.close()
        screen = null
        audio?.stop()
        audio = null
        gate = Gate()
        val old = projection
        projection = null
        runCatching { old?.stop() }
        if (service) CastService.end(owner)
        service = false
        side.hear(false, 0)
        delay = null
        quiet = false
        runCatching { volume.restore() }
        controller.sharing(false, null)
        link?.run {
            tell(CastCodec.quiet(false, nowUs()))
            tell(CastCodec.state(false))
            close()
        }
        link = null
        address = null
        pages.values.forEach { it(false) }
        controller.tasks.casting(this, false)
    }
}
