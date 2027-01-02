package io.github.yhzion.velody.voice

import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.location.Location
import android.location.LocationManager
import android.os.SystemClock
import io.github.yhzion.velody.VelodyService
import io.github.yhzion.velody.tasks.PhoneFinal
import io.github.yhzion.velody.tasks.PhoneOwnerRecognizer
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.audiofx.AcousticEchoCanceler
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.After
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowApplication
import org.robolectric.shadows.ShadowAudioRecord
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowMediaPlayer
import java.time.Duration
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** The canceller's native side, which Robolectric lacks: switching it on succeeds. */
@Implements(android.media.audiofx.AudioEffect::class)
open class EffectSwitch {
    @Implementation
    fun setEnabled(enabled: Boolean): Int = android.media.audiofx.AudioEffect.SUCCESS
}

/** The phone has an echo canceller, as the Fold8 does. */
@Implements(AcousticEchoCanceler::class)
class Canceller : EffectSwitch() {
    companion object {
        @JvmStatic
        @Implementation
        fun isAvailable(): Boolean = true

        @JvmStatic
        @Implementation
        fun create(audioSession: Int): AcousticEchoCanceler? = Shadow.newInstanceOf(AcousticEchoCanceler::class.java)
    }
}

@Implements(android.app.Service::class)
class DeniedForeground : org.robolectric.shadows.ShadowService() {
    @Implementation
    override fun startForeground(id: Int, notification: Notification, foregroundServiceType: Int) {
        throw SecurityException()
    }
}

/** The gateway link as a test owns it: nothing leaves the phone, everything the controller sends is kept. */
private class FakeLink(private val hooks: VoiceLinkHooks) : VoiceLink {
    val sent = java.util.concurrent.CopyOnWriteArrayList<JSONObject>()
    override var isOnline = false
    var epoch = 1L
    override val origin get() = if (isOnline) epoch else 0L

    var connections = 0
    override fun connect(host: String, token: String) { connections++ }
    override fun disconnect() { isOnline = false }

    override fun sendText(text: String): Boolean {
        sent.add(JSONObject(text))
        return isOnline
    }

    @Volatile
    var loud = 0

    @Volatile
    var silent = 0

    /** Called by one capture thread at a time. */
    override fun sendBinary(bytes: ByteArray): Boolean {
        if (bytes.any { it.toInt() != 0 }) loud++ else silent++
        return isOnline
    }

    fun sent(type: String) = sent.filter { it.optString("type") == type }
}

