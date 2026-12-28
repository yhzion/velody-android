package io.github.yhzion.velody.cast

import android.app.Activity
import android.content.Context
import android.content.Intent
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
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.MainThread
import androidx.annotation.RequiresApi
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import io.github.yhzion.velody.ui.StageAddress
import io.github.yhzion.velody.voice.VoiceController
import java.util.UUID

/** Only the native switch can start this. A fresh WebView inherits the switch, not vice versa. */
@RequiresApi(37)
internal class Caster private constructor(
    private val owner: Context,
    private val controller: VoiceController,
    private val connect: (CastLink) -> Unit,
    private val captureIntent: (Context) -> Intent,
) {
    companion object {
        private var shared: Caster? = null
        @MainThread
        internal fun stopFor(controller: VoiceController) {
            shared?.takeIf { it.controller === controller }?.stop()
        }

        fun attach(
            activity: MainActivity,
            controller: VoiceController,
            connect: (CastLink) -> Unit = CastLink::connect,
            captureIntent: (Context) -> Intent = ::screenCapture,
        ): Caster {
            val caster = shared ?: Caster(activity.applicationContext, controller, connect, captureIntent).also { shared = it }
            caster.windows.attach(activity)
            return caster
        }

        private fun screenCapture(owner: Context): Intent {
            val config = MediaProjectionConfig.Builder()
                .setSourceEnabled(MediaProjectionConfig.PROJECTION_SOURCE_DISPLAY, false)
                .setInitiallySelectedSource(MediaProjectionConfig.PROJECTION_SOURCE_APP)
                .setAudioRequested(true).build()
            return owner.getSystemService(MediaProjectionManager::class.java).createScreenCaptureIntent(config)
        }
    }
    private val handoff = Handoff()
    private val windows = CastWindows<MainActivity>()
    private val visible = mutableSetOf<MainActivity>()
    private val focused get() = windows.focused { it.hasWindowFocus() }
    private val pages = mutableMapOf<MainActivity, (Boolean) -> Unit>()
    fun detach(activity: MainActivity) {
        visible.remove(activity)
        pages.remove(activity)
        val last = windows.detach(activity)
        if (last || asking?.activity === activity) stop()
        if (last) shared = null else focusChanged()
    }

    private val main = Handler(Looper.getMainLooper())
    private val volume = PhoneVolume(owner)
    private val side = SoundSide()
    private var link by mutableStateOf<CastLink?>(null)
    private var wanted by mutableStateOf(false)

    fun broadcast(ready: Boolean) = nativeBroadcast(link != null, wanted, ready)

    private class Picker(val activity: MainActivity, val launcher: ActivityResultLauncher<Intent>)
    private var asking: Picker? = null
    private var service: String? = null
    private var address: String? = null
    private var projection: MediaProjection? = null
    private var callback: MediaProjection.Callback? = null
    private var gate = Gate()
    private var screen: ScreenEncoder? = null
    @Volatile private var audio: SoundCapture? = null
    private var matched = false
    private var quiet = false
    private var delay: Long? = null
    @Volatile private var sending = false
    private var generation = 0L
    private val powered get() = controller.ui.value.powered
    private fun live(version: Long) = version == generation && powered

    private fun granted(id: String, result: ActivityResult) {
        val picker = asking ?: return
        asking = null
        Handler(Looper.getMainLooper()).post { picker.launcher.unregister() }
        val data = result.data
        if (!powered || result.resultCode != Activity.RESULT_OK || data == null) return stop()
        guard {
            service = id
            CastService.begin(owner, id, data) { grant ->
                if (service != id || !powered) {
                    release { grant?.stop() }
                    if (service == id) stop()
                } else guard {
                    share(checkNotNull(grant))
                }
            }
        }
    }

    fun toggle(on: Boolean, stage: StageAddress?) {
        if (!on) return stop()
        if (!powered || shared !== this || link != null || stage == null) return
        guard {
            val version = generation
            val socket = CastLink(stage.cast) { if (live(version)) order(it) }
            address = stage.cast
            link = socket
            pages.values.forEach { if (live(version)) it(true) }
            if (live(version)) connect(socket)
            if (live(version)) main.post(heartbeat)
        }
    }

    fun pageOpened(activity: MainActivity, stage: StageAddress, page: (Boolean) -> Unit) {
        if (address != null && address != stage.cast) stop()
        pages[activity] = page
        if (link != null) page(true)
    }

    private val unseen = Runnable { stop() }
    fun visible(activity: MainActivity, started: Boolean) {
        if (started) visible.add(activity) else visible.remove(activity)
        main.removeCallbacks(unseen) // each time he leaves it has its own three seconds
        if (matched && controller.ui.value.resident && visible.isEmpty()) main.postDelayed(unseen, 3_000)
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
        if (!powered || !wanted || asking != null || service != null) return
        val activity = focused ?: return
        // One result key per launch, even if the same Activity opens a second picker after Stop.
        val id = "cast:${UUID.randomUUID()}"
        val version = generation
        lateinit var launcher: ActivityResultLauncher<Intent>
        launcher = activity.activityResultRegistry.register(id, ActivityResultContracts.StartActivityForResult()) {
            if (version == generation && asking?.launcher === launcher) granted(id, it)
            else Handler(Looper.getMainLooper()).post { launcher.unregister() }
        }
        asking = Picker(activity, launcher)
        launcher.launch(captureIntent(owner))
    }

    private fun share(grant: MediaProjection) {
        projection = grant
        val current = gate
        val version = generation
        val failed: (Exception) -> Unit = { error ->
            main.post { if (live(version)) fail(error) }
        }
        val listener = object : MediaProjection.Callback() {
            override fun onStop() { if (version == generation) stop() }
            override fun onCapturedContentResize(width: Int, height: Int) {
                if (live(version) && width > 0 && height > 0) current.captured = Shape(width, height)
            }
            override fun onCapturedContentVisibilityChanged(isVisible: Boolean) {
                if (live(version)) current.visible = isVisible
            }
        }
        callback = listener
        grant.registerCallback(listener, main)
        val socket = checkNotNull(link)
        val video = ScreenEncoder(grant, owner.resources.displayMetrics.densityDpi, current,
            { socket.queued }, { kind, at, bytes -> (sending && current.open && powered).also { if (it) socket.send(kind, at, bytes) } }, failed)
        screen = video
        val bounds = windows.latest.windowManager.currentWindowMetrics.bounds
        video.start(Shape(bounds.width(), bounds.height()))
        main.postDelayed({
            if (!matched && live(version)) {
                Log.w("Cast", "window mismatch: visible=${gate.visible} view=${gate.window} capture=${gate.captured}")
                Toast.makeText(owner, "Select Velody as the app to share.", Toast.LENGTH_LONG).show()
                stop()
            }
        }, 3000)
    }

    private fun sync() {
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
                { k, at, bytes -> (sending && current.open && powered && audio === capture && socket.queued < 1_875_000).also { if (it) socket.send(k, at, bytes) } },
                { e -> main.post { if (live(version) && audio === capture) fail(e) } })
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
            if (!powered) return@guard stop()
            val version = generation
            updateWindow()
            requestIfNeeded()
            if (!live(version)) return@guard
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
        stop()
        Toast.makeText(owner, "Couldn't start casting the screen.", Toast.LENGTH_LONG).show()
    }

    private inline fun release(action: () -> Unit) {
        try { action() } catch (e: Exception) { Log.w("Cast", "release failed", e) }
    }

    fun stop() {
        handoff.hold(false, 0)
        generation++
        sending = false
        gate.visible = false
        main.removeCallbacksAndMessages(null)
        // Keep an outstanding picker registered to discard its eventual result rather than save it.
        asking = null
        val id = service
        service = null
        val socket = link
        link = null
        address = null
        wanted = false
        matched = false
        release { screen?.close() }
        screen = null
        release { audio?.stop() }
        audio = null
        gate = Gate()
        val old = projection
        projection = null
        val listener = callback
        callback = null
        if (listener != null) release { old?.unregisterCallback(listener) }
        release { old?.stop() }
        if (id != null) release { CastService.end(id) }
        side.hear(false, 0)
        delay = null
        quiet = false
        release { volume.restore() }
        release { controller.sharing(false, null) }
        if (socket != null) {
            release {
                socket.tell(CastCodec.quiet(false, nowUs()))
                socket.tell(CastCodec.state(false))
            }
            release { socket.close() }
        }
        pages.values.forEach { page -> release { page(false) } }
    }
}
