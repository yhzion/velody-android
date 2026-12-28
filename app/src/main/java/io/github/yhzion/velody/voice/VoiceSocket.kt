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
import java.util.concurrent.ScheduledThreadPoolExecutor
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
    val onEvent: (ServerEvent) -> Unit,
    val onAudio: (ByteArray) -> Unit,
    val onOpen: () -> Unit,
    val onConnection: (Connection) -> Unit,
    val onFailure: (String?) -> Unit,
)

/** The gateway link as the controller uses it. */
interface VoiceLink {
    val isOnline: Boolean

    fun connect(host: String, token: String)
    fun disconnect()

    fun sendText(text: String): Boolean

    fun sendBinary(bytes: ByteArray): Boolean
}

/** One wanted gateway attempt, including while dialing or waiting out its backoff. */
class VoiceSocket internal constructor(
    private val hooks: VoiceLinkHooks,
    private val client: WebSocket.Factory,
    private val schedule: (Long, () -> Unit) -> () -> Unit,
) : VoiceLink {
    constructor(
        onEvent: (ServerEvent) -> Unit,
        onAudio: (ByteArray) -> Unit,
        onOpen: () -> Unit,
        onConnection: (Connection) -> Unit,
        onFailure: (String?) -> Unit,
        client: OkHttpClient = defaultClient(),
    ) : this(VoiceLinkHooks(onEvent, onAudio, onOpen, onConnection, onFailure), client, ::scheduleRetry)

    private val lock = Any()
    private var current = Attempt(null)
    private var delivering = false
    private val deferred = ArrayDeque<() -> Unit>()

    // A writer failure can race the reader. Revoke immediately, but deliver OFFLINE after any
    // in-flight hook. Never wait for a hook: its owner may hold its own lock and call us back.
    private inline fun deliver(crossinline action: () -> Unit) {
        synchronized(lock) {
            if (delivering) {
                deferred.addLast { action() }
                return
            }
            delivering = true
        }
        try {
            action()
        } finally {
            drain()
        }
    }

    private fun drain() {
        while (true) {
            val next = synchronized(lock) {
                deferred.removeFirstOrNull().also { delivering = it != null }
            } ?: return
            var returned = false
            try {
                next()
                returned = true
            } finally {
                // A throwing hook must not strand the ensuing OkHttp failure behind it.
                if (!returned) drain()
            }
        }
    }

    override val isOnline: Boolean
        get() = synchronized(lock) { current.opened }

    override fun connect(host: String, token: String) {
        val request = VoiceEndpoint.buildUrl(host, token)?.let { Request.Builder().url(it).build() }
        replace(request, graceful = false)
    }

    override fun disconnect() = replace(null, graceful = true)

    private fun replace(request: Request?, graceful: Boolean) {
        val old: Attempt
        val next: Attempt
        synchronized(lock) {
            if (request != null && current.request?.url == request.url) return
            old = current
            next = Attempt(request)
            current = next
        }
        old.cancelRetry?.invoke()
        old.socket?.let { if (graceful && old.opened) it.close(1000, "bye") else it.cancel() }
        if (request != null) next.start() else deliver {
            if (next.active()) hooks.onConnection(Connection.OFFLINE)
            if (!graceful && next.active()) hooks.onFailure(INVALID_ADDRESS_MESSAGE)
        }
    }

    // OkHttp send only enqueues. Keep selection and enqueue atomic with revocation. The owner's
    // onOpen sends hello synchronously; neither another sender nor capture can get ahead of it.
    override fun sendText(text: String): Boolean = synchronized(lock) {
        val attempt = current
        if (!attempt.ready && !attempt.helloQueued) {
            if (attempt.greeting !== Thread.currentThread()) return false
            // Only the first write in onOpen is hello. A later control cannot replace a failed one.
            attempt.greeting = null
            attempt.helloQueued = attempt.socket?.send(text) == true
            return attempt.helloQueued
        }
        attempt.socket?.send(text) == true
    }

    override fun sendBinary(bytes: ByteArray): Boolean = synchronized(lock) {
        current.ready && current.helloQueued && current.socket?.send(bytes.toByteString()) == true
    }

    private inner class Attempt(val request: Request?, val failures: Int = 0) : WebSocketListener() {
        var cancelRetry: (() -> Unit)? = null
        var socket: WebSocket? = null // includes a pending HTTP upgrade, not yet writable
        var opened = false
        var greeting: Thread? = null
        var helloQueued = false
        var ready = false

        fun active() = synchronized(lock) { current === this }

        fun start() = deliver {
            val target = request ?: return@deliver
            synchronized(lock) {
                if (current !== this || socket != null) return@deliver
                cancelRetry = null
            }
            hooks.onConnection(Connection.CONNECTING)
            if (!active()) return@deliver
            val pending = client.newWebSocket(target, this)
            synchronized(lock) {
                if (current === this) {
                    socket = pending
                    return@deliver
                }
            }
            pending.cancel() // disconnected while the factory was returning the handshake
        }

        override fun onOpen(webSocket: WebSocket, response: Response) = deliver {
            val accepted = synchronized(lock) {
                if (current !== this || socket !== webSocket) false else {
                    if (opened) return@deliver
                    opened = true
                    true
                }
            }
            if (!accepted) {
                webSocket.cancel()
                return@deliver
            }
            Log.i(TAG, "socket open")
            if (!active()) return@deliver
            hooks.onConnection(Connection.ONLINE)
            synchronized(lock) {
                if (current !== this) return@deliver
                greeting = Thread.currentThread()
            }
            try {
                hooks.onOpen()
            } finally {
                synchronized(lock) {
                    greeting = null
                    ready = true
                }
            }
        }

        private fun accepts(ws: WebSocket) = synchronized(lock) { current === this && opened && socket === ws }

        override fun onMessage(webSocket: WebSocket, text: String) = deliver {
            if (!accepts(webSocket)) return@deliver
            val event = WireCodec.decodeServerEvent(text) ?: return@deliver
            if (active()) hooks.onEvent(event)
        }

        override fun onMessage(webSocket: WebSocket, bytes: ByteString) = deliver {
            if (!accepts(webSocket)) return@deliver
            val audio = bytes.toByteArray()
            if (active()) hooks.onAudio(audio)
        }

        override fun onClosing(webSocket: WebSocket, code: Int, reason: String) = lost("closed ($code)", webSocket)

        override fun onClosed(webSocket: WebSocket, code: Int, reason: String) = lost("closed ($code)")

        override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) =
            lost(t.message ?: t.javaClass.simpleName)

        private fun lost(message: String, closing: WebSocket? = null) {
            val retry: Attempt
            val delay: Long
            synchronized(lock) {
                if (current !== this) return
                val count = if (opened) 0 else failures
                delay = VoiceEndpoint.backoffMs(count)
                retry = Attempt(request, count + 1)
                current = retry // retire this listener for the entire backoff, not just after redial
            }
            closing?.close(1000, null)
            Log.i(TAG, "socket lost; reconnect in ${delay}ms")
            deliver {
                synchronized(lock) {
                    if (current !== retry) return@deliver
                    retry.cancelRetry = schedule(delay, retry::start)
                }
                hooks.onConnection(Connection.OFFLINE)
                if (retry.active()) hooks.onFailure(message)
            }
        }
    }

    companion object {
        private const val TAG = "VoiceSocket"
        private val scheduler = ScheduledThreadPoolExecutor(1) { r ->
            Thread(r, "velody-ws-scheduler").apply { isDaemon = true }
        }.apply { removeOnCancelPolicy = true }

        private fun scheduleRetry(delay: Long, action: () -> Unit): () -> Unit {
            val future = scheduler.schedule(Runnable { action() }, delay, TimeUnit.MILLISECONDS)
            return { future.cancel(false) }
        }

        fun defaultClient(): OkHttpClient = OkHttpClient.Builder()
            .pingInterval(20, TimeUnit.SECONDS)
            .connectTimeout(5, TimeUnit.SECONDS)
            .readTimeout(40, TimeUnit.SECONDS)
            .retryOnConnectionFailure(false)
            .build()
    }
}