/** The real controller on Robolectric, with the real audio path: what it tells the gateway and when the phone is a call. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [Canceller::class, EffectSwitch::class])
class VoiceControllerTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val manager get() = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private lateinit var link: FakeLink
    private lateinit var hooks: VoiceLinkHooks
    private lateinit var controller: VoiceController

    @Before
    fun up() {
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).grantPermissions(android.Manifest.permission.RECORD_AUDIO)
        controller = VoiceController(context) { h ->
            hooks = h
            FakeLink(h).also { link = it }
        }
    }

    /** A recorder that is left running reads on through the tests after this one. */
    @After
    fun down() {
        controller.stopFromService()
        idle()
    }

    private fun receive(event: ServerEvent) = hooks.onEvent(link.origin, event)

    /** Waits until the audio thread has done what it was asked for. */
    private fun idle() = shadowOf(controller.audioThread.looper).idle()

    private fun goOnline() {
        idle()
        link.isOnline = true
        hooks.onConnection(Connection.ONLINE)
        hooks.onOpen()
        idle()
    }

    private val app: ShadowApplication get() = ApplicationProvider.getApplicationContext<android.app.Application>().let { shadowOf(it) }

    private fun drainStarted(): Int {
        var n = 0
        while (true) {
            val started: Intent? = shadowOf(context.applicationContext as android.app.Application).getNextStartedService()
            if (started == null) break
            n++
        }
        return n
    }

    private fun isService(intent: Intent?) = intent?.component?.className == VelodyService::class.java.name

    private class NegotiationVerifier(var ready: Boolean = true) : PhoneOwnerRecognizer {
        override fun available() = ready
        override fun open(): PhoneOwnerRecognizer.Stream = error("Negotiation must not open a microphone stream")
    }

    private fun withVerifier(verifier: PhoneOwnerRecognizer) {
        controller.stopFromService()
        idle()
        controller = VoiceController(context, verifier) { h ->
            hooks = h
            FakeLink(h).also { link = it }
        }
    }

    @Test
    fun absentOrUnavailableVerifierKeepsLegacyHelloAndIgnoresOffersUntilReconnect() {
        fun greet() {
            link.isOnline = true
            hooks.onConnection(Connection.ONLINE)
            receive(ServerEvent.Welcome("session", "new", emptyList(), androidTools = true, origin = link.origin))

            hooks.onOpen()
        }
        fun assertLegacy() {
            val hello = link.sent("hello").single()
            assertFalse(hello.has("android_tools"))
            assertTrue(hello.getBoolean("android_tasks"))
            assertTrue(hello.getBoolean("android_lookups"))
            receive(ServerEvent.PhoneToolOffer("id", "nonce", PhoneToolMode.WRITE, link.origin))
            assertTrue(link.sent.none { it.optString("type").startsWith("phone_") })
        }
        greet() // Production constructor, no verifier installed.
        assertLegacy()
        val verifier = NegotiationVerifier(false)
        withVerifier(verifier)
        greet()
        verifier.ready = true
        assertLegacy() // Becoming available cannot change the already negotiated capability.
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        link.epoch++
        greet()
        assertTrue(link.sent("hello").last().getBoolean("android_tools"))
        val session = link.origin
        receive(ServerEvent.Question("other", "Other question", emptyList(), false))
        verifier.ready = false
        receive(ServerEvent.PhoneToolOffer("new", "second", PhoneToolMode.READ, link.origin))
        assertTrue("verifier loss must not disconnect the conversation", link.isOnline)
        assertEquals(session, link.origin)
        val refusal = link.sent.filter { it.getString("type").startsWith("phone_") }.single()
        assertEquals("phone_approval", refusal.getString("type"))
        assertEquals("new", refusal.getString("id"))
        assertEquals("second", refusal.getString("nonce"))
        assertEquals("revoked", refusal.getString("authorization"))
        assertEquals("other", controller.ui.value.question?.id)
        controller.answer("other", "later")
        val reply = link.sent("answer").single()
        assertEquals("other", reply.getString("id"))
        assertEquals("later", reply.getString("answer"))
        receive(ServerEvent.Question("other", "", emptyList(), true))
        assertNull(controller.ui.value.question)
        assertEquals(2, link.sent("hello").size)
    }

    @Test
    fun onlyAnInitialMatchingWelcomeNegotiatesAndAnOfferAloneCanNeverApprove() {
        withVerifier(NegotiationVerifier())
        link.isOnline = true
        hooks.onConnection(Connection.ONLINE)
        receive(ServerEvent.Welcome("session", "new", emptyList(), androidTools = true, origin = link.origin))

        hooks.onOpen()
        val hello = link.sent("hello").single()
        assertTrue(hello.getBoolean("android_tools"))
        assertTrue(hello.getBoolean("android_lookups"))
        controller.tasks.foreground(1, true)
        controller.setLookupSurfaceReady(1, true)
        receive(ServerEvent.UserText("손전등 켜 줘", 1))
        val offer = ServerEvent.PhoneToolOffer("id", "nonce", PhoneToolMode.WRITE, link.origin)
        receive(offer)
        receive(ServerEvent.UserText("승인합니다", 2))
        receive(ServerEvent.UserText("방금 들은 작업을 승인해", 3))
        receive(offer)
        assertEquals(listOf("revoked", "revoked"), link.sent("phone_approval").map { it.getString("authorization") })
        assertTrue(link.sent("phone_ready").isEmpty())
        assertTrue(link.sent("phone_completion").isEmpty())
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        link.epoch++
        goOnline()
        receive(ServerEvent.Welcome("late", "new", emptyList(), androidTools = true, origin = link.origin))

        receive(offer.copy(id = "next", nonce = "other", origin = link.origin))
        assertEquals(2, link.sent("hello").size)
        assertFalse(link.sent("hello").last().has("android_tools"))
        assertEquals(2, link.sent("phone_approval").size)
    }

    @Test
    fun negotiatedHoldReadsTheLocalOriginalButCannotReuseItAfterFocusLoss() {
        val finished = AtomicInteger()
        val sampled = AtomicInteger()
        val verifier = object : PhoneOwnerRecognizer {
            override fun available() = true
            override fun open() = object : PhoneOwnerRecognizer.Stream {
                private var last: Long? = null
                override fun accept(samples: ShortArray, ended: Long): PhoneFinal? {
                    if (samples.any { it != 0.toShort() }) {
                        last = ended
                        sampled.incrementAndGet()
                    }
                    return null
                }
                override fun finish() = last?.let {
                    PhoneFinal("앱 전용 파일 local.txt 읽어 줘", PhoneFinal.Source.OWNER_HOLD, it, it)
                }
                override fun close() { finished.incrementAndGet() }
            }
        }
        val file = context.getFileStreamPath("local.txt")
        file.writeText("localSecret")
        ShadowAudioRecord.setSource(object : ShadowAudioRecord.AudioRecordSource {
            override fun readInShortArray(dest: ShortArray, offset: Int, size: Int, blocking: Boolean): Int {
                Thread.sleep(size * 1000L / AudioMath.SAMPLE_RATE)
                dest.fill(5000, offset, offset + size)
                return size
            }
        })
        try {
            withVerifier(verifier)
            controller.updateSettings(controller.ui.value.settings.copy(serverHost = "127.0.0.1", token = "test-owner"))
            link.isOnline = true
            hooks.onConnection(Connection.ONLINE)
            receive(ServerEvent.Welcome("session", "new", emptyList(), androidTools = true, origin = link.origin))

            hooks.onOpen()
            controller.tasks.foreground(1, true)
            controller.setLookupSurfaceReady(1, true)
            fun request(changeSpelling: Boolean = false): String {
                val count = link.sent("phone_request").size
                val releases = link.sent("release").size
                val before = sampled.get()
                val closed = finished.get()
                controller.onHold()
                answered()
                waitFor("the verifier received real recorder chunks") { sampled.get() > before }
                if (changeSpelling) {
                    val connections = link.connections
                    val settings = controller.ui.value.settings
                    controller.updateSettings(settings.copy(serverHost = "ws://${settings.serverHost}/"))
                    assertEquals(connections, link.connections)
                    assertTrue(link.isOnline)
                    val afterEdit = sampled.get()
                    waitFor("the same private hold continues") { sampled.get() > afterEdit }
                }
                controller.onRelease()
                passOnMain(200)
                assertEquals(closed, finished.get())
                passOnMain(100)
                waitFor("the delayed release finalized the local stream") { finished.get() > closed }
                waitFor("release follows classification on the same link") { link.sent("release").size == releases + 1 }
                assertEquals(0, link.loud)
                val requests = link.sent("phone_request")
                assertEquals(count + 1, requests.size)
                val last = requests.last()
                assertEquals("read", last.getString("authorization"))
                val id = last.getString("id")
                assertTrue(id.isNotBlank() && requests.dropLast(1).none { it.getString("id") == id })
                return id
            }
            fun assertRejected(id: String, nonce: String) {
                receive(ServerEvent.PhoneToolOffer(id, nonce, PhoneToolMode.READ, link.origin))
                val response = link.sent("phone_approval").single { it.getString("id") == id }
                assertEquals(nonce, response.getString("nonce"))
                assertEquals("revoked", response.getString("authorization"))
                assertTrue(link.sent("phone_ready").isEmpty())
                assertTrue(link.sent("phone_completion").isEmpty())
                assertNull(controller.tasks.lookupAnswer.value)
            }
            val lostFocus = request()
            controller.tasks.foreground(1, false)
            controller.tasks.foreground(1, true)
            assertRejected(lostFocus, "first")
            val covered = request()
            controller.setPhoneCovered(1, true)
            controller.setPhoneCovered(2, false)
            assertFalse(controller.tasks.canCapturePhone())
            controller.setPhoneCovered(1, false)
            assertTrue(controller.tasks.canCapturePhone())
            assertRejected(covered, "third")
            controller.setPhoneCovered(1, true)
            controller.setLookupSurfaceReady(1, false)
            controller.setLookupSurfaceReady(1, true)
            assertTrue(controller.tasks.canCapturePhone())
            val id = request(changeSpelling = true)
            receive(ServerEvent.UserText("미디어 음량 알려 줘", 1))
            receive(ServerEvent.PhoneToolOffer("unrelated", "foreign", PhoneToolMode.READ, link.origin))
            assertEquals("revoked", link.sent("phone_approval").last().getString("authorization"))
            receive(ServerEvent.PhoneToolOffer(id, "second", PhoneToolMode.READ, link.origin))
            waitFor("only the private display receives the local read") { controller.tasks.lookupAnswer.value != null }
            assertEquals("localSecret", controller.tasks.lookupAnswer.value)
            assertEquals(id, link.sent("phone_ready").single().getString("id"))
            assertEquals("verified", link.sent("phone_completion").single().getString("result"))
            assertFalse(link.sent.any { "localSecret" in it.toString() || "local.txt" in it.toString() })
            receive(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
            idle()
            assertEquals(Mode.IDLE, controller.ui.value.mode)
            assertTrue(controller.tasks.lookupVisible(1, "localSecret"))
            receive(ServerEvent.ModeChanged(Mode.IDLE, "stop_phrase"))
            assertNull(controller.tasks.lookupAnswer.value)
        } finally {
            controller.stopFromService()
            idle()
            ShadowAudioRecord.clearSource()
            file.delete()
        }
    }

    @Test
    fun realSocketWaitsForWelcomeButFallsBackOnAnotherFirstMessageAndNeverUpgrades() {
        class Peer(private val request: okhttp3.Request, val events: okhttp3.WebSocketListener) : okhttp3.WebSocket {
            val frames = java.util.concurrent.CopyOnWriteArrayList<JSONObject>()
            override fun request() = request
            override fun queueSize() = 0L
            override fun send(text: String) = frames.add(JSONObject(text))
            override fun send(bytes: okio.ByteString): Boolean = error("Idle microphone")
            override fun close(code: Int, reason: String?) = true
            override fun cancel() = Unit
            fun open() = events.onOpen(this, okhttp3.Response.Builder().request(request).protocol(okhttp3.Protocol.HTTP_1_1)
                .code(101).message("Switching Protocols").build())
            fun receive(text: String) = events.onMessage(this, text)
        }
        lateinit var peer: Peer
        val client = object : okhttp3.WebSocket.Factory {
            override fun newWebSocket(request: okhttp3.Request, listener: okhttp3.WebSocketListener): okhttp3.WebSocket =
                Peer(request, listener).also { peer = it }
        }
        lateinit var transport: VoiceSocket
        val delayed = mutableListOf<() -> Unit>()
        var delayEvents = false
        val owner = VoiceController(context, NegotiationVerifier()) { h ->
            VoiceSocket({ origin, event ->
                if (delayEvents) delayed.add { h.onEvent(origin, event) } else h.onEvent(origin, event)
            }, h.onAudio, h.onOpen, h.onConnection, h.onFailure, client).also { transport = it }
        }
        val welcome = """{"type":"welcome","session":"s","features":[],"android_tools":true}"""
        try {
            peer.open()
            assertTrue(peer.frames.isEmpty())
            peer.receive(welcome)
            assertTrue(peer.frames.single { it.getString("type") == "hello" }.getBoolean("android_tools"))
            val initial = peer
            val settings = owner.ui.value.settings
            owner.updateSettings(settings.copy(serverHost = "ws://${settings.serverHost}/"))
            assertTrue(peer === initial && transport.isOnline)
            delayEvents = true
            peer.receive("""{"type":"phone_offer","id":"old","nonce":"late","authorization":"read"}""")
            peer.receive("""{"type":"mode","mode":"continuous","reason":"wake"}""")
            delayEvents = false
            assertEquals(2, delayed.size)
            val previous = transport.origin
            owner.updateSettings(owner.ui.value.settings.copy(serverHost = "127.0.0.1", token = "replacement"))
            assertEquals(0L, transport.origin)
            assertFalse(transport.sendBinaryFor(previous, byteArrayOf(1)))
            peer.open()
            delayed.forEach { it() }
            assertTrue("old events cannot commit the new greeting", peer.frames.isEmpty())
            assertEquals(Mode.IDLE, owner.ui.value.mode)
            peer.receive(welcome)
            assertTrue(peer.frames.single { it.getString("type") == "hello" }.getBoolean("android_tools"))
            transport.connect("127.0.0.1", "legacy")
            peer.open()
            peer.receive("""{"type":"welcome","session":"s","features":["android_tools"]}""")
            assertFalse(peer.frames.single { it.getString("type") == "hello" }.has("android_tools"))
            transport.connect("127.0.0.1", "other")
            peer.open()
            peer.receive("""{"type":"state","state":"idle"}""")
            peer.receive(welcome)
            assertFalse(peer.frames.single { it.getString("type") == "hello" }.has("android_tools"))
            transport.connect("127.0.0.1", "last")
            peer.open()
            waitFor("A legacy gateway may wait for hello") { peer.frames.any { it.optString("type") == "hello" } }
            peer.receive(welcome)
            assertFalse(peer.frames.single { it.getString("type") == "hello" }.has("android_tools"))
            transport.connect("127.0.0.1", "press")
            peer.open()
            owner.onHold()
            val first = peer.frames.filter { it.getString("type") in setOf("hello", "set_mode") }
            assertEquals(listOf("hello", "set_mode"), first.map { it.getString("type") })
            assertFalse(first.first().has("android_tools"))
            assertEquals("orb_hold", first.last().getString("reason"))
            peer.receive(welcome)
            assertEquals(1, peer.frames.count { it.getString("type") == "hello" })
            owner.onRelease()
            passOnMain(300)
            assertEquals(1, peer.frames.count { it.getString("type") == "release" })
        } finally {
            transport.disconnect()
            owner.stopFromService()
        }
    }

    @Test
    fun phoneLookupStaysOnThisScreenWithoutStartingAnActivityOrService() {
        goOnline()
        assertTrue(link.sent("hello").single().getBoolean("android_lookups"))
        controller.tasks.foreground(1, true)
        controller.setLookupSurfaceReady(1, true)
        org.robolectric.shadows.ShadowStatFs.registerStats(context.filesDir, 2_000_000, 900_000, 800_000)
        drainStarted()
        val before = controller.ui.value
        val msg = """{"type":"android_lookup","id":"free","text":"저장 공간 얼마나 남았어?"}"""
        val event = checkNotNull(WireCodec.decodeServerEvent(msg, link.origin))
        receive(event)
        waitFor("the phone answers without a handoff") { link.sent("android_lookup_done").isNotEmpty() }
        val answer = checkNotNull(controller.tasks.lookupAnswer.value)
        assertTrue(answer, answer.contains("GB") || answer.contains("MB"))
        assertTrue(link.sent.none { answer in it.toString() })
        assertEquals(setOf("type", "id"), link.sent("android_lookup_done").single().keys().asSequence().toSet())
        assertNull(controller.tasks.panel.value)
        assertNull(app.nextStartedActivity)
        assertEquals(0, drainStarted())
        assertEquals(before.words, controller.ui.value.words)
        assertEquals(before.heard, controller.ui.value.heard)
        controller.onAir(true)
        assertNull(controller.tasks.lookupAnswer.value)
        controller.onAir(false)
        receive(event)
        assertEquals(1, link.sent("android_lookup_done").size)
        assertTrue(link.sent("android_task_answer").isEmpty())
        assertTrue(link.sent("android_task_state").isEmpty())
    }

    @Test
    fun switchingSurfacesCannotRestoreThePreviousOwnersAnswer() {
        goOnline()
        controller.tasks.foreground(1, true)
        controller.setLookupSurfaceReady(1, true)
        fun ask(id: String) {
            receive(ServerEvent.AndroidLookup(id, "다음 알람 언제야?", link.origin))
            waitFor("answer for $id") { link.sent("android_lookup_done").any { it.getString("id") == id } }
            assertNotNull(controller.tasks.lookupAnswer.value)
        }
        ask("old")
        controller.setLookupSurfaceReady(2, true)
        controller.setLookupSurfaceReady(1, true)
        controller.setLookupSurfaceReady(2, false)
        assertNull(controller.tasks.lookupAnswer.value)
        ask("new")
    }

    @Test
    fun aLockedOrCastingPhoneDropsLookupsWithoutDeferringUntilItsPrivateAgain() {
        goOnline()
        controller.tasks.foreground(1, true)
        receive(ServerEvent.AndroidLookup("covered", "다음 알람 언제야?", link.origin))
        assertNull(controller.tasks.lookupAnswer.value)
        controller.setLookupSurfaceReady(1, true)
        val keyguard = shadowOf(context.getSystemService(KeyguardManager::class.java))
        keyguard.setKeyguardLocked(true)
        try {
            receive(ServerEvent.AndroidLookup("locked", "다음 알람 언제야?", link.origin))
            assertNull(controller.tasks.lookupAnswer.value)
        } finally {
            keyguard.setKeyguardLocked(false)
        }
        controller.sharing(true, null)
        receive(ServerEvent.AndroidLookup("shared", "충전 중이야?", link.origin))
        controller.sharing(false, null)
        assertEquals(listOf("covered", "locked", "shared"), link.sent("android_lookup_done").map { it.getString("id") })
        assertNull(controller.tasks.lookupAnswer.value)
        assertNull(controller.tasks.panel.value)
        assertNull(app.nextStartedActivity)
    }

    @Test
    fun changingTheServerOrItsCredentialsCannotTransferPrivateReadbackPermission() {
        val initial = controller.ui.value.settings
        assertFalse(initial.readPhoneAnswers)
        controller.updateSettings(initial.copy(readPhoneAnswers = true))
        assertTrue(controller.ui.value.settings.readPhoneAnswers)
        controller.updateSettings(controller.ui.value.settings.copy(serverHost = "127.0.0.1"))
        val changed = controller.ui.value.settings
        assertFalse(changed.readPhoneAnswers)
        controller.updateSettings(changed.copy(readPhoneAnswers = true))
        assertTrue(controller.ui.value.settings.readPhoneAnswers)
        controller.updateSettings(controller.ui.value.settings.copy(token = "new-test-server"))
        assertFalse(controller.ui.value.settings.readPhoneAnswers)
        controller.power(false)
        val restored = VoiceController(context) { FakeLink(it) }
        assertFalse(restored.ui.value.settings.readPhoneAnswers)
    }

    @Test
    fun voiceDraftLivesOnlyOnTheLinkThatDeliveredIt() {
        goOnline()
        assertTrue(link.sent("hello").single().getBoolean("android_tasks"))
        val message = """{"type":"android_task","action":"start","id":"turn","text":"이름 확인"}"""
        val first = checkNotNull(WireCodec.decodeServerEvent(message, link.origin))
        receive(first)
        val stale = checkNotNull(controller.tasks.panel.value)
        assertEquals("이름 확인", stale.goal)
        link.isOnline = false
        hooks.onFailure("lost")
        assertNull(controller.tasks.panel.value)
        hooks.onConnection(Connection.OFFLINE)
        hooks.onFailure("lost again")
        link.epoch++
        goOnline()
        receive(first)
        assertNull(controller.tasks.panel.value)
        receive(checkNotNull(WireCodec.decodeServerEvent(message, link.origin)))
        controller.tasks.dismiss(stale)
        assertTrue(link.sent("android_task_state").isEmpty())
        val fresh = checkNotNull(controller.tasks.panel.value)
        controller.tasks.dismiss(fresh)
        controller.tasks.dismiss(fresh)
        val reply = link.sent("android_task_state").single()
        assertEquals("turn", reply.getString("id"))
        assertEquals("declined", reply.getString("state"))
        assertEquals(setOf("type", "id", "state"), reply.keys().asSequence().toSet())
        assertTrue(link.sent("say").isEmpty())
        assertTrue(controller.tasks.open())
        controller.power(false)
        assertNull(controller.tasks.panel.value)
    }

    @Test
    fun theVoiceModesFollowInOrderSurviveARestartAndChangeNothingElse() {
        goOnline()
        controller.toggleMute()
        idle()
        assertEquals("the first start", VoiceMode.ALWAYS, controller.ui.value.voiceMode)
        val sent = link.sent.toList()
        controller.nextVoiceMode()
        idle()
        assertEquals(VoiceMode.HEADSET, controller.ui.value.voiceMode)
        assertFalse("no headset", controller.ui.value.heardNow)
        controller.nextVoiceMode()
        idle()
        assertEquals(VoiceMode.MUTED, controller.ui.value.voiceMode)
        assertEquals(Mode.CONTINUOUS, controller.ui.value.mode)
        assertEquals(sent, link.sent.toList())
        controller.power(false)
        idle()
        val restarted = VoiceController(context) { FakeLink(it) }
        assertEquals(VoiceMode.MUTED, restarted.ui.value.voiceMode)
        assertFalse(restarted.ui.value.heardNow)
        restarted.nextVoiceMode()
        assertEquals(VoiceMode.ALWAYS, restarted.ui.value.voiceMode)
        assertTrue(restarted.ui.value.heardNow)
    }

    @Test
    fun helloDeclaresTheReferenceAConversationWouldHaveEvenFromIdle() {
        goOnline() // muted: the gateway may open an exchange itself, for a report
        val hello = link.sent("hello").single()
        assertEquals("idle", hello.getString("mode"))
        assertTrue("declared for a conversation, not for the idle mode of this moment", hello.getBoolean("aecho"))
    }

    @Test
    fun thePhoneTellsTheGatewayWhatItsAudioReallyHasWheneverASessionStartsOrEnds() {
        goOnline()
        assertEquals("muted, no microphone is open", emptyList<JSONObject>(), link.sent("aecho"))
        controller.toggleMute()
        idle()
        assertEquals(listOf(true), link.sent("aecho").map { it.getBoolean("aecho") })
        assertTrue(link.sent("set_mode").last().getBoolean("aecho"))
    }

    @Test
    fun theServiceIsStartedWhileTheGatewayIsStillUnreachable() {
        assertFalse("muted, nothing listens", isService(app.peekNextStartedService()))
        controller.toggleMute()
        assertTrue("the microphone service is there before the boss leaves the app", isService(app.peekNextStartedService()))
    }

    /** He speaks all the time, whether he is to be heard or not. */
    private fun whileHeSpeaks(test: () -> Unit) {
        DuplexAudio.debugCapture = { Thread.sleep(2); ShortArray(2400) { 5_000 } }
        try {
            test()
        } finally {
            controller.stopFromService()
            idle()
            DuplexAudio.debugCapture = null
        }
    }

    private fun waitFor(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 5_000_000_000
        while (!condition() && System.nanoTime() < until) {
            Thread.sleep(5)
            pass(40)
        }
        assertTrue(what, condition())
    }

    private fun assertOnlySilenceIsSent() {
        Thread.sleep(50) // the chunk in which he was still heard
        val loud = link.loud
        val silent = link.silent
        waitFor("the gateway's clock runs on") { link.silent > silent + 5 }
        assertEquals("nothing of his voice", loud, link.loud)
    }

    private fun lastMode() = link.sent("set_mode").last().run { getString("mode") to getString("reason") }

    /** The gateway answers what it was asked last. */
    private fun answered() {
        val (mode, reason) = lastMode()
        receive(ServerEvent.ModeChanged(Mode.of(mode), reason))
        idle()
    }

    private fun passOnMain(ms: Long) = shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    /** He lifts his finger, and his last syllable is over. */
    private fun letGo() {
        controller.onRelease()
        passOnMain(300)
        idle()
    }

    @Test
    fun mutedHeIsHeardForAsLongAsHeHoldsTheScreen() = whileHeSpeaks {
        goOnline()
        assertEquals("no microphone is open", 0, link.loud + link.silent)
        controller.onHold()
        idle()
        assertEquals("tap" to "orb_hold", lastMode())
        waitFor("he is heard, and the screen says so") { link.loud > 3 && controller.ui.value.hearing }
        controller.onRelease()
        assertTrue("his last syllable is still coming", link.sent("release").isEmpty() && controller.ui.value.hearing)
        passOnMain(200)
        assertTrue("and is still heard", link.sent("release").isEmpty() && controller.ui.value.hearing)
        passOnMain(100)
        idle()
        assertEquals(1, link.sent("release").size)
        assertFalse(controller.ui.value.hearing)
        passOnMain(1_000)
        assertEquals("told once", 1, link.sent("release").size)
        assertOnlySilenceIsSent()
        assertEquals("she has still to answer", AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        answered()
        receive(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aHoldThatCrossesTheEndOfTheLastExchangeIsHeardAndItsReleaseIsTold() = whileHeSpeaks {
        goOnline()
        controller.onHold()
        receive(ServerEvent.ModeChanged(Mode.IDLE, "turn_end")) // sent before the gateway knew of the hold
        idle()
        assertEquals(Mode.TAP, controller.ui.value.mode)
        waitFor("he is heard before the answer comes") { link.loud > 3 && controller.ui.value.hearing }
        letGo()
        assertEquals("the gateway would wait for him for ever", 1, link.sent("release").size)
        answered()
        assertOnlySilenceIsSent()
        receive(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun theReleaseIsToldAlsoWhenTheGatewayHasEndedTheExchangeUnderHisFinger() {
        goOnline()
        controller.onHold()
        answered()
        receive(ServerEvent.ModeChanged(Mode.IDLE, "stop_phrase"))
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        letGo()
        assertEquals(1, link.sent("release").size)
        controller.toggleMute()
        controller.onHold() // unmuted, a hold is nothing
        letGo()
        assertEquals(1, link.sent("release").size)
    }

    @Test
    fun theStopOfTheNotificationCountsAtOnceWhateverTheGatewayHasStillToAnswer() {
        goOnline()
        controller.onHold()
        idle()
        controller.stopFromService()
        idle()
        assertEquals("idle" to "service_stop", lastMode())
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        receive(ServerEvent.ModeChanged(Mode.TAP, "orb_hold"))
        idle()
        assertEquals("the answer to the hold comes too late to open it again", Mode.IDLE, controller.ui.value.mode)
    }

    @Test
    fun holdingAgainBeforeTheLastSyllableIsOverGoesOn() = whileHeSpeaks {
        goOnline()
        controller.onHold()
        controller.onRelease()
        controller.onHold()
        shadowOf(android.os.Looper.getMainLooper()).idleFor(Duration.ofSeconds(1))
        idle()
        assertTrue(link.sent("release").isEmpty())
        waitFor("he is heard") { controller.ui.value.hearing }
    }

    @Test
    fun mutingWhileSheAnswersLetsHerFinishWithoutHearingHim() = whileHeSpeaks {
        goOnline()
        controller.toggleMute()
        idle()
        waitFor("he is heard") { link.loud > 3 }
        assertFalse("the edge is lit for a hold only", controller.ui.value.hearing)
        controller.toggleMute()
        idle()
        assertEquals("tap" to "mute", lastMode())
        assertOnlySilenceIsSent()
        assertEquals("her voice goes on", AudioManager.MODE_IN_COMMUNICATION, manager.mode)
    }

    @Config(shadows = [VoiceTrackVolume::class])
    @Test
    fun whatSheWasSayingWhenHeMutedIsPlayedToItsEnd() {
        goOnline()
        controller.toggleMute()
        idle()
        val begun = CountDownLatch(1)
        val muted = CountDownLatch(1)
        val played = AtomicInteger()
        DuplexAudio.debugPlaybackTap = { _, n ->
            begun.countDown()
            muted.await()
            played.addAndGet(n)
        }
        try {
            repeat(4) { hooks.onAudio(ByteArray(6400) { 20 }) }
            assertTrue("she speaks", begun.await(5, TimeUnit.SECONDS))
            controller.toggleMute()
            idle()
            muted.countDown()
            waitFor("all of it is played") { played.get() == 4 * 3200 }
        } finally {
            muted.countDown()
            DuplexAudio.debugPlaybackTap = null
        }
    }

    @Test
    fun theNotificationIsTrueWhetherHisMicrophoneIsOnOrMuted() {
        goOnline()
        controller.toggleMute()
        val service = Robolectric.buildService(VelodyService::class.java, app.nextStartedService).create().startCommand(0, 1)
        val shown = shadowOf(service.get()).lastForegroundNotification.extras
        assertEquals("Talking with Velody", shown.getCharSequence(Notification.EXTRA_TITLE).toString())
        assertEquals("Turn on or mute the microphone in the app", shown.getCharSequence(Notification.EXTRA_TEXT).toString())
        val channel = context.getSystemService(NotificationManager::class.java).notificationChannels.single { it.id == "velody_listening" }
        assertEquals("Shown while you talk to Velody or listen to music.", channel.description)
        service.destroy()
    }

    /** Sends a task to another app that is there and does not answer yet. */
    private fun followTask(form: () -> Unit = {}): java.net.ServerSocket {
        val silent = java.net.ServerSocket(0)
        val key = "A".repeat(43)
        assertTrue(controller.tasks.open())
        controller.tasks.reviewStart(checkNotNull(controller.tasks.panel.value), "vr1:127.0.0.1:${silent.localPort}:$key:$key", false, "시계 앱을 열어 줘")
        form()
        controller.tasks.confirm(checkNotNull(controller.tasks.panel.value))
        return silent
    }

    private fun title(service: VelodyService) = shadowOf(service).lastForegroundNotification.extras.getCharSequence(Notification.EXTRA_TITLE).toString()

    @Test
    fun aSuccessfulServiceRequestAloneTimesOutWithoutASecondLaunch() = runBlocking<Unit> {
        goOnline()
        drainStarted()
        followTask().use {
            waitFor("the task requested a service") { isService(app.peekNextStartedService()) }
            val intent = app.nextStartedService
            val ticket = checkNotNull(controller.tasks.panel.value).ticket
            val pending = async(start = CoroutineStart.UNDISPATCHED) { controller.awaitTaskService(ticket, 100) }
            assertFalse(pending.isCompleted)
            assertNull(withTimeout(2_000) { pending.await() })
            assertFalse(checkNotNull(VelodyService.request).viable)
            assertNull(app.peekNextStartedService())
            controller.tasks.close()
            waitFor("the pending start is revoked") { VelodyService.request == null }
            assertNull(app.nextStoppedService)
            val late = Robolectric.buildService(VelodyService::class.java, intent).create().startCommand(0, 1)
            assertTrue(shadowOf(late.get()).isStoppedBySelf)
            late.destroy()
        }
    }

    @Config(shadows = [DeniedForeground::class])
    @Test
    fun aFailedStartForegroundReleasesTheWaiterBeforeItsDeadline() = runBlocking<Unit> {
        goOnline()
        drainStarted()
        followTask().use {
            waitFor("the service was requested") { isService(app.peekNextStartedService()) }
            val ticket = checkNotNull(controller.tasks.panel.value).ticket
            val pending = async(start = CoroutineStart.UNDISPATCHED) { controller.awaitTaskService(ticket, 30_000) }
            assertFalse(pending.isCompleted)
            val service = Robolectric.buildService(VelodyService::class.java, app.nextStartedService).create().startCommand(0, 1)
            assertTrue(shadowOf(service.get()).isStoppedBySelf)
            assertNull(withTimeout(1_000) { pending.await() })
            assertNull(app.peekNextStartedService())
            controller.tasks.close()
            service.destroy()
        }
    }

    @Test
    fun aPromotedMicrophoneServiceCanCoverATaskOnlyUntilDestroyed() = runBlocking<Unit> {
        goOnline()
        controller.toggleMute()
        val service = Robolectric.buildService(VelodyService::class.java, app.nextStartedService).create().startCommand(0, 1)
        followTask().use {
            val ticket = checkNotNull(controller.tasks.panel.value).ticket
            val foreground = checkNotNull(controller.awaitTaskService(ticket))
            assertTrue(foreground.ready)
            assertNull(app.peekNextStartedService())
            service.destroy()
            assertFalse(foreground.ready)
            controller.tasks.close()
        }
    }

    @Test
    fun aRefusedForegroundServiceStartDoesNotLeaveARequestToWaitOn() {
        val rejecting = object : android.content.ContextWrapper(context) {
            override fun startForegroundService(service: Intent): android.content.ComponentName = throw SecurityException()
        }
        val result = runCatching { VelodyService.start(rejecting, false, false, false) }
        assertTrue(result.exceptionOrNull() is SecurityException)
        assertNull(VelodyService.request)
    }

    /** Android freezes an app that is left, and the answer of the other app would never arrive. */
    @Test
    fun theServiceRunsWhileAnAndroidTaskIsFollowedAndEndsWithIt() {
        goOnline()
        drainStarted()
        val silent = followTask { assertNull("a form alone keeps nothing running", app.peekNextStartedService()) }
        waitFor("the service has started") { app.peekNextStartedService() != null }
        val service = Robolectric.buildService(VelodyService::class.java, app.nextStartedService).create().startCommand(0, 1)
        assertEquals("Velody is following an Android task", title(service.get()))
        assertNull("it is stopped in the app, where it is seen", shadowOf(service.get()).lastForegroundNotification.actions)
        assertEquals(android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC, service.get().foregroundServiceType)
        controller.tasks.close()
        var ended = false
        waitFor("the service has ended") { ended = ended || isService(app.nextStoppedService); ended }
        silent.close()
        service.destroy()
    }

    /** Android ends an app whose service is stopped while a start of it is still on its way. */
    @Test
    fun stopEndsTheConversationAndLeavesTheServiceToATask() {
        io.github.yhzion.velody.VelodyRuntime.instance = controller
        try {
            goOnline()
            controller.toggleMute()
            val service = Robolectric.buildService(VelodyService::class.java, app.nextStartedService).create().startCommand(0, 1)
            assertEquals("Talking with Velody", title(service.get()))
            val silent = followTask()
            waitFor("the task is followed") { controller.tasks.panel.value?.active == true }
            val stop = Intent(context, VelodyService::class.java).setAction("io.github.yhzion.velody.STOP")
            drainStarted()
            service.get().onStartCommand(stop, 0, 2)
            assertFalse("the task still needs it", shadowOf(service.get()).isStoppedBySelf)
            waitFor("it says what it is there for now") { isService(app.peekNextStartedService()) }
            service.get().onStartCommand(app.nextStartedService, 0, 3)
            assertEquals("Velody is following an Android task", title(service.get()))
            controller.tasks.close()
            var ended = false
            waitFor("the service has ended") { ended = ended || isService(app.nextStoppedService); ended }
            service.get().onStartCommand(stop, 0, 4)
            assertTrue("without a task it ends", shadowOf(service.get()).isStoppedBySelf)
            silent.close()
            service.destroy()
        } finally {
            io.github.yhzion.velody.VelodyRuntime.instance = null
        }
    }

    /** A fix of the satellites, moving east. */
    private fun fix(latitude: Double) = Location(LocationManager.GPS_PROVIDER).also {
        it.latitude = latitude
        it.longitude = 127.0
        it.accuracy = 5f
        it.speed = 10f
        it.bearing = 90f
        it.time = System.currentTimeMillis()
        it.elapsedRealtimeNanos = SystemClock.elapsedRealtimeNanos()
    }

    @Test
    fun onTheWayEveryMoveIsReportedAndTheServiceKeepsTheLocation() {
        app.grantPermissions(android.Manifest.permission.ACCESS_FINE_LOCATION)
        val locations = shadowOf(context.getSystemService(LocationManager::class.java))
        locations.setLocationEnabled(true)
        locations.setProviderEnabled(LocationManager.GPS_PROVIDER, true)
        goOnline()
        drainStarted()
        receive(ServerEvent.Navigation(true))
        passOnMain(10)
        assertTrue(controller.ui.value.navigating)
        val service = Robolectric.buildService(VelodyService::class.java, app.nextStartedService).create().startCommand(0, 1)
        val shown = shadowOf(service.get()).lastForegroundNotification.extras
        assertEquals("Velody is navigating", shown.getCharSequence(Notification.EXTRA_TITLE).toString())

        locations.simulateLocation(fix(37.5))
        passOnMain(10)
        val moved = link.sent("location").last()
        assertEquals(37.5, moved.getDouble("lat"), 1e-9)
        assertEquals(90.0, moved.getDouble("heading"), 1e-9)
        assertEquals(10.0, moved.getDouble("speed"), 1e-9)

        receive(ServerEvent.Navigation(false))
        val told = link.sent("location").size
        locations.simulateLocation(fix(37.6))
        passOnMain(10)
        assertFalse(controller.ui.value.navigating)
        assertEquals(told, link.sent("location").size)
        service.destroy()
    }

    @Test
    fun theStopOfTheNotificationEndsTheWayForTheGatewayToo() {
        app.grantPermissions(android.Manifest.permission.ACCESS_FINE_LOCATION)
        val locations = shadowOf(context.getSystemService(LocationManager::class.java))
        locations.setLocationEnabled(true)
        locations.setProviderEnabled(LocationManager.GPS_PROVIDER, true)
        goOnline()
        receive(ServerEvent.Navigation(true))
        controller.stopFromService()
        assertFalse(link.sent("navigation").single().getBoolean("on"))
        assertFalse(controller.ui.value.navigating)
    }

    @Test
    fun withoutThePermissionToKnowWhereHeIsNoWayIsFollowed() {
        goOnline()
        receive(ServerEvent.Navigation(true))
        assertFalse(controller.ui.value.navigating)
        assertTrue(link.sent("location").last().getBoolean("off"))
    }

    @Test
    fun withoutThePermissionAHoldAsksNothingOfTheGateway() {
        goOnline()
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).denyPermissions(android.Manifest.permission.RECORD_AUDIO)
        controller.onHold()
        assertTrue(controller.ui.value.needsPermission)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertTrue(link.sent("set_mode").isEmpty())
    }

    @Test
    fun withoutThePermissionTheMuteButtonOpensNoConversationInWhichHeIsNotHeard() {
        goOnline()
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).denyPermissions(android.Manifest.permission.RECORD_AUDIO)
        controller.toggleMute()
        assertTrue(controller.ui.value.needsPermission)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertTrue(link.sent("set_mode").isEmpty())
    }

    @Test
    fun aLostLinkKeepsTheServiceRunningSoItNeedNotBeStartedFromTheBackgroundLater() {
        goOnline()
        controller.toggleMute()
        idle()
        drainStarted()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        goOnline()
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertFalse("the service was never started again: it ran through the drop", isService(app.peekNextStartedService()))
    }

    @Test
    fun resumingTheAppWhileTheLinkIsDownDoesNotOpenTheMicrophoneOrTheCallMode() {
        goOnline()
        controller.toggleMute()
        idle()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        idle()
        controller.onPermissionsChanged() // every onResume
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun aTouchWhileTheLinkIsDownDoesNotOpenTheCallMode() {
        goOnline()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        idle()
        controller.onHold()
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        controller.toggleMute()
        idle()
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
    }

    @Test
    fun afterAReconnectHelloComesBeforeWhatTheAudioReports() {
        goOnline()
        controller.toggleMute()
        idle()
        link.isOnline = false
        hooks.onConnection(Connection.OFFLINE)
        idle()
        link.sent.clear()
        goOnline()
        val types = link.sent.map { it.optString("type") }
        assertTrue("hello is the first word of the new link", types.first() == "hello")
        assertTrue("the real state of the audio session follows the declaration", types.indexOf("hello") < types.indexOfFirst { it == "aecho" })
    }

    @Test
    fun aSwitchOfAServiceIsShownAtOnceAndTheGatewayHasTheLastWord() {
        fun company(mail: Boolean) = Connector("company", "회사", "", "", "on", "Connected", "", "", listOf(ConnectorRead("mail", "메일", mail), ConnectorRead("calendar", "일정", true)))
        fun shown() = controller.ui.value.connectors.single().reads.map { it.on }
        goOnline()
        receive(ServerEvent.Connectors(listOf(company(mail = false))))
        controller.switchConnector("company", "mail", true)
        assertEquals("mail", link.sent("set_connector").single().getString("name"))
        assertEquals(listOf(true, true), shown())
        receive(ServerEvent.Connectors(listOf(company(mail = false))))
        assertEquals(listOf(false, true), shown())
        link.isOnline = false
        controller.switchConnector("company", "mail", true)
        assertEquals("nothing is shown as allowed that the gateway has not heard", listOf(false, true), shown())
    }

    @Test
    fun whatASignInPageHasSentBackWaitsForTheLinkAndIsSentOnce() {
        val answer = mapOf("state" to "s", "code" to "c")
        controller.signedIn(answer) // the system had ended the app, and it has only just come back
        link.sent.clear()
        goOnline()
        val sent = link.sent.map { it.optString("type") }
        assertEquals("c", link.sent("signed_in").single().getString("code"))
        assertTrue("the gateway must know the phone first", sent.indexOf("hello") < sent.indexOf("signed_in"))
        hooks.onConnection(Connection.OFFLINE)
        goOnline()
        assertEquals(1, link.sent("signed_in").size)
        controller.signedIn(answer)
        assertEquals("at once while the link is there", 2, link.sent("signed_in").size)
        link.isOnline = false
        controller.signedIn(answer)
        android.os.SystemClock.setCurrentTimeMillis(android.os.SystemClock.elapsedRealtime() + 11 * 60_000)
        goOnline()
        assertEquals("a code this old is worth nothing", 2, link.sent("signed_in").size)
    }

    @Test
    fun repeatAndShuffleKeepThePlaylistUntilExplicitStop() {
        goOnline()
        val first = playSong()
        receive(ServerEvent.Music("queue", Track("old", playlist = "stale"), emptyList()))
        idle()
        assertFalse(controller.ui.value.music.next)
        val next = Track("t2", 200_000, "http://bridge/media/t2")
        receive(ServerEvent.Music("queue", next, listOf(next)))
        pass(100)
        controller.music("shuffle")
        controller.music("repeat_one")
        pass(100)
        val state = controller.ui.value.music
        assertFalse(link.sent("playback").last().has("remaining"))
        assertTrue(state.playing && state.repeatOne && state.shuffle && state.next)
        assertEquals("t1", state.current?.id)
        pass(200_000)
        assertEquals("t1", controller.ui.value.music.current?.id)
        controller.music("repeat_one")
        pass(100)
        assertFalse(controller.ui.value.music.repeatOne)
        assertEquals("t2", link.sent("playback").last().getString("next_id"))
        first.invokeCompletionListener()
        pass(200)
        assertEquals("t2", controller.ui.value.music.current?.id)
        controller.music("previous")
        pass(200)
        assertEquals("t1", controller.ui.value.music.current?.id)
        controller.music("next")
        pass(200)
        assertEquals("t2", controller.ui.value.music.current?.id)
        controller.music("stop")
        receive(ServerEvent.Music("queue", next, emptyList()))
        pass(100)
        assertEquals(MusicState(), controller.ui.value.music)
    }

    @Test
    fun pickingAnotherTrackSkipsNoWaitingRequestAndIgnoresAnOldTap() {
        goOnline()
        playSong()
        val tracks = listOf("t2", "t3").map { Track(it, 200_000, "http://bridge/media/$it") }
        receive(ServerEvent.Music("queue", null, tracks))
        pass(100)
        val list = controller.ui.value.music.playlist!!
        controller.selectTrack(list.current, list.entries.last().key)
        pass(200)
        val selected = controller.ui.value.music
        assertEquals("t3", selected.current?.id)
        assertTrue(selected.playing)
        assertEquals("t2", link.sent("playback").last().getString("next_id"))
        controller.selectTrack(list.current, list.entries[1].key)
        pass(100)
        assertEquals("t3", controller.ui.value.music.current?.id)
        controller.music("previous")
        pass(200)
        assertEquals("t1", controller.ui.value.music.current?.id)
    }

    @Test
    fun powerOffSurvivesRestartAndLateCallbacks() {
        goOnline()
        controller.toggleMute()
        playSong()
        controller.power(false)
        idle()
        val afterOff = link.sent.size
        receive(ServerEvent.Music("play", Track("late", 2000, "http://bridge/media/late"), emptyList()))
        hooks.onOpen()
        controller.onHold()
        controller.onRelease()
        controller.video(true)
        controller.requestModels()
        controller.music("resume")
        controller.onPermissionsChanged()
        idle()
        assertFalse(link.isOnline)
        assertEquals(afterOff, link.sent.size)
        assertTrue(link.sent("location").last().getBoolean("off"))
        assertNull(controller.ui.value.music.current)
        assertEquals(Mode.IDLE, controller.ui.value.mode)
        assertFalse(controller.ui.value.powered)
        val restarted = VoiceController(context) { FakeLink(it).also { fresh -> link = fresh } }
        assertFalse(restarted.ui.value.powered)
        assertEquals(0, link.connections)
        restarted.power(true)
        assertEquals(1, link.connections)
        assertTrue(restarted.ui.value.powered)
        restarted.stopFromService()
    }

    @Test
    fun aSongPausedWhileItIsStillBeingPreparedIsNoLongerLoading() {
        goOnline()
        ShadowMediaPlayer.setMediaInfoProvider { ShadowMediaPlayer.MediaInfo(200_000, 5_000) }
        receive(ServerEvent.Music("play", Track("t1", 200_000, "http://bridge/media/t1"), emptyList()))
        pass(100)
        idle()
        assertTrue(controller.ui.value.music.loading)
        assertFalse(controller.ui.value.music.playing)
        controller.music("pause")
        pass(100)
        idle()
        assertFalse(controller.ui.value.music.loading)
        controller.music("resume")
        pass(100)
        idle()
        assertTrue(controller.ui.value.music.loading)
        controller.music("pause")
        pass(100)
        idle()
        assertFalse(controller.ui.value.music.loading)
        pass(6_000)
        idle()
        assertFalse(controller.ui.value.music.playing)
    }

    /** A song of the gateway, playing. */
    private fun playSong(): ShadowMediaPlayer {
        lateinit var song: ShadowMediaPlayer
        ShadowMediaPlayer.setCreateListener { _, shadow -> song = shadow }
        ShadowMediaPlayer.setMediaInfoProvider { ShadowMediaPlayer.MediaInfo(200_000, 0) }
        receive(ServerEvent.Music("play", Track("t1", 200_000, "http://bridge/media/t1"), emptyList()))
        pass(1_100)
        assertTrue(controller.ui.value.music.playing)
        return song
    }

    private fun pass(ms: Long) = shadowOf(controller.audioThread.looper).idleFor(Duration.ofMillis(ms))

    @Test
    fun theMusicGoesDownTheMomentHeHoldsTheScreenAndComesBackASecondAfterTheTurn() {
        goOnline()
        val song = playSong()
        controller.onHold()
        idle()
        assertEquals("before the microphone is open and before anyone is heard", 0.15f, song.leftVolume)
        pass(30_000)
        assertEquals("for as long as the turn lasts", 0.15f, song.leftVolume)
        answered()
        receive(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        pass(900)
        assertEquals(0.15f, song.leftVolume)
        pass(200)
        assertEquals(1f, song.leftVolume)
    }

    @Test
    fun unmutingLowersTheMusicTooAndMutingLeavesItAlone() {
        goOnline()
        val song = playSong()
        for (open in listOf({ controller.toggleMute() }, { receive(ServerEvent.ModeChanged(Mode.CONTINUOUS, "wake")) })) {
            open()
            idle()
            assertEquals(0.15f, song.leftVolume)
            pass(8_000)
            receive(ServerEvent.UserText("가사를 번역해 줘", 1)) // he was heard: his turn goes on
            idle()
            pass(8_000)
            assertEquals(0.15f, song.leftVolume)
            pass(2_100)
            assertEquals("a continuous conversation does not keep the song low for ever", 1f, song.leftVolume)
            controller.toggleMute()
            idle()
            assertEquals("he only wants to be left alone with it", 1f, song.leftVolume)
            answered()
            receive(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
            idle()
            pass(1_100)
        }
    }

    @Test
    fun theMusicGoesDownAgainWhenHeSpeaksLaterInAContinuousConversation() {
        goOnline()
        val song = playSong()
        var loudness: Short = 600 // the song in the microphone
        DuplexAudio.debugCapture = { Thread.sleep(2); ShortArray(2400) { loudness } }
        try {
            controller.toggleMute()
            answered()
            pass(10_100)
            Thread.sleep(300) // more than the two seconds of sound that teach the gate the song
            pass(300)
            assertEquals("the opening is over and only the song is heard", 1f, song.leftVolume)
            loudness = 12_000 // his voice over it
            val until = System.nanoTime() + 5_000_000_000
            while (song.leftVolume != 0.15f && System.nanoTime() < until) {
                Thread.sleep(10)
                pass(10)
            }
            assertEquals(0.15f, song.leftVolume)
        } finally {
            DuplexAudio.debugCapture = null
            receive(ServerEvent.ModeChanged(Mode.IDLE, "stop_phrase"))
            idle()
        }
    }

    @Test
    fun onlyAudibleSpeechTurnsDownTheSong() {
        goOnline()
        val song = playSong()
        val audio = org.robolectric.util.ReflectionHelpers.getField<DuplexAudio>(controller, "audio")
        org.robolectric.util.ReflectionHelpers.setField(audio, "voiceLevel", 1f)
        pass(500)
        assertEquals(0.25f, song.leftVolume)
        controller.nextVoiceMode() // a headset only, and there is none
        idle()
        assertEquals(1f, song.leftVolume)
        pass(500)
        assertEquals(1f, song.leftVolume)
        controller.nextVoiceMode() // muted
        controller.nextVoiceMode() // always
        idle()
        assertEquals(0.25f, song.leftVolume)
        controller.music("stop")
    }

    @Test
    fun aSongHeAskedForIsNotPlayedLow() {
        goOnline()
        controller.onHold()
        idle()
        letGo()
        val song = playSong() // the answer to his turn; checks the volume a second after it began
        receive(ServerEvent.UserText("노래 틀어 줘", 1)) // the corrected words come late
        idle()
        assertEquals(1f, song.leftVolume)
    }

    @Test
    fun aSongThatStartsWhileHeHoldsTheScreenStaysLowUntilThatTurnIsOver() {
        goOnline()
        controller.onHold()
        answered()
        val song = playSong() // he asked for it before, and is saying something new now
        assertEquals("not over his words", 0.15f, song.leftVolume)
        letGo()
        receive(ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        idle()
        pass(1_100)
        assertEquals(1f, song.leftVolume)
    }

    @Test
    fun aHoldKeepsThePhonesMicrophoneForOneRequestAndUnmutingAsksForTheEarphones() {
        val worn = android.bluetooth.BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET
        shadowOf(manager).addAvailableCommunicationDevice(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, worn), false)
        shadowOf(manager).setOutputDevices(listOf(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, worn)))
        goOnline()
        controller.onHold()
        idle()
        assertNull(manager.communicationDevice)
        assertEquals("bt_a2dp", link.sent("aecho").last().getString("output"))
        assertTrue("her voice is in his ears only", link.sent("aecho").last().getBoolean("aecho"))
        controller.toggleMute()
        pass(1_000)
        assertEquals(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, manager.communicationDevice?.type)
    }

    @Test
    fun theGatewayIsToldWhichMicrophoneAndOutputAreInUse() {
        goOnline()
        controller.onHold()
        idle()
        val told = link.sent("aecho").last()
        assertEquals("builtin_mic", told.getString("mic"))
        assertEquals("builtin_speaker", told.getString("output"))
    }

    @Test
    fun mediaButtonsUseLocalControlsWithoutGatewayMusicCommands() {
        goOnline()
        playSong()
        receive(
            ServerEvent.Music(
                "queue",
                null,
                listOf(Track("t2", 200_000, "http://bridge/media/t2"), Track("t3", 200_000, "http://bridge/media/t3")),
            ),
        )
        pass(100)
        val musicCommands = link.sent("music").size

        controller.media("pause")
        idle()
        assertFalse(controller.ui.value.music.playing)
        controller.media("play")
        idle()
        assertTrue(controller.ui.value.music.playing)
        controller.media("seek", 50_000)
        idle()
        assertEquals(50_000L, controller.ui.value.music.positionMs)
        controller.media("next")
        idle()
        assertEquals("t2", controller.ui.value.music.current?.id)
        controller.media("previous")
        idle()
        assertEquals("t1", controller.ui.value.music.current?.id)
        assertEquals("only a stop is told to the gateway", musicCommands, link.sent("music").size)
        controller.media("stop")
        idle()
        assertNull(controller.ui.value.music.current)
        assertEquals("stop", link.sent("music").drop(musicCommands).single().getString("action"))
    }

    @Test
    fun seekingASongThatStillLoadsDoesNotSkipIt() {
        goOnline()
        ShadowMediaPlayer.setMediaInfoProvider { ShadowMediaPlayer.MediaInfo(200_000, 1_000) }
        val first = Track("t1", 200_000, "http://bridge/media/t1")
        receive(ServerEvent.Music("play", first, listOf(first, Track("t2", 200_000, "http://bridge/media/t2"))))
        idle()
        controller.media("seek", 50_000)
        idle()
        assertEquals("a player that loads is not asked to seek", 0L, controller.ui.value.music.positionMs)
        pass(1_500)
        assertEquals("t1", controller.ui.value.music.current?.id)
        assertTrue(controller.ui.value.music.playing)
    }

    private fun idleMain() = shadowOf(android.os.Looper.getMainLooper()).idle()

    /** The service as it stands while a song of the gateway plays. */
    private fun withMusicService(test: (VelodyService) -> Unit) {
        CapturingMediaSession.reset()
        io.github.yhzion.velody.VelodyRuntime.instance = controller
        var serviceController: org.robolectric.android.controller.ServiceController<VelodyService>? = null
        try {
            goOnline()
            drainStarted()
            playSong()
            val built = Robolectric.buildService(VelodyService::class.java, app.nextStartedService)
                .create().startCommand(0, 1)
            serviceController = built
            idleMain()
            test(built.get())
        } finally {
            serviceController?.destroy()
            io.github.yhzion.velody.VelodyRuntime.instance = null
        }
    }

    @Config(sdk = [34], shadows = [Canceller::class, EffectSwitch::class, CapturingMediaSession::class])
    @Test
    fun musicServicePublishesMediaSessionAndTransportNotification() = withMusicService { service ->
        val token = checkNotNull(service.mediaSession).sessionToken
        assertTrue(checkNotNull(service.mediaSession).isActive)
        val metadata = checkNotNull(CapturingMediaSession.metadataByToken[token])
        assertEquals("t1", metadata.getString(android.media.MediaMetadata.METADATA_KEY_MEDIA_ID))
        assertEquals(
            listOf("Previous", "Pause", "Next", "Stop"),
            shadowOf(service).lastForegroundNotification.actions.map { it.title.toString() },
        )
        assertEquals(
            "the media controls replace the notification and must keep its Stop",
            listOf("Stop"),
            checkNotNull(CapturingMediaSession.playbackStateByToken[token]).customActions.map { it.name.toString() },
        )

        controller.media("pause")
        idle()
        idleMain()
        assertEquals(
            android.media.session.PlaybackState.STATE_PAUSED,
            checkNotNull(CapturingMediaSession.playbackStateByToken[token]).state,
        )
    }

    @Config(sdk = [34], shadows = [Canceller::class, EffectSwitch::class, CapturingMediaSession::class])
    @Test
    fun aSeekAndAPauseAreToldToWhoeverShowsThePosition() = withMusicService { service ->
        fun published() = checkNotNull(CapturingMediaSession.playbackStateByToken[checkNotNull(service.mediaSession).sessionToken])
        pass(1_100)
        idleMain()
        controller.media("seek", 50_000)
        idle()
        idleMain()
        assertEquals(50_000L, published().position)
        assertEquals(android.media.session.PlaybackState.STATE_PLAYING, published().state)
        assertEquals(1f, published().playbackSpeed)

        controller.media("pause")
        idle()
        idleMain()
        assertEquals(android.media.session.PlaybackState.STATE_PAUSED, published().state)
        assertEquals(0f, published().playbackSpeed)
    }

    @Test
    fun theStopOfTheNotificationLeavesNoNotificationOfTheSongBehind() = withMusicService { service ->
        service.onStartCommand(Intent(context, VelodyService::class.java).setAction("io.github.yhzion.velody.STOP"), 0, 2)
        idle()
        idleMain()
        assertNull(shadowOf(context.getSystemService(NotificationManager::class.java)).getNotification(1001))
    }

    @Test
    fun theEndOfTheSongTakesTheSessionAndTheNotificationAway() = withMusicService { service ->
        service.stopForeground(android.app.Service.STOP_FOREGROUND_REMOVE) // as the system does on the stop
        controller.media("stop") // and the song's last word reaches a service that has not been destroyed yet
        idle()
        idleMain()
        assertNull(service.mediaSession)
        service.onDestroy()
        assertNull(shadowOf(context.getSystemService(NotificationManager::class.java)).getNotification(1001))
    }

    /** A session without a song would take the car's keys from the music app he had paused. */
    @Test
    fun withoutASongThereIsNoSessionAndALateButtonLeavesNothingBehind() {
        io.github.yhzion.velody.VelodyRuntime.instance = controller
        try {
            goOnline()
            controller.toggleMute()
            val talking = Robolectric.buildService(VelodyService::class.java, app.nextStartedService).create().startCommand(0, 1)
            assertNull(talking.get().mediaSession)
            talking.destroy()
            val button = Intent(context, VelodyService::class.java)
                .setAction("io.github.yhzion.velody.MEDIA").putExtra("mediaAction", "next")
            val late = Robolectric.buildService(VelodyService::class.java, button).create().startCommand(0, 1)
            assertTrue(shadowOf(late.get()).isStoppedBySelf)
            late.destroy()
        } finally {
            io.github.yhzion.velody.VelodyRuntime.instance = null
        }
    }

    @Test
    fun aStopDuringATaskLeavesNoSongInTheShade() = withMusicService { service ->
        val silent = followTask()
        try {
            waitFor("the task is followed") { controller.tasks.panel.value?.active == true }
            drainStarted()
            service.onStartCommand(Intent(context, VelodyService::class.java).setAction("io.github.yhzion.velody.STOP"), 0, 2)
            service.onStartCommand(app.nextStartedService, 0, 3) // it arrives before the player has stopped
            idle()
            idleMain()
            val shown = shadowOf(context.getSystemService(NotificationManager::class.java)).getNotification(1001)
            assertEquals("Velody is following an Android task", shown.extras.getCharSequence(Notification.EXTRA_TITLE).toString())
        } finally {
            silent.close()
        }
    }

    private fun settle() {
        idle()
        pass(1_100)
        idleMain()
    }

    /** What a car, a headset and the shade send, through the service's own doors. */
    @Config(sdk = [34], shadows = [Canceller::class, EffectSwitch::class, CapturingMediaSession::class])
    @Test
    fun theKeysOfACarAndTheButtonsOfTheShadeSteerThePlayer() = withMusicService { service ->
        val manager = shadowOf(context.getSystemService(NotificationManager::class.java))
        val first = Track("t1", 200_000, "http://bridge/media/t1")
        receive(ServerEvent.Music("play", first, listOf(first, Track("t2", 200_000, "http://bridge/media/t2"))))
        settle()
        fun now() = controller.ui.value.music
        fun press(callback: android.media.session.MediaSession.Callback.() -> Unit) {
            service.mediaCallback.callback()
            settle()
        }
        fun shade(title: String) {
            val action = manager.getNotification(1001).actions.single { it.title.toString() == title }
            service.onStartCommand(shadowOf(action.actionIntent).savedIntent, 0, 2)
            settle()
        }

        // Android hands a key on only when the state says the action is there.
        val offered = checkNotNull(CapturingMediaSession.playbackStateByToken[checkNotNull(service.mediaSession).sessionToken]).actions
        for (action in listOf(
            android.media.session.PlaybackState.ACTION_PLAY_PAUSE,
            android.media.session.PlaybackState.ACTION_SKIP_TO_NEXT,
            android.media.session.PlaybackState.ACTION_SKIP_TO_PREVIOUS,
        )) {
            assertTrue("action $action", offered and action != 0L)
        }
        press { onSkipToNext() }
        assertEquals("t2", now().current?.id)
        press { onSkipToPrevious() }
        assertEquals("t1", now().current?.id)
        press { onPause() }
        assertFalse(now().playing)
        press { onPlay() }
        assertTrue(now().playing)
        val busy = CountDownLatch(1)
        controller.audioThread.handler.post { busy.await(5, TimeUnit.SECONDS) } // both presses wait for the audio thread
        press {
            onFastForward()
            onFastForward() // before the first one is heard of
            busy.countDown()
        }
        assertTrue("two presses add up: ${now().positionMs}", now().positionMs >= 20_000)
        shade("Next")
        assertEquals("t2", now().current?.id)
        shade("Pause")
        assertFalse(now().playing)
        shade("Play")
        assertTrue(now().playing)
        shade("Previous")
        assertEquals("t1", now().current?.id)
        drainStarted()
        service.mediaCallback.onCustomAction("io.github.yhzion.velody.STOP", null)
        assertEquals("io.github.yhzion.velody.STOP", app.nextStartedService.action)
        press { onStop() }
        assertNull(now().current)
    }

    /** Once another player has the sound, the car's keys are its own, even after Velody speaks again. */
    @Test
    fun aSongThatLostItsPlaceToAnotherPlayerHasNoSessionUntilItIsAskedFor() = withMusicService { service ->
        val audio = shadowOf(context.getSystemService(AudioManager::class.java))
        fun focus(change: Int) {
            audio.lastAudioFocusRequest.listener.onAudioFocusChange(change)
            settle()
        }
        focus(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
        assertNotNull("a call keeps the keys for after it", service.mediaSession)
        focus(AudioManager.AUDIOFOCUS_GAIN)
        controller.media("pause") // he pauses, then starts the other player
        settle()
        focus(AudioManager.AUDIOFOCUS_LOSS)
        assertNull(service.mediaSession)

        val actions = shadowOf(context.getSystemService(NotificationManager::class.java)).getNotification(1001).actions
        service.onStartCommand(shadowOf(actions.single { it.title.toString() == "Play" }.actionIntent).savedIntent, 0, 2)
        settle()
        assertTrue(controller.ui.value.music.playing)
        assertNotNull(service.mediaSession)
    }

    /** A headset's one button asks Android to pause only what says it plays. */
    @Config(sdk = [34], shadows = [Canceller::class, EffectSwitch::class, CapturingMediaSession::class])
    @Test
    fun aSongStillOnItsWaySaysItPlaysAndCanBeStopped() = withMusicService { service ->
        ShadowMediaPlayer.setMediaInfoProvider { ShadowMediaPlayer.MediaInfo(200_000, 5_000) }
        receive(ServerEvent.Music("play", Track("t9", 200_000, "http://bridge/media/t9"), emptyList()))
        idle()
        idleMain()
        fun published() = checkNotNull(CapturingMediaSession.playbackStateByToken[checkNotNull(service.mediaSession).sessionToken])
        assertEquals(android.media.session.PlaybackState.STATE_PLAYING, published().state)
        assertEquals("nothing moves yet", 0f, published().playbackSpeed)
        service.mediaCallback.onPause()
        idle()
        idleMain()
        assertEquals(android.media.session.PlaybackState.STATE_PAUSED, published().state)
        pass(6_000)
        assertEquals("t9", controller.ui.value.music.current?.id)
        assertFalse(controller.ui.value.music.playing)
    }

    @Config(sdk = [34], shadows = [Canceller::class, EffectSwitch::class, CapturingMediaSession::class])
    @Test
    fun theCoverIsShownWhenItComesAndASongWithoutOneIsSteeredTheSame() {
        val png = java.util.Base64.getDecoder().decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhWpwjQAAAABJRU5ErkJggg==",
        )
        val server = com.sun.net.httpserver.HttpServer.create(java.net.InetSocketAddress("127.0.0.1", 0), 0)
        server.createContext("/cover") { exchange ->
            exchange.sendResponseHeaders(200, png.size.toLong())
            exchange.responseBody.use { it.write(png) }
        }
        server.start()
        try {
            val base = "http://127.0.0.1:${server.address.port}"
            withMusicService { service ->
                fun shown() = CapturingMediaSession.metadataByToken[checkNotNull(service.mediaSession).sessionToken]
                fun play(id: String, cover: String) {
                    val song = Track(id, 200_000, "http://bridge/media/$id", title = "Song $id", artist = "Singer", thumbnail = cover)
                    receive(ServerEvent.Music("play", song, emptyList()))
                    pass(1_100)
                    idleMain()
                }
                play("t2", "$base/cover")
                assertEquals("Song t2", shown()?.getString(android.media.MediaMetadata.METADATA_KEY_TITLE))
                assertEquals("Singer", shown()?.getString(android.media.MediaMetadata.METADATA_KEY_ARTIST))
                waitFor("the cover is published") {
                    idleMain()
                    shown()?.getBitmap(android.media.MediaMetadata.METADATA_KEY_ALBUM_ART) != null
                }
                play("t3", "$base/gone")
                assertEquals("t3", shown()?.getString(android.media.MediaMetadata.METADATA_KEY_MEDIA_ID))
                assertNull(shown()?.getBitmap(android.media.MediaMetadata.METADATA_KEY_ALBUM_ART))
                assertTrue(checkNotNull(service.mediaSession).isActive)
            }
        } finally {
            server.stop(0)
        }
    }
}
