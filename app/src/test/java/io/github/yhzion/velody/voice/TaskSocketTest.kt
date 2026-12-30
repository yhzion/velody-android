package io.github.yhzion.velody.voice

import java.io.IOException
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Drive the real listener and send path, replacing only the network. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class TaskSocketTest {
    private class Peer(private val request: Request, val listener: WebSocketListener) : WebSocket {
        val frames = mutableListOf<String>()
        override fun request() = request
        override fun queueSize() = 0L
        override fun send(text: String) = frames.add(text)
        override fun send(bytes: ByteString): Boolean = error("No audio expected")
        override fun close(code: Int, reason: String?) = true
        override fun cancel() = Unit
        fun open() = listener.onOpen(this, Response.Builder().request(request).protocol(Protocol.HTTP_1_1)
            .code(101).message("Switching Protocols").build())
    }

    @Test
    fun oldDraftAndOldTerminalAreBothRejectedAfterSwapAndClosuresCountOnce() {
        val drafts = mutableListOf<ServerEvent>()
        val failures = mutableListOf<String?>()
        val connections = mutableListOf<Connection>()
        lateinit var peer: Peer
        val link = VoiceSocket(
            onEvent = { drafts.add(it) }, onAudio = {}, onOpen = {},
            onConnection = { connections.add(it) }, onFailure = { failures.add(it) },
            client = object : WebSocket.Factory {
                override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket =
                    Peer(request, listener).also { peer = it }
            },
        )
        try {
            val draft = """{"type":"android_task","action":"start","id":"turn","text":"확인"}"""
            link.connect("127.0.0.1", "one")
            val first = peer
            first.open()
            first.listener.onMessage(first, draft)
            val old = (drafts.single() as ServerEvent.AndroidTask).origin
            assertTrue(link.sendFor(old, WireCodec.androidTaskState("turn", "active")))
            link.connect("127.0.0.1", "two")
            peer.open()
            first.listener.onMessage(first, draft)
            first.listener.onFailure(first, IOException("old"), null)
            assertTrue(failures.isEmpty())
            assertFalse(link.sendFor(old, WireCodec.androidTaskState("turn", "verified")))
            assertTrue(peer.frames.isEmpty())
            peer.listener.onMessage(peer, draft)
            assertEquals(2, drafts.size)
            val current = (drafts.last() as ServerEvent.AndroidTask).origin
            val decline = WireCodec.androidTaskState("turn", "declined")
            assertTrue(link.sendFor(current, decline))
            assertEquals(listOf(decline), peer.frames)
            peer.listener.onClosing(peer, 1001, "private")
            peer.listener.onClosed(peer, 1001, "private")
            peer.listener.onFailure(peer, IOException("private"), null)
            assertFalse(link.sendFor(current, decline))
            assertEquals(1, connections.count { it == Connection.OFFLINE })
            assertEquals("closed (1001)", failures.single())
        } finally {
            link.disconnect()
        }
    }
}
