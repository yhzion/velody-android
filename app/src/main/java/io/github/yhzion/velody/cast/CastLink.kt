package io.github.yhzion.velody.cast

import android.os.Handler
import android.os.Looper
import io.github.yhzion.velody.voice.VoiceEndpoint
import okhttp3.*
import java.util.concurrent.TimeUnit

/** State and socket callbacks run on the main looper. Only the two encoder threads send binary packets. */
internal class CastLink(private val url: String, val receive: (CastOrder?) -> Unit) {
    private val main = Handler(Looper.getMainLooper())
    private var failures = 0
    @Volatile private var socket: WebSocket? = null

    fun connect() {
        val listener = object : WebSocketListener() {
            override fun onMessage(webSocket: WebSocket, text: String) {
                val order = CastCodec.parse(text) ?: return
                main.post {
                    if (socket === webSocket) {
                        failures = 0
                        receive(order)
                    }
                }
            }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) = lost(webSocket)
            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) {
                webSocket.close(1000, null)
                lost(webSocket)
            }
        }
        socket = client.newWebSocket(Request.Builder().url(url).build(), listener)
    }

    private fun lost(ws: WebSocket) {
        main.post {
            if (socket === ws) {
                socket = null
                main.postDelayed(::connect, VoiceEndpoint.backoffMs(failures++))
                receive(null)
            }
        }
    }

    val queued get() = socket?.queueSize() ?: 0
    fun tell(text: String) { socket?.send(text) }
    fun send(kind: Kind, at: Long, body: ByteArray) {
        socket?.send(CastCodec.packet(kind, at, body))
    }

    fun close() {
        main.removeCallbacksAndMessages(null)
        val ws = socket
        socket = null
        ws?.close(1000, null)
    }

    private companion object {
        val client = OkHttpClient.Builder()
            .followRedirects(false)
            .pingInterval(2, TimeUnit.SECONDS)
            .build()
    }
}
