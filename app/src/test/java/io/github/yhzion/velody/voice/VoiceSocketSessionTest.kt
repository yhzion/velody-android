package io.github.yhzion.velody.voice

import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.IOException
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class VoiceSocketSessionTest : WebSocket.Factory {
    // Deliberately keep accepting writes and emitting callbacks even after cancellation.
    private class Peer(private val request: Request, val listener: WebSocketListener) : WebSocket {
        val sent = mutableListOf<Any>()
        var cancelled = false
        var closed = false
        var acceptText = true
        override fun request() = request
        override fun queueSize() = 0L
        override fun send(text: String) = acceptText && sent.add(text)
        override fun send(bytes: ByteString) = sent.add(bytes)
        override fun cancel() { cancelled = true }
        override fun close(code: Int, reason: String?): Boolean { closed = true; return true }

        fun open() = listener.onOpen(this, Response.Builder().request(request).protocol(Protocol.HTTP_1_1)
            .code(101).message("Switching").build())
        fun fail() = listener.onFailure(this, IOException("lost"), null)
        fun receive() {
            listener.onMessage(this, """{"type":"user_text","text":"heard"}""")
            listener.onMessage(this, byteArrayOf(7).toByteString())
        }
    }

    private class Retry(val delay: Long, val fire: () -> Unit) {
        var cancelled = false
        fun cancel() { cancelled = true }
    }

    private val peers = mutableListOf<Peer>()
    private val retries = mutableListOf<Retry>()
    private val seen = mutableListOf<Any?>()
    private val hello = WireCodec.hello("phone", "1", Mode.IDLE, null)
    private val mic = byteArrayOf(4)
    private lateinit var link: VoiceSocket
    private var online: () -> Unit = {}
    private var dialing: () -> Unit = {}

    override fun newWebSocket(request: Request, listener: WebSocketListener): WebSocket =
        Peer(request, listener).also { peers.add(it); dialing() }

    @Before
    fun setUp() {
        val hooks = VoiceLinkHooks(
            onEvent = { seen.add(it) },
            onAudio = { seen.add(it.single()) },
            onOpen = { assertFalse(link.sendBinary(mic)); link.sendText(hello) },
            onConnection = {
                seen.add(it)
                if (it == Connection.ONLINE) {
                    assertFalse(link.sendBinary(mic))
                    online()
                }
            },
            onFailure = { seen.add(it) },
        )
        link = VoiceSocket(hooks, this) { delay, fire -> Retry(delay, fire).also { retries.add(it) }::cancel }
        link.connect("gateway.example", "t")
    }

    @Test
    fun lossFencesBothDirectionsThroughoutBackoffAndAfterRedial() {
        val first = peers.single()
        assertFalse(link.sendText("early"))
        first.open()
        assertTrue(link.sendBinary(mic))
        first.receive()
        first.fail()
        assertFalse(link.isOnline)
        assertFalse(link.sendText("stale"))
        assertFalse(link.sendBinary(mic))
        first.receive()
        first.open()
        first.fail()
        first.listener.onClosed(first, 1001, "gone")
        assertEquals(listOf(Connection.CONNECTING, Connection.ONLINE, ServerEvent.UserText("heard", null), 7.toByte(),
            Connection.OFFLINE, "lost"), seen)
        assertEquals(1_000L, retries.single().delay)
        seen.clear()
        retries.single().fire()
        val second = peers.last()
        second.open()
        first.receive()
        first.fail()
        assertEquals(listOf(Connection.CONNECTING, Connection.ONLINE), seen)
        assertTrue(link.sendBinary(mic))
        assertEquals(listOf(hello, mic.toByteString()), first.sent)
        assertEquals(listOf(hello, mic.toByteString()), second.sent)
    }

    @Test
    fun aCancelledTimerCannotReopenOverANewSessionEvenAtTheSameAddress() {
        for (delay in listOf(1_000L, 2_000L, 5_000L, 10_000L, 10_000L)) {
            peers.last().fail()
            assertEquals(delay, retries.last().delay)
            retries.last().fire()
        }
        val open = peers.last()
        open.open()
        open.listener.onClosing(open, 1001, "gone")
        assertTrue(open.closed)
        val stale = retries.last()
        assertEquals(1_000L, stale.delay)
        link.disconnect()
        assertTrue(stale.cancelled)
        link.connect("gateway.example", "t")
        val fresh = peers.last()
        fresh.open()
        seen.clear()
        stale.fire() // already taken off the queue when cancelled
        assertTrue(seen.isEmpty())
        assertTrue(link.sendText("current"))
        assertEquals(listOf(hello, "current"), fresh.sent)
        assertFalse(fresh.cancelled)
    }

    @Test
    fun disconnectRevokesBothPendingAndNotYetReturnedHandshakes() {
        link.connect("gateway.example", "t")
        val pending = peers.single()
        link.disconnect()
        assertTrue(pending.cancelled)
        dialing = link::disconnect
        link.connect("gateway.example", "t")
        val late = peers.last()
        assertTrue(late.cancelled)
        seen.clear()
        for (peer in listOf(pending, late)) {
            peer.open()
            peer.receive()
            peer.fail()
            assertTrue(peer.sent.isEmpty())
        }
        assertTrue(seen.isEmpty())
        assertTrue(retries.isEmpty())
    }

    @Test
    fun writerLossCanRevokeHelloWithoutWaitingForTheOnlineHook() {
        val peer = peers.single()
        online = {
            val loss = FutureTask<Unit> { peer.fail() }
            Thread(loss).start()
            loss.get(5, TimeUnit.SECONDS)
        }
        peer.open()
        assertTrue(peer.sent.isEmpty())
        assertFalse(link.isOnline)
        assertEquals(listOf(Connection.CONNECTING, Connection.ONLINE, Connection.OFFLINE, "lost"), seen)
    }

    @Test
    fun aLaterControlMessageCannotSubstituteForARejectedHello() {
        val peer = peers.single()
        peer.acceptText = false
        peer.open()
        peer.acceptText = true
        link.sendText("control")
        assertFalse(link.sendBinary(mic))
        assertEquals(listOf("control"), peer.sent)
    }
}
