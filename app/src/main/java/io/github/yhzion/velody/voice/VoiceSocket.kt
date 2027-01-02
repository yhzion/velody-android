package io.github.yhzion.velody.voice

import android.util.Log

import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

const val INVALID_ADDRESS_MESSAGE = "Invalid server address"

object VoiceEndpoint {
    fun buildUrl(host: String, token: String): String? {
        val parsed = parseBase(host) ?: return null
        val http = parsed.newBuilder()
            .encodedPath(WireCodec.VOICE_PATH)
            .query(null)
            .fragment(null)
            .addQueryParameter("token", token)
            .build()
            .toString()
        return when {
            http.startsWith("https://") -> "wss://" + http.removePrefix("https://")
            http.startsWith("http://") -> "ws://" + http.removePrefix("http://")
            else -> http
        }
    }

    fun httpBase(host: String): String? {
        val parsed = parseBase(host) ?: return null
        return parsed.newBuilder().encodedPath("/").query(null).fragment(null).build().toString().trimEnd('/')
    }

    fun backoffMs(attempt: Int): Long = when (attempt) {
        0 -> 1_000L
        1 -> 2_000L
        2 -> 5_000L
        else -> 10_000L
    }

    /** The stage server stands beside the gateway: same machine, its own port. */
    fun stageBase(host: String): HttpUrl? = parseBase(host)?.let {
        HttpUrl.Builder().scheme(it.scheme).host(it.host).port(WireCodec.STAGE_PORT).build()
    }

    private fun parseBase(host: String): HttpUrl? {
        val raw = host.trim().trimEnd('/')
        val secure = raw.startsWith("wss://") || raw.startsWith("https://")
        val stripped = raw
            .removePrefix("wss://")
            .removePrefix("ws://")
            .removePrefix("https://")
            .removePrefix("http://")
        if (stripped.endsWith(":")) return null
        val withScheme = when {
            stripped.isEmpty() -> "http://127.0.0.1"
            secure -> "https://$stripped"
            else -> "http://$stripped"
        }
        val parsed = withScheme.toHttpUrlOrNull() ?: return null
        val port = if (hasExplicitPort(stripped)) parsed.port else WireCodec.SERVER_PORT
        return parsed.newBuilder().port(port).build()
    }

    private fun hasExplicitPort(stripped: String): Boolean {
        val v6End = if (stripped.startsWith("[")) stripped.indexOf(']') else -1
        val colon = stripped.lastIndexOf(':')
        return colon >= 0 && colon > v6End
    }
}

/** What the gateway link tells its owner; a test link answers the same calls. */
class VoiceLinkHooks(
    val onEvent: (Long, ServerEvent) -> Unit,
    val onAudio: (ByteArray) -> Unit,
    val onOpen: () -> Unit,
    val onConnection: (Connection) -> Unit,
    val onFailure: (String?) -> Unit,
)

/** The gateway link as the controller uses it. */
interface VoiceLink {
    val isOnline: Boolean
    /** A new generation for each gateway link. Zero is never a live conversation. */
    val origin: Long get() = if (isOnline) 1L else 0L

    fun sendFor(origin: Long, text: String): Boolean = origin != 0L && origin == this.origin && sendText(text)
    fun sendBinaryFor(origin: Long, bytes: ByteArray): Boolean = origin != 0L && origin == this.origin && sendBinary(bytes)

    /** A missing private-speech end must never time out into a live cast on the same link. */
    fun revoke(origin: Long) {
        if (origin == this.origin) disconnect()
    }

    fun connect(host: String, token: String)
    fun disconnect()

    fun sendText(text: String): Boolean

    fun sendBinary(bytes: ByteArray): Boolean
}

/**
 * OkHttp WebSocket to the voice gateway. Owns reconnect with backoff 1 -> 2 -> 5 -> 10 s while
 * the app wants a connection. All callbacks run on background threads.
 */
