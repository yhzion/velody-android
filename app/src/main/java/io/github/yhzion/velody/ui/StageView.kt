package io.github.yhzion.velody.ui

import android.annotation.SuppressLint
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.PerformanceHintManager
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import android.view.FrameMetrics
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.webkit.ConsoleMessage
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.webkit.WebViewRenderProcess
import android.webkit.WebViewRenderProcessClient
import androidx.annotation.RequiresApi
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.doOnLayout
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.VoiceControllerApi
import io.github.yhzion.velody.voice.VoiceEndpoint
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.selects.select
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.io.ByteArrayInputStream
import java.io.File

private const val TAG = "Stage"
/** The page draws no more frames than this either (pace.js). */
private const val PAGE_FRAME_RATE = 60f
private const val DEFAULT_INK = 0xFFF3F5FFL

/** How long a page may take from its first byte to its first frame before another is tried. */
private const val ARRIVAL_LIMIT_MS = 30_000L

/** A page that lived this long did not die of its own beginning. */
private const val STEADY_MS = 30_000L

private enum class End { RENEWED, STEADY, EARLY }

/** The generated screen as the native side sees it. */
@Stable
class StageState {
    internal var page by mutableStateOf<StagePage?>(null)
        private set

    /** The page has drawn its first frame and is alive. */
    var ready by mutableStateOf(false)
        private set

    /** What the page says reads well on its sky. */
    var ink by mutableLongStateOf(DEFAULT_INK)
        private set

    /** Offers the back gesture to the page; [unused] runs when it had nothing to go back to. */
    fun back(unused: () -> Unit) {
        page?.view?.evaluateJavascript("window.velody.back()") { if (it != "true") unused() }
    }

    /** Keeps a page on screen for as long as this runs, replacing every page that is lost. */
    internal suspend fun live(
        context: Context,
        address: StageAddress,
        visible: Flow<Boolean>,
        controller: VoiceControllerApi,
    ) {
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) return
        withFrameNanos { } // the orb is on screen before the web engine's start holds the main thread
        var failures = 0
        while (true) {
            visible.first { it }
            val end = show(context, address, visible, controller)
            if (end != End.EARLY) failures = 0
            if (end == End.RENEWED) continue
            // The gateway link coming back means the workstation is back: no need to wait any longer.
            // And while it is away there is nothing to fetch a page from.
            val online = controller.ui.map { it.connection == Connection.ONLINE }.distinctUntilChanged()
            withTimeoutOrNull(VoiceEndpoint.backoffMs(failures++)) { online.drop(1).first { it } }
            online.first { it }
        }
    }

    /** One page, from its request to its end. */
    private suspend fun show(
        context: Context,
        address: StageAddress,
        visible: Flow<Boolean>,
        controller: VoiceControllerApi,
    ): End = coroutineScope {
        val feed = StageFeed()
        val arrived = CompletableDeferred<Boolean>()
        var telling: Job? = null
        lateinit var current: StagePage
        current = StagePage(context, address) { message ->
            when (message) {
                PageMessage.Ready -> {
                    telling?.cancel()
                    feed.restart(controller.ui.value)
                    telling = launch {
                        launch { warmth(context).collect { current.tell(heatScript(it)) } }
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) launch { hurry(context) }
                        feed.follow(controller.ui, visible, current::tell)
                    }
                    ready = true
                    arrived.complete(true)
                }

                PageMessage.Tap -> controller.onOrbTap()
                PageMessage.Hold -> controller.onOrbLongPress()
                is PageMessage.Say -> controller.say(message.text)
                is PageMessage.Music -> controller.music(message.action)
                is PageMessage.Video -> controller.video(message.playing)
                is PageMessage.Answer -> controller.answer(message.id, message.answer)
                is PageMessage.Ink -> ink = message.color
            }
        }
        val watching = launch { visible.collect { if (it) current.view.onResume() else current.view.onPause() } }
        page = current
        try {
            val came = withTimeoutOrNull(ARRIVAL_LIMIT_MS) {
                select {
                    arrived.onAwait { it }
                    current.lost.onAwait { false }
                }
            } ?: false
            if (!came) return@coroutineScope End.EARLY
            val since = SystemClock.elapsedRealtime()
            when {
                current.lost.await() -> End.RENEWED
                SystemClock.elapsedRealtime() - since > STEADY_MS -> End.STEADY
                else -> End.EARLY
            }
        } finally {
            telling?.cancel()
            watching.cancel()
            ready = false
            page = null
            ink = DEFAULT_INK
            controller.video(false)
            current.close()
        }
    }
}

