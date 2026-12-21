package io.github.yhzion.velody.voice

import android.util.Log

import okhttp3.HttpUrl.Companion.toHttpUrl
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

object VoiceEndpoint {
    fun buildUrl(host: String, token: String): String {
        val parsed = parseBase(host)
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

    fun httpBase(host: String): String {
        val parsed = parseBase(host)
        return parsed.newBuilder().encodedPath("/").query(null).fragment(null).build().toString().trimEnd('/')
    }

    fun backoffMs(attempt: Int): Long = when (attempt) {
        0 -> 1_000L
        1 -> 2_000L
        2 -> 5_000L
        else -> 10_000L
    }

    private fun parseBase(host: String): okhttp3.HttpUrl {
        val raw = host.trim().trimEnd('/')
        val secure = raw.startsWith("wss://") || raw.startsWith("https://")
        val stripped = raw
            .removePrefix("wss://")
            .removePrefix("ws://")
            .removePrefix("https://")
            .removePrefix("http://")
        val withScheme = when {
            stripped.isEmpty() -> "http://127.0.0.1"
            secure -> "https://$stripped"
            else -> "http://$stripped"
        }
        val parsed = withScheme.toHttpUrl()
        val port = if (parsed.port == okhttp3.HttpUrl.defaultPort(parsed.scheme)) WireCodec.SERVER_PORT else parsed.port
        return parsed.newBuilder().port(port).build()
    }
}

/**
 * OkHttp WebSocket to the voice gateway. Owns reconnect with backoff 1 -> 2 -> 5 -> 10 s while
 * the app wants a connection. All callbacks run on background threads.
 */
class VoiceSocket(
    private val onEvent: (ServerEvent) -> Unit,
    private val onAudio: (ByteArray) -> Unit,
    private val onOpen: () -> Unit,
    private val onConnection: (Connection) -> Unit,
    private val onFailure: (String?) -> Unit,
    private val client: OkHttpClient = defaultClient(),
) {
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

    val isOnline: Boolean
        get() = synchronized(lock) { webSocket != null && wanted }

    fun connect(host: String, token: String) {
        val target = VoiceEndpoint.buildUrl(host, token)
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

    fun disconnect() {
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

    fun sendText(text: String): Boolean {
        val ws = synchronized(lock) { webSocket }
        return ws?.send(text) ?: false
    }

    fun sendBinary(bytes: ByteArray): Boolean {
        val ws = synchronized(lock) { webSocket } ?: return false
        return ws.send(bytes.toByteString())
    }

    private fun openNow() {
        val target: String
        val gen: Long
        synchronized(lock) {
            if (!wanted) return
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
                if (!isCurrent(gen)) return
                WireCodec.decodeServerEvent(text)?.let { onEvent(it) }
            }

            override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                if (!isCurrent(gen)) return
                onAudio(bytes.toByteArray())
            }

            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                Log.i(TAG, "socket closing from server: $code $reason")
                webSocket.close(1000, null)
            }

            override fun onClosed(webSocket: WebSocket, code: Int, reason: String) {
                handleLost(gen, "closed ($code)")
            }

            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                Log.i(TAG, "socket failed: ${t.javaClass.simpleName}: ${t.message} http=${response?.code}")
                handleLost(gen, t.message ?: t.javaClass.simpleName)
            }
        })
    }

    private fun isCurrent(gen: Long): Boolean = synchronized(lock) { wanted && generation == gen }

    private fun handleLost(gen: Long, message: String?) {
        synchronized(lock) {
            if (!wanted || generation != gen) return
            webSocket = null
            val delayMs = VoiceEndpoint.backoffMs(attempt)
            attempt++
            reconnectFuture?.cancel(false)
            reconnectFuture = scheduler.schedule(
                { openNow() },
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
            .readTimeout(0, TimeUnit.MILLISECONDS)
            .retryOnConnectionFailure(false)
            .build()
    }
}
