package io.github.yhzion.velody.tasks

import java.io.ByteArrayOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.net.InetAddress
import java.net.ServerSocket
import java.net.SocketException
import java.net.SocketTimeoutException
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.Signature
import java.security.cert.CertificateFactory
import java.util.Base64
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.security.auth.x500.X500Principal
import kotlin.concurrent.thread
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class RideClientTest {
    private val secret = encoded(ByteArray(32) { it.toByte() })
    private val token = encoded(ByteArray(32) { (it + 64).toByte() })
    private val claim = Exchange("claim") { frame("""{"v":1,"token":"$token"}""") }

    private fun invitation(host: String = "127.0.0.1", port: String = "1024", pin: String = leaf.pin) =
        "vr1:$host:$port:$pin:$secret"

    private fun rejected(call: () -> Unit) {
        val error = assertThrows(IOException::class.java) { call() }
        assertNull(error.message)
        assertNull(error.cause)
        assertTrue(error.suppressed.isEmpty())
    }

    @Test fun onlyTheSelectedNumericRouteAndCanonicalCredentialsAreAccepted() {
        val local = invitation()
        val client = RideClient.parse(local, false)
        assertEquals("127.0.0.1", client.address)
        for (part in listOf(client.address, secret, leaf.pin)) assertFalse(client.toString().contains(part))
        rejected { RideClient.parse(local, true) }
        for (host in listOf("100.64.0.0", "100.127.255.255")) {
            val invite = invitation(host, "65535")
            assertEquals(host, RideClient.parse(invite, true).address)
            rejected { RideClient.parse(invite, false) }
        }
        for (host in listOf("100.63.255.255", "100.128.0.0", "100.65.0.256", "100.064.0.1",
            "100.64.０.1", "100.64.-1.1", "192.168.1.1", "203.0.113.1")) {
            rejected { RideClient.parse(invitation(host), true) }
        }
        for (host in listOf("127.0.0.2", "127.0.00.1", "127.0.0.1.", "localhost", "127.1", "::1", "2130706433")) {
            rejected { RideClient.parse(invitation(host), false) }
        }
        for (port in listOf("1023", "65536", "01024", "+1024", " 1024", "１０２４")) {
            rejected { RideClient.parse(invitation(port = port), false) }
        }
        for (bad in listOf(local.replaceFirst("vr1", "vr2"), "$local:", "$local\n", " $local", "$local=",
            local.dropLast(1) + "B", local.replace(secret, "+" + secret.drop(1)),
            invitation(pin = leaf.pin.dropLast(1) + "B"), invitation(pin = leaf.pin + "="), ":".repeat(100_000))) {
            rejected { RideClient.parse(bad, false) }
        }
    }

    @Test fun differentLeafFailsInsideTheHandshakeBeforeClaimOrStart() {
        // The replacement even has the same public key. The server must not see Finished.
        session(rejectCertificate = true) { client ->
            rejected { client.start("목표") }
            rejected { client.start("목표") }
            rejected { client.status() }
        }
        session(claim, rejectCertificate = true) { client ->
            rejected { client.start("목표") }
            rejected { client.start("다시") }
        }
    }

    @Test fun onlyReviewedTextAndRuntimeCredentialsCrossThePinnedLink() {
        val goal = "  카페 café e\u0301 \"A\" \\ \n\uD840\uDC00".padEnd(1600)
        val note = "  수량 2  "
        val finding = "  결과 \"A\"\n\uD840\uDC00  "
        session(claim,
            Exchange("start") { req ->
                assertEquals(goal, req.get("text"))
                frame(snapshot(req, "approval", 1))
            },
            answer("status", "running", 3, steps = 2),
            Exchange("guide") { req ->
                assertEquals(0, req.get("rev"))
                assertEquals(note, req.get("text"))
                frame(snapshot(req, "guidance", 4, rev = 1, steps = 2))
            },
            answer("status", "running", 5, rev = 1, steps = 2),
            answer("status", "sharing", 6, rev = 1, steps = 3),
            Exchange("status") { req ->
                frame(snapshot(req, "reply", 7, rev = 1, steps = 3).dropLast(1) + ",\"text\":${JSONObject.quote(finding)}}")
            },
        ) { client ->
            rejected { client.status() }
            rejected { client.cancel() }
            for (bad in listOf("", "  \n", "a".repeat(1601), "x\t", "x\r", "x\u0000", "x\u0085", "x\ud800", "\udc00")) {
                rejected { client.start(bad) }
            }
            assertEquals("approval", client.start(goal).state)
            rejected { client.start(goal) }
            rejected { client.guide(0, note) }
            assertEquals(2, client.status().steps)
            rejected { client.guide(1, note) }
            rejected { client.guide(0, "x\r") }
            assertEquals("guidance", client.guide(0, note).state)
            rejected { client.guide(1, note) }
            assertEquals(1, client.status().rev)
            rejected { client.guide(0, note) }
            val review = client.status()
            assertEquals("sharing", review.state)
            assertEquals(1, review.rev)
            assertNull(review.text)
            rejected { client.guide(1, note) }
            val done = client.status()
            assertEquals(finding, done.text)
            assertEquals(7, done.seq)
            assertFalse(done.toString().contains("결과"))
            assertEquals("reply", client.cancel().state)
            assertEquals(finding, client.status().text)
            client.close()
            rejected { client.status() }
        }
    }

    @Test fun immediateRunningTakesOnlyTheDeltaAtTheCurrentRevisionThenRepliesWithoutSharing() {
        val goal = "  확인\n원래 내용  "
        val delta = "  월요일만\n표시  "
        session(claim,
            Exchange("start") { req ->
                assertEquals(goal, req.getString("text"))
                frame(snapshot(req, "running", 1))
            },
            Exchange("guide") { req ->
                assertEquals(0, req.getInt("rev"))
                assertEquals(delta, req.getString("text"))
                frame(snapshot(req, "running", 2, rev = 1))
            },
            Exchange("status") { req ->
                frame(snapshot(req, "reply", 3, rev = 1).dropLast(1) + """, "text":"확인했어요."}""")
            },
        ) { client ->
            assertEquals("running", client.start(goal).state)
            rejected { client.guide(1, delta) }
            assertEquals(1, client.guide(0, delta).rev)
            rejected { client.guide(0, delta) }
            assertEquals("확인했어요.", client.status().text)
        }
    }

    @Test fun everyFreshSocketNeedsItsOwnRouteBeforeConnecting() {
        var routes = 0
        session(claim, bind = { socket, address ->
            assertFalse(socket.isConnected)
            assertEquals("127.0.0.1", address)
            if (++routes == 2) throw IOException("route removed")
        }) { client ->
            rejected { client.start("작업") }
            assertEquals(2, routes)
            rejected { client.start("작업") }
            assertEquals(2, routes)
        }
    }

    @Test fun lostStartAndCancelAcksLeaveOnlyExplicitRecoveryOnTheOriginalTask() {
        session(claim, Exchange("start") { close() }, answer("status", "running", 2),
            Exchange("cancel") { close() }, answer("cancel", "cancelled", 3)) { client ->
            rejected { client.start("기록") }
            rejected { client.start("기록") }
            assertEquals("running", client.status().state)
            rejected { client.guide(0, "변경") }
            rejected { client.cancel() }
            assertEquals("cancelled", client.cancel().state)
        }
    }

    @Test fun reviewCanAdvanceTheSequenceButOnlyFourClarificationsAreAllowed() {
        val clarifications = (0 until 4).map { rev ->
            Exchange("guide") { req ->
                assertEquals(rev, req.get("rev"))
                frame(snapshot(req, "running", seq = 6 + rev * 2, rev = rev + 1))
            }
        }
        session(claim, answer("start", "running", 2), answer("status", "running", 4),
            *clarifications.toTypedArray(), answer("cancel", "cancelled", 13, rev = 4)) { client ->
            client.start("기록")
            assertFalse(client.toString().contains(token))
            assertEquals(4, client.status().seq)
            repeat(4) { rev -> assertEquals(rev + 1, client.guide(rev, "추가 $rev").rev) }
            rejected { client.guide(4, "추가 4") }
            assertEquals("cancelled", client.cancel().state)
        }
    }

    @Test fun lostOrStaleGuideAckCannotAuthorizeReplayOrAnUnsubmittedRevision() {
        for (ack in listOf(Exchange("guide") { close() }, answer("guide", "running", 4),
            answer("guide", "guidance", 3, rev = 1), Exchange("guide") { frame("""{"v":1,"error":"stale"}""") })) {
            session(claim, answer("start", "running", 3), ack,
                answer("status", "running", 4, rev = 2), answer("status", "running", 5, rev = 1),
                answer("status", "running", 6, rev = 0), answer("cancel", "cancelled", 7, rev = 1)) { client ->
                client.start("기록")
                rejected { client.guide(0, "수정") }
                rejected { client.guide(0, "수정") }
                rejected { client.status() }
                assertEquals(1, client.status().rev)
                rejected { client.guide(1, "수정") }
                rejected { client.status() }
                assertEquals("cancelled", client.cancel().state)
            }
        }
    }

    @Test fun wrongTaskAndRegressingOrConflictingProgressNeverReplaceTheSnapshot() {
        session(claim, answer("start", "running", 3, steps = 2),
            Exchange("status") { req ->
                val id = req.getString("id")
                val other = (if (id.first() == '0') "1" else "0") + id.drop(1)
                frame(snapshot(req, "verified", 4, steps = 2).replace(id, other))
            },
            answer("status", "running", 2, steps = 2), answer("status", "running", 3, steps = 3),
            answer("status", "verified", 3, steps = 2), answer("status", "running", 4, steps = 1),
            answer("status", "running", 4, rev = 1, steps = 2), answer("status", "approval", 4, steps = 2),
            answer("status", "running", 3, steps = 2), answer("status", "verified", 4, steps = 3)) { client ->
            client.start("기록")
            repeat(7) { rejected { client.status() } }
            assertEquals(3, client.status().seq)
            assertEquals("verified", client.status().state)
        }
    }

    @Test fun aClaimCannotRedirectAddFieldsReuseTheSecretOrBeRetried() {
        for (bad in listOf("""{"v":1,"token":"$secret"}""", """{"v":1,"token":"${token.dropLast(1)}B"}""",
            """{"v":1,"token":"$token","redirect":"127.0.0.1"}""", """{"v":1,"token":"$token","token":"$token"}""",
            """{"v":1,"error":"denied"}""")) {
            session(Exchange("claim") { frame(bad) }) { client ->
                rejected { client.start("기록") }
                rejected { client.start("기록") }
                rejected { client.status() }
            }
        }
    }

    @Test fun onlyStrictFlatTypedResponsesWithReplyOnlyTextAreAccepted() {
        val invalid = listOf<(String) -> String>(
            { it.replace("\"v\":1", "\"v\":2") }, { it.replace("\"v\":1", "\"v\":1,\"\\u0076\":1") },
            { it.replace("\"v\"", "'v'") }, { "$it{}" }, { "/*secret*/$it" },
            { it.replace("\"seq\":2", "\"seq\":\"2\"") }, { it.replace("\"seq\":2", "\"seq\":2.0") },
            { it.replace("\"seq\":2", "\"seq\":0") }, { it.replace("\"steps\":0", "\"steps\":-1") },
            { it.replace("\"steps\":0", "\"steps\":01") }, { it.replace("\"steps\":0", "\"steps\":2147483648") },
            { it.replace("running", "finished") }, { it.replace("running", "reply") },
            { it.dropLast(1) + """, "text":"$secret"}""" }, { it.dropLast(1) + """, "nested":{}}""" },
            { it.replace("running", "sharing").dropLast(1) + """, "text":"미승인 결과"}""" },
            { it.replace("running", "reply").dropLast(1) + """, "text":"x\ud800"}""" },
            { it.replace("running", "reply").dropLast(1) + """, "text":"x\u0000"}""" },
            { it.replace("running", "reply").dropLast(1) + """, "text":"${"x".repeat(1601)}"}""" },
            { it.dropLast(1) + """, "reason":"press"}""" }, { it.replace("running", "verified").dropLast(1) + """, "reason":"press"}""" },
            { it.replace("running", "blocked").dropLast(1) + """, "reason":"other"}""" },
        )
        val frames = invalid.map { change -> Exchange("status") { req -> frame(change(snapshot(req, "running", 2))) } }
        session(claim, answer("start", "running", 1), *frames.toTypedArray(), answer("status", "running", 2)) { client ->
            client.start("기록")
            repeat(frames.size) { rejected { client.status() } }
            assertEquals(2, client.status().seq)
        }
    }

    @Test fun aButtonLeftToTheOwnerIsReadAsSuch() {
        for (press in listOf(true, false)) {
            val end = Exchange("status") { req -> frame(snapshot(req, "blocked", 2).dropLast(1) + if (press) ""","reason":"press"}""" else "}") }
            session(claim, answer("start", "running", 1), end) { client ->
                client.start("기록")
                val status = client.status()
                assertEquals("blocked", status.state)
                assertEquals(press, status.press)
            }
        }
    }

    @Test fun strictUtf8ByteCountSingleFrameAndExactLimit() {
        fun read(size: Int, body: ByteArray): String {
            val buffer = ByteArrayOutputStream()
            DataOutputStream(buffer).apply { writeInt(size); write(body) }
            return readRideFrame(DataInputStream(buffer.toByteArray().inputStream()))
        }
        val body = "가".padEnd(16_382).toByteArray()
        assertEquals("가".padEnd(16_382), read(16_384, body))
        assertThrows(IOException::class.java) { read(16_385, body + 32.toByte()) }
        assertThrows(IOException::class.java) { read(0, byteArrayOf()) }
        assertThrows(IOException::class.java) { read(-1, byteArrayOf()) }
        assertThrows(IOException::class.java) { read(2, byteArrayOf(65)) }
        assertThrows(IOException::class.java) { read(1, byteArrayOf(65, 66)) }
        assertThrows(IOException::class.java) { read(2, byteArrayOf(0xc0.toByte(), 0x80.toByte())) }
    }

    private class Exchange(val op: String, val send: DataOutputStream.(JSONObject) -> Unit)

    private fun DataOutputStream.frame(json: String) {
        val bytes = json.toByteArray()
        writeInt(bytes.size)
        write(bytes)
        flush()
    }

    private fun snapshot(req: JSONObject, state: String, seq: Int, rev: Int = 0, steps: Int = 0) =
        """{"v":1,"id":"${req.getString("id")}","rev":$rev,"seq":$seq,"steps":$steps,"state":"$state"}"""

    private fun answer(op: String, state: String, seq: Int, rev: Int = 0, steps: Int = 0) =
        Exchange(op) { req -> frame(snapshot(req, state, seq, rev, steps)) }

    // Keep accepting until the client finishes. A forbidden extra attempt must fail the test,
    // not time out against a vanished server and masquerade as the expected local rejection.
    private fun session(vararg script: Exchange, rejectCertificate: Boolean = false, bind: ((java.net.Socket, String) -> Unit)? = null, actions: (RideClient) -> Unit) {
        val local = InetAddress.getByAddress(byteArrayOf(127, 0, 0, 1))
        ServerSocket(0, 1, local).use { listener ->
            val client = RideClient.parse(invitation(port = listener.localPort.toString()), false, bind)
            val peer = FutureTask<Unit> {
                var index = 0
                var id: String? = null
                try {
                    while (true) {
                        val socket = try {
                            listener.accept()
                        } catch (e: SocketException) {
                            if (listener.isClosed) break else throw e
                        }
                        socket.use { tcp ->
                            val bad = rejectCertificate && index == script.size
                            val factory = (if (bad) otherLeaf else leaf).context.socketFactory
                            val tls = factory.createSocket(tcp, "127.0.0.1", tcp.port, true) as SSLSocket
                            tls.use {
                                tls.useClientMode = false
                                tls.enabledProtocols = arrayOf("TLSv1.2")
                                tls.soTimeout = 4_000
                                if (bad) {
                                    val failure = assertThrows(IOException::class.java) { tls.startHandshake() }
                                    assertFalse(failure is SocketTimeoutException)
                                    index++
                                } else {
                                    val expected = script[index++]
                                    val input = DataInputStream(tls.inputStream)
                                    val length = input.readInt()
                                    assertTrue(length in 1..16_384)
                                    val bytes = ByteArray(length)
                                    input.readFully(bytes)
                                    val req = JSONObject(bytes.decodeToString(throwOnInvalidSequence = true))
                                    assertEquals(1, req.get("v"))
                                    assertEquals(expected.op, req.get("op"))
                                    assertEquals(if (expected.op == "claim") secret else token, req.get("key"))
                                    val fields = mutableSetOf("v", "op", "key")
                                    if (expected.op == "start") {
                                        id = req.getString("id")
                                        assertTrue(Regex("[0-9a-f]{32}").matches(req.getString("id")))
                                    }
                                    if (expected.op != "claim") {
                                        fields.add("id")
                                        assertEquals(id, req.get("id"))
                                    }
                                    if (expected.op == "start" || expected.op == "guide") fields.add("text")
                                    if (expected.op == "guide") fields.add("rev")
                                    assertEquals(fields, req.keys().asSequence().toSet())
                                    expected.send(DataOutputStream(tls.outputStream), req)
                                }
                            }
                        }
                    }
                    assertEquals(script.size + (if (rejectCertificate) 1 else 0), index)
                } finally {
                    listener.close()
                }
            }
            thread(isDaemon = true, name = "Ride test peer") { peer.run() }
            try {
                actions(client)
            } finally {
                client.close()
                listener.close()
                peer.get(6, TimeUnit.SECONDS)
            }
        }
    }

    private companion object {
        fun encoded(bytes: ByteArray): String = Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)

        // Ephemeral self-signed test certificates, no system trust store or key files.
        val keys by lazy { KeyPairGenerator.getInstance("EC").apply { initialize(256) }.generateKeyPair() }
        val leaf by lazy { Identity(1) }
        val otherLeaf by lazy { Identity(2) }

        fun der(tag: Int, vararg values: ByteArray): ByteArray {
            val size = values.sumOf { it.size }
            return ByteArrayOutputStream().apply {
                write(tag)
                if (size >= 256) { write(0x82); write(size shr 8) } else if (size >= 128) write(0x81)
                write(size)
                for (bytes in values) write(bytes)
            }.toByteArray()
        }

        class Identity(serial: Byte) {
            val context = SSLContext.getInstance("TLS")
            val pin: String

            init {
                val algorithm = Base64.getDecoder().decode("MAoGCCqGSM49BAMC") // ecdsa-with-SHA256
                val name = X500Principal("CN=Ride Test").encoded
                val validity = der(0x30, der(0x17, "200101000000Z".toByteArray()), der(0x18, "20990101000000Z".toByteArray()))
                val body = der(0x30, der(2, byteArrayOf(serial)), algorithm, name, validity, name, keys.public.encoded)
                val signature = Signature.getInstance("SHA256withECDSA").run {
                    initSign(keys.private)
                    update(body)
                    sign()
                }
                val bytes = der(0x30, body, algorithm, der(3, byteArrayOf(0), signature))
                pin = encoded(MessageDigest.getInstance("SHA-256").digest(bytes))
                val certificate = CertificateFactory.getInstance("X.509").generateCertificate(bytes.inputStream())
                val store = KeyStore.getInstance("PKCS12").apply {
                    load(null, null)
                    setKeyEntry("test", keys.private, charArrayOf(), arrayOf(certificate))
                }
                val managers = KeyManagerFactory.getInstance(KeyManagerFactory.getDefaultAlgorithm())
                managers.init(store, charArrayOf())
                context.init(managers.keyManagers, null, null)
            }
        }
    }
}