/** How warm the phone says it is: at once, and whenever that changes. The page then asks less of it. */
private fun warmth(context: Context): Flow<Int> = callbackFlow {
    val power = context.getSystemService(PowerManager::class.java)
    val listener = PowerManager.OnThermalStatusChangedListener { trySend(it) }
    power.addThermalStatusListener(listener)
    awaitClose { power.removeThermalStatusListener(listener) }
}.conflate()

/** How long the app's drawing may take in a frame, most of which is waiting for the web engine's thread. */
private const val DRAWING_NS = 8_000_000L

/** The web engine paints on a thread of its own in this process, and every frame of the app waits for it. Left to itself the phone keeps it on
 *  slow cores until a frame is late already; told how long the frames take, it can choose a faster one in time. */
@RequiresApi(Build.VERSION_CODES.S)
private suspend fun hurry(context: Context) {
    val window = (context as? Activity)?.window ?: return
    val hints = context.getSystemService(PerformanceHintManager::class.java) ?: return
    val painter = withContext(Dispatchers.IO) {
        File("/proc/self/task").listFiles().orEmpty().firstOrNull { task -> runCatching { File(task, "comm").readText() }.getOrDefault("").startsWith("Chrome_InProcGp") }
    }?.name?.toInt() ?: return
    val session = hints.createHintSession(intArrayOf(painter), DRAWING_NS) ?: return // not every phone has them
    val thread = HandlerThread("hurry").apply { start() }
    val listener = Window.OnFrameMetricsAvailableListener { _, frame, _ ->
        frame.getMetric(FrameMetrics.COMMAND_ISSUE_DURATION).takeIf { it > 0 }?.let(session::reportActualWorkDuration)
    }
    window.addOnFrameMetricsAvailableListener(listener, Handler(thread.looper))
    try {
        awaitCancellation()
    } finally {
        window.removeOnFrameMetricsAvailableListener(listener)
        thread.quitSafely()
        thread.join() // nothing is reported to a session that is closed
        session.close()
    }
}

/** The full-screen page. It fills everything; whatever native lies above it lets touches through. */
@Composable
fun StageView(
    controller: VoiceControllerApi,
    address: StageAddress,
    stage: StageState,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(address) {
        val visible = lifecycle.currentStateFlow.map { it.isAtLeast(Lifecycle.State.STARTED) }.distinctUntilChanged()
        stage.live(context, address, visible, controller)
    }
    stage.page?.let { page -> key(page) { AndroidView({ page.view }, modifier) } }
}