class VoiceSocket(
    private val onEvent: (Long, ServerEvent) -> Unit,
    private val onAudio: (ByteArray) -> Unit,
    private val onOpen: () -> Unit,
    private val onConnection: (Connection) -> Unit,
    private val onFailure: (String?) -> Unit,
    private val client: WebSocket.Factory = defaultClient(),
) : VoiceLink {

    private val lock = Any()
    private val scheduler = Executors.newSingleThreadScheduledExecutor { r ->
        Thread(r, "velody-ws-scheduler").apply { isDaemon = true }
    }
    private var wanted = false
    private var url = ""
    private var webSocket: WebSocket? = null
    private var attempt = 0
    private var generation = 0L
    private var reconnectFuture: ScheduledFuture<*>? = null

    override val isOnline: Boolean
        get() = synchronized(lock) { webSocket != null && wanted }

    override val origin: Long
        get() = synchronized(lock) { if (wanted && webSocket != null) generation else 0L }

    /** A reconnect cannot slip between checking the owner and queueing its state. */
    override fun sendFor(origin: Long, text: String): Boolean = send(origin, text = text)

    override fun sendBinaryFor(origin: Long, bytes: ByteArray): Boolean =
        send(origin, bytes = bytes.toByteString())

    override fun revoke(origin: Long) {
        val stale = synchronized(lock) { webSocket?.takeIf { wanted && generation == origin } } ?: return
        handleLost(origin, null)
        stale.cancel()
    }

    override fun connect(host: String, token: String) {
        val target = VoiceEndpoint.buildUrl(host, token)
        if (target == null) {
            synchronized(lock) {
                wanted = false
                url = ""
                attempt = 0
                generation++
                reconnectFuture?.cancel(false)
                reconnectFuture = null
                webSocket?.cancel()
                webSocket = null
            }
            onConnection(Connection.OFFLINE)
            onFailure(INVALID_ADDRESS_MESSAGE)
            return
        }
        synchronized(lock) {
            if (wanted && target == url && (webSocket != null || reconnectFuture != null)) return
            wanted = true
            url = target
            attempt = 0
            generation++
            reconnectFuture?.cancel(false)
            reconnectFuture = null
            webSocket?.cancel()
            webSocket = null
        }
        openNow()
    }

    override fun disconnect() {
        synchronized(lock) {
            wanted = false
            generation++
            reconnectFuture?.cancel(false)
            reconnectFuture = null
            webSocket?.close(1000, "bye")
            webSocket = null
        }
        onConnection(Connection.OFFLINE)
    }

    override fun sendText(text: String): Boolean = send(null, text = text)

    override fun sendBinary(bytes: ByteArray): Boolean = send(null, bytes = bytes.toByteString())

    private fun send(origin: Long?, text: String? = null, bytes: ByteString? = null): Boolean {
        var lost: Pair<Long, WebSocket>? = null
        val sent = synchronized(lock) {
            if (origin != null && (!wanted || generation != origin)) return false
            val ws = webSocket ?: return false
            val ok = if (text != null) ws.send(text) else ws.send(bytes!!)
            if (!ok) lost = generation to ws
            ok
        }
        lost?.let { (gen, ws) ->
            handleLost(gen, "send failed")
            ws.cancel()
        }
        return sent
    }

    private fun openNow(retrying: Long? = null) {
        val target: String
        val gen: Long
        synchronized(lock) {
            if (!wanted || (retrying != null && generation != retrying)) return
            generation++
            gen = generation
            target = url
            webSocket = null
        }
        onConnection(Connection.CONNECTING)
        val request = Request.Builder().url(target).build()
        client.newWebSocket(request, object : WebSocketListener() {
            override fun onOpen(webSocket: WebSocket, response: Response) {
                val accepted = synchronized(lock) {
                    if (!wanted || generation != gen) false
                    else {
                        this@VoiceSocket.webSocket = webSocket
                        attempt = 0
                        true
                    }
                }
                if (!accepted) {
                    webSocket.close(1000, null)
                    return
                }
                Log.i(TAG, "socket open attempt=$attempt")
                onConnection(Connection.ONLINE)
                onOpen()
            }

            override fun onMessage(webSocket: WebSocket, text: String) {
                if (!isCurrent(gen, webSocket)) return
                WireCodec.decodeServerEvent(text, gen)?.let { onEvent(gen, it) }
            }

            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                // Queueing PCM and invalidating the generation are ordered. No late block can
                // arrive after the old link's private playback has drained.
                synchronized(lock) {
                    if (wanted && generation == gen && this@VoiceSocket.webSocket === webSocket) onAudio(bytes.toByteArray())
                }
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                handleLost(gen, "closed ($code)")
                webSocket.close(1000, null)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                handleLost(gen, "closed ($code)")
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                Log.i(TAG, "socket failed: ${t.javaClass.simpleName} http=${response?.code}")
                handleLost(gen, t.javaClass.simpleName)
            }
        })
    }

    private fun isCurrent(gen: Long, source: WebSocket): Boolean = synchronized(lock) {
        wanted && generation == gen && webSocket === source
    }

    private fun handleLost(gen: Long, message: String?) {
        synchronized(lock) {
            if (!wanted || generation != gen) return
            generation++ // closing, closed and failure can all describe the same loss
            webSocket = null
            val delayMs = VoiceEndpoint.backoffMs(attempt)
            attempt++
            reconnectFuture?.cancel(false)
            val retrying = generation
            reconnectFuture = scheduler.schedule(
                { openNow(retrying) },
                delayMs,
                TimeUnit.MILLISECONDS,
            )
        }
        onConnection(Connection.OFFLINE)
        onFailure(message)
    }

    companion object {
        private const val TAG = "VoiceSocket"

        fun defaultClient(): OkHttpClient = OkHttpClient.Builder()
            .pingInterval(20, TimeUnit.SECONDS)
            .connectTimeout(5, TimeUnit.SECONDS)
            .readTimeout(40, TimeUnit.SECONDS)
            .retryOnConnectionFailure(false)
            .build()
    }
}
