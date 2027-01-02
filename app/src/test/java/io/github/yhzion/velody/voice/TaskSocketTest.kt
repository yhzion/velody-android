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
        var acceptSend = true
        override fun request() = request
        override fun queueSize() = 0L
        override fun send(text: String) = acceptSend && frames.add(text)
        override fun send(bytes: ByteString): Boolean = error("No audio expected")
        override fun close(code: Int, reason: String?) = true
        override fun cancel() = Unit
        fun open() = listener.onOpen(this, Response.Builder().request(request).protocol(Protocol.HTTP_1_1)
            .code(101).message("Switching Protocols").build())
    }

    @Test
    fun missingEndRevokesOnlyItsOwnSocketAndNoLaterSoundCanBeQueued() {
        var heard = 0
        var losses = 0
        val events = mutableListOf<ServerEvent>()
        lateinit var peer: Peer
        val link = VoiceSocket(
            onEvent = { _, event -> events.add(event) }, onAudio = { heard++ }, onOpen = {},
            onConnection = { if (it == Connection.OFFLINE) losses++ }, onFailure = {},
            client = object : WebSocket.Factory {
                override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket =
                    Peer(request, listener).also { peer = it }
            },
        )
        try {
            link.connect("127.0.0.1", "one")
            peer.open()
            val old = link.origin
            val first = peer
            link.connect("127.0.0.1", "two")
            peer.open()
            link.revoke(old)
            val current = link.origin
            assertTrue(current != 0L)
            val end = """{"type":"android_task_speech_end","id":"turn"}"""
            peer.listener.onMessage(first, end)
            first.listener.onMessage(first, end)
            assertTrue(events.isEmpty())
            peer.listener.onMessage(peer, end)
            assertEquals(current, (events.single() as ServerEvent.TaskSpeechEnd).origin)
            val offer = """{"type":"android_lookup","id":"turn","text":"충전 중이야?"}"""
            first.listener.onMessage(first, offer)
            peer.listener.onMessage(first, offer)
            assertEquals(1, events.size)
            assertFalse(link.sendFor(old, WireCodec.androidLookupDone("turn")))
            assertFalse(link.sendBinaryFor(old, byteArrayOf(1, 2)))
            assertTrue(peer.frames.isEmpty())
            peer.listener.onMessage(peer, offer)
            assertEquals(current, (events.last() as ServerEvent.AndroidLookup).origin)
            val pcm = ByteString.of(1, 2)
            first.listener.onMessage(first, pcm)
            peer.listener.onMessage(first, pcm)
            assertEquals(0, heard)
            peer.listener.onMessage(peer, pcm)
            assertEquals(1, heard)
            link.revoke(current)
            assertEquals(0L, link.origin)
            assertEquals(1, losses)
            peer.listener.onMessage(peer, pcm)
            assertEquals(1, heard)
        } finally {
            link.disconnect()
        }
    }

    @Test
    fun oldDraftAndOldTerminalAreBothRejectedAfterSwapAndClosuresCountOnce() {
        val drafts = mutableListOf<ServerEvent>()
        val failures = mutableListOf<String?>()
        val connections = mutableListOf<Connection>()
        lateinit var peer: Peer
        val link = VoiceSocket(
            onEvent = { _, event -> drafts.add(event) }, onAudio = {}, onOpen = {},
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

    @Test
    fun aFailedSendMarksTheLiveSocketLost() {
        var offline = 0
        val failures = mutableListOf<String?>()
        lateinit var peer: Peer
        val link = VoiceSocket(
            onEvent = { _, _ -> }, onAudio = {}, onOpen = {},
            onConnection = { if (it == Connection.OFFLINE) offline++ }, onFailure = { failures.add(it) },
            client = object : WebSocket.Factory {
                override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket =
                    Peer(request, listener).also { peer = it }
            },
        )
        try {
            link.connect("127.0.0.1", "one")
            peer.open()
            val origin = link.origin
            peer.acceptSend = false
            val frame = WireCodec.phoneToolApproval("id", "nonce", PhoneToolApproval.REVOKED)
            assertFalse(link.sendFor(origin, frame))
            assertFalse(link.isOnline)
            assertEquals(0L, link.origin)
            assertEquals(1, offline)
            assertEquals(listOf<String?>("send failed"), failures)
            assertFalse(link.sendFor(origin, frame))
            assertEquals(1, failures.size)
        } finally {
            link.disconnect()
        }
    }
}