/** One web page and the walls around it. When it is lost it is thrown away, never repaired. */
@SuppressLint("SetJavaScriptEnabled")
internal class StagePage(
    context: Context,
    private val address: StageAddress,
    private val onMessage: (PageMessage) -> Unit,
) {
    /** Completes when the page is over: true if it made room for its successor, false if it could not be fetched or its renderer is gone. */
    val lost = CompletableDeferred<Boolean>()

    val view = object : WebView(context) {
        /** The web engine asks for the highest rate of the screen; what moves by itself in the page would then be drawn 120
         *  times a second, which nobody sees and which makes the phone hot. */
        @RequiresApi(Build.VERSION_CODES.VANILLA_ICE_CREAM)
        override fun setRequestedFrameRate(frameRate: Float) = super.setRequestedFrameRate(PAGE_FRAME_RATE)
    }.apply {
        layoutParams = ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT)
        setBackgroundColor(Color.TRANSPARENT)
        setLayerType(View.LAYER_TYPE_HARDWARE, null)
        overScrollMode = View.OVER_SCROLL_NEVER
        isVerticalScrollBarEnabled = false
        isHorizontalScrollBarEnabled = false
        // A long press belongs to the page; the web engine would answer it with text selection.
        setOnLongClickListener { true }
        isHapticFeedbackEnabled = false
        settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            mediaPlaybackRequiresUserGesture = false
            allowFileAccess = false
            allowContentAccess = false
            textZoom = 100 // the page fits its own type to the screen
        }
        webViewClient = Walls()
        webChromeClient = object : WebChromeClient() {
            // Instead of the engine's grey play sign while a film has no picture yet.
            override fun getDefaultVideoPoster(): Bitmap = Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888)

            /** Left to itself the web engine writes the whole address, token and all, into the system log. */
            override fun onConsoleMessage(message: ConsoleMessage): Boolean {
                if (message.messageLevel() >= ConsoleMessage.MessageLevel.WARNING) {
                    Log.w(TAG, address.redact("${message.message()} at ${message.sourceId()} line ${message.lineNumber()}"))
                }
                return true
            }
        }
        webViewRenderProcessClient = object : WebViewRenderProcessClient() {
            /** Touched and silent for five seconds: a frozen page is worse than a new one. */
            override fun onRenderProcessUnresponsive(view: WebView, renderer: WebViewRenderProcess?) {
                Log.w(TAG, "page frozen")
                renderer?.terminate()
            }

            override fun onRenderProcessResponsive(view: WebView, renderer: WebViewRenderProcess?) = Unit
        }
        WebViewCompat.addWebMessageListener(
            this, "velodyNative", setOf(address.origin),
        ) { _, message, _, isMainFrame, _ ->
            if (isMainFrame) message.data?.let(PageMessage::parse)?.let(onMessage)
        }
        doOnLayout { loadUrl(address.url) } // with its real size from the first line of its script on
    }

    fun tell(script: String) = view.evaluateJavascript(script, null)

    fun close() {
        (view.parent as? ViewGroup)?.removeView(view)
        view.destroy()
    }

    private inner class Walls : WebViewClient() {
        private var begun = false

        /** The page is one document for all its life: a second one in its place knows nothing of the app. */
        override fun onPageStarted(view: WebView, url: String, favicon: Bitmap?) {
            if (begun) lose("it left") else begun = true
        }

        /** A link the boss touched opens outside. */
        override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
            val url = request.url
            if (!request.isForMainFrame) return false
            if (!request.hasGesture()) {
                if (request.isRedirect) lose("something else answers for the server") // the sign-in page of a public network
                else if (address.isPage(url.toString()) && lost.complete(true)) Log.i(TAG, "page renews itself")
                return true
            }
            if (!address.owns(url.toString()) && (url.scheme == "https" || url.scheme == "http")) {
                try {
                    view.context.startActivity(Intent(Intent.ACTION_VIEW, url).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                } catch (e: ActivityNotFoundException) {
                    Log.w(TAG, "nothing opens links here", e)
                }
            }
            return true
        }

        /** Called off the main thread. */
        override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
            val url = request.url.toString()
            val headers = request.requestHeaders
            val framed = !request.isForMainFrame && headers["Accept"].orEmpty().startsWith("text/html")
            if (address.mayLoad(url) && (!framed || address.mayFrame(url, headers["Referer"]))) return null
            Log.w(TAG, "refused ${request.url.host}")
            val nothing = ByteArrayInputStream(ByteArray(0))
            return WebResourceResponse("text/plain", "utf-8", 403, "Forbidden", null, nothing)
        }

        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
            if (request.isForMainFrame) lose("${error.description}")
        }

        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, response: WebResourceResponse) {
            if (request.isForMainFrame) lose("HTTP ${response.statusCode}")
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            lose(if (detail.didCrash()) "renderer crashed" else "renderer was stopped")
            return true
        }

        private fun lose(reason: String) {
            Log.w(TAG, "page lost: $reason")
            lost.complete(false)
        }
    }
}
