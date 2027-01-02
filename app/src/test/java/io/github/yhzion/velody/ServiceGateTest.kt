package io.github.yhzion.velody

import android.Manifest
import android.app.Application
import android.app.Notification
import android.content.Context
import android.content.Intent
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import io.github.yhzion.velody.tasks.PhoneFinal
import io.github.yhzion.velody.tasks.PhoneOwnerRecognizer
import io.github.yhzion.velody.voice.AudioMath
import io.github.yhzion.velody.voice.Canceller
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.EffectSwitch
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.PhoneToolMode
import io.github.yhzion.velody.voice.ServerEvent
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceLink
import io.github.yhzion.velody.voice.VoiceLinkHooks
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowAudioRecord

class ServiceGateTest {
    @Test
    fun `only the current command can allow a dispatch and stopping revokes it`() {
        val gate = ServiceGate()
        gate.open()
        val old = checkNotNull(gate.request)
        assertFalse(gate.close())
        gate.open()
        val next = checkNotNull(gate.request)
        assertTrue(gate.enter(old.id))
        assertFalse(old.ready)
        assertFalse(next.ready)
        gate.failed(old.id)
        assertTrue(gate.enter(next.id))
        assertTrue(next.ready)
        assertTrue(gate.close())
        assertFalse(next.ready)
    }

    @Test
    fun `a refused update leaves an existing service stoppable but cannot give out its grant`() {
        val gate = ServiceGate()
        gate.open()
        val running = checkNotNull(gate.request)
        gate.enter()
        assertTrue(running.ready)
        val wasShown = gate.open()
        val update = checkNotNull(gate.request)
        gate.refused(wasShown)
        assertFalse(running.ready)
        assertFalse(update.ready)
        assertTrue(gate.close())
    }

    @Test
    fun `late promotion makes a timed out start stoppable but does not give permission`() {
        val gate = ServiceGate()
        gate.open()
        val start = checkNotNull(gate.request)
        start.expire()
        assertTrue(gate.enter(start.id))
        assertFalse(start.ready)
        assertTrue(gate.close())
    }

    @Test
    fun `a service called off while it is still starting is never stopped from outside`() {
        val gate = ServiceGate()
        gate.open()
        assertFalse("two quick taps", gate.close())
        assertFalse("it leaves by itself", gate.enter())

        gate.open()
        assertTrue(gate.enter())
        assertTrue("once it is there it can be stopped", gate.close())

        gate.open()
        assertFalse("the next one is starting again", gate.close())
        gate.open()
        assertTrue("wanted again before it came", gate.enter())
        assertTrue(gate.close())

        gate.open()
        assertTrue(gate.enter())
        assertTrue("it is there and gets another purpose", gate.open())
        assertFalse("that start is still on its way", gate.close())
        assertFalse(gate.enter())

        gate.open()
        assertTrue(gate.enter())
        gate.refused(gate.open())
        assertTrue("the start was not taken: it can be stopped as before", gate.close())
    }
}

/** Real controller, recorder path and local file read. Only the gateway, PCM source and
 * owner evidence are synthetic. A fresh hold is the positive control for each interruption. */
internal class PhoneSession : VoiceLink, AutoCloseable {
    val app = ApplicationProvider.getApplicationContext<Application>()
    val secret = "privateReadMarker"
    private val file = app.getFileStreamPath("local.txt")
    private val sampled = AtomicInteger()
    private val finished = AtomicInteger()
    private val frames = CopyOnWriteArrayList<JSONObject>()
    private lateinit var hooks: VoiceLinkHooks
    private var generation = 0L
    override var isOnline = false
    override val origin get() = if (isOnline) generation else 0L
    override fun connect(host: String, token: String) = Unit
    override fun disconnect() { isOnline = false }
    private val packets = AtomicInteger()
    override fun sendBinary(bytes: ByteArray): Boolean {
        if (bytes.any { it != 0.toByte() }) packets.incrementAndGet()
        return isOnline
    }
    override fun sendText(text: String): Boolean {
        frames.add(JSONObject(text))
        return isOnline
    }

    @Volatile private var verified = true
    @Volatile private var ordinary = false
    private var lastRequest: String? = null
    private val verifier = object : PhoneOwnerRecognizer {
        override fun available() = verified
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
                val text = if (ordinary) "웹에서 서울 날씨 알려 줘" else "앱 전용 파일 local.txt 읽어 줘"
                PhoneFinal(text, PhoneFinal.Source.OWNER_HOLD, it, it)
            }
            override fun close() { finished.incrementAndGet() }
        }
    }
    val controller: VoiceController
    init {
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        // No stage URL or real voice endpoint in this test.
        app.getSharedPreferences(VoiceController.PREFS, Context.MODE_PRIVATE).edit()
            .putString("server_host", "invalid host").putString("token", "test-owner").apply()
        file.writeText(secret)
        ShadowAudioRecord.setSource(object : ShadowAudioRecord.AudioRecordSource {
            override fun readInShortArray(dest: ShortArray, offset: Int, size: Int, blocking: Boolean): Int {
                // Each read represents 100 ms, not 10 ms. Don't overrun the bounded owner
                // queue during cold startup: a dropped chunk correctly invalidates the hold.
                Thread.sleep(size * 1000L / AudioMath.SAMPLE_RATE)
                dest.fill(5000, offset, offset + size)
                return size
            }
        })
        controller = VoiceController(app, verifier) { hooks = it; this }
        reconnect()
    }

    fun reconnect() {
        if (isOnline) {
            disconnect()
            hooks.onConnection(Connection.OFFLINE)
        }
        generation++
        isOnline = true
        hooks.onConnection(Connection.ONLINE)
        hooks.onEvent(origin, ServerEvent.Welcome("session", "test", emptyList(), origin = origin, androidTools = true))
        hooks.onOpen()
        assertTrue(frames.last { it.optString("type") == "hello" }.getBoolean("android_tools"))
    }

    fun question(done: Boolean) = hooks.onEvent(origin, ServerEvent.Question("q", "Other question", emptyList(), done))

    private fun until(message: String, condition: () -> Boolean) {
        val end = System.nanoTime() + 5_000_000_000L
        while (!condition() && System.nanoTime() < end) {
            shadowOf(controller.audioThread.looper).idleFor(Duration.ofMillis(40))
            Thread.sleep(5)
        }
        if (!condition()) {
            val ui = controller.ui.value
            throw AssertionError("$message: heard=${ui.heardNow}, mode=${ui.mode}, hearing=${ui.hearing}, " +
                "packets=${packets.get()}, closed=${finished.get()}, eligible=${controller.tasks.canCapturePhone()}")
        }
    }

    fun capture(down: () -> Unit = controller::onHold, up: () -> Unit = controller::onRelease, cancelled: Boolean = false) {
        val start = frames.size
        val samples = sampled.get()
        val closed = finished.get()
        fun releases() = frames.count { it.optString("type") == "release" }
        val before = releases()
        val lock = checkNotNull(app.getSystemService(android.app.KeyguardManager::class.java))
        val power = checkNotNull(app.getSystemService(android.os.PowerManager::class.java))
        assertTrue(power.isInteractive)
        assertFalse(lock.isKeyguardLocked || lock.isDeviceLocked)
        assertTrue("focused owner, private route and live phone link", controller.tasks.canCapturePhone())
        down()
        hooks.onEvent(origin, ServerEvent.ModeChanged(Mode.TAP, "orb_hold"))
        until("verifier received microphone audio") { sampled.get() > samples }
        if (ordinary) assertEquals("classify before sending any audio", 0, packets.get())
        up()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300))
        until("capture closed and release delivered") { finished.get() > closed && releases() > before }
        assertEquals(before + 1, releases())
        val requests = frames.drop(start).filter { it.optString("type") == "phone_request" }
        if (ordinary) {
            assertTrue(frames.drop(start).none { it.optString("type").startsWith("phone_") })
            assertTrue("only a fresh ordinary utterance reaches the planner", packets.get() > 0)
        } else {
            if (cancelled) assertTrue(requests.isEmpty()) else assertEquals(1, requests.size)
            assertEquals("no private microphone recording goes to the planner", 0, packets.get())
        }
        lastRequest = requests.singleOrNull()?.getString("id")
    }

    fun startSupport() = hooks.onEvent(origin, ServerEvent.ModeChanged(Mode.CONTINUOUS, "support"))

    fun endTurn() {
        hooks.onEvent(origin, ServerEvent.ModeChanged(Mode.IDLE, "turn_end"))
        shadowOf(controller.audioThread.looper).idle()
        assertEquals(Mode.IDLE, controller.ui.value.mode)
    }

    fun loseVerifierDuringOffer() {
        val id = requireNotNull(lastRequest)
        verified = false
        hooks.onEvent(origin, ServerEvent.PhoneToolOffer(id, "lost", PhoneToolMode.READ, origin))
        assertTrue("the negotiated voice link must stay online", isOnline)
        assertFalse(controller.tasks.canCapturePhone())
        val refusal = frames.filter { it.optString("id") == id && it.optString("type") != "phone_request" }.single()
        assertEquals("phone_approval", refusal.getString("type"))
        assertEquals("revoked", refusal.getString("authorization"))
        assertEquals("lost", refusal.getString("nonce"))
        assertEquals(0, packets.get())
        verified = true
        val before = frames.size
        hooks.onEvent(origin, ServerEvent.PhoneToolOffer(id, "late", PhoneToolMode.READ, origin))
        val late = frames.drop(before).single { it.optString("id") == id }
        assertEquals("phone_approval", late.getString("type"))
        assertEquals("late", late.getString("nonce"))
        assertEquals("revoked", late.getString("authorization"))
        assertEquals(0, packets.get())
        assertTrue(frames.none { secret in it.toString() || file.name in it.toString() })
    }

    fun loseVerifierBeforeMatchingOffer() {
        verified = false
        hooks.onEvent(origin, ServerEvent.PhoneToolOffer("other", "unrelated", PhoneToolMode.READ, origin))
        verified = true
        assertTrue(isOnline)
        assertEquals("revoked", frames.single { it.optString("id") == "other" }.getString("authorization"))
        offer("delayed")
        assertEquals(0, packets.get())
    }

    fun ordinaryHold() {
        until("previous decision retired") { controller.tasks.canCapturePhone() }
        ordinary = true
        try { capture() } finally { ordinary = false }
    }

    fun offer(id: String, accepted: Boolean = false) {
        val decision = lastRequest ?: id
        if (accepted) checkNotNull(lastRequest)
        hooks.onEvent(origin, ServerEvent.PhoneToolOffer(decision, "nonce-$id", PhoneToolMode.READ, origin))
        if (accepted) until("secure result published") { controller.tasks.lookupAnswer.value == secret }
        val responses = frames.filter { it.optString("id") == decision && it.optString("type") != "phone_request" }
        if (accepted) {
            assertEquals(listOf("phone_ready", "phone_completion"), responses.map { it.getString("type") })
            assertEquals("verified", responses.last().getString("result"))
        } else {
            assertEquals("revoked", responses.single().getString("authorization"))
            assertNull(controller.tasks.lookupAnswer.value)
        }
        assertFalse(frames.any { secret in it.toString() || file.name in it.toString() })
    }

    override fun close() {
        controller.power(false)
        shadowOf(controller.audioThread.looper).idle()
        ShadowAudioRecord.clearSource()
        file.delete()
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [Canceller::class, EffectSwitch::class])
class PhoneServiceTest {
    @Test fun conversationSupportCancelsThePendingPrivateRequest() {
        PhoneSession().use { phone ->
            phone.controller.tasks.foreground(1, true)
            phone.controller.setLookupSurfaceReady(1, true)
            phone.capture()
            phone.startSupport()
            assertEquals(Mode.CONTINUOUS, phone.controller.ui.value.mode)
            phone.offer("support")
        }
    }

    @Test fun normalTurnAndMicrophoneServiceStopKeepOnlyTheTimedAnswer() {
        PhoneSession().use { phone ->
            VelodyRuntime.instance = phone.controller
            try {
                val tasks = phone.controller.tasks
                tasks.foreground(1, true)
                phone.controller.setLookupSurfaceReady(1, true)
                phone.capture()
                val service = Robolectric.buildService(VelodyService::class.java, shadowOf(phone.app).nextStartedService)
                    .create().startCommand(0, 1)
                phone.offer("turn", accepted = true)
                phone.endTurn()
                assertNull(VelodyService.request)
                service.destroy()
                assertTrue(tasks.lookupVisible(1, phone.secret))
                phone.controller.stopFromService()
                assertNull(tasks.lookupAnswer.value)
            } finally {
                VelodyRuntime.instance = null
            }
        }
    }

    @Test fun aVerifierOutageInvalidatesTheRecordingEvenIfTheMatchingOfferComesLater() {
        PhoneSession().use { phone ->
            phone.controller.tasks.foreground(1, true)
            phone.controller.setLookupSurfaceReady(1, true)
            phone.capture()
            phone.loseVerifierBeforeMatchingOffer()
        }
    }

    @Test fun verifierLossRevokesOnlyTheRequestAndKeepsTheConversation() {
        PhoneSession().use { phone ->
            val tasks = phone.controller.tasks
            tasks.foreground(1, true)
            phone.controller.setLookupSurfaceReady(1, true)
            val session = phone.origin
            phone.capture()
            phone.loseVerifierDuringOffer()
            assertTrue(phone.isOnline)
            assertEquals(session, phone.origin)
            assertNull(tasks.lookupAnswer.value)
            phone.endTurn()
            phone.capture()
            phone.offer("replacement", accepted = true)
            assertEquals(session, phone.origin)
            tasks.cancelPhone()
            phone.endTurn()
            phone.ordinaryHold()
            assertEquals(session, phone.origin)
        }
    }

    @Test fun serviceLossDiscardsOwnerAudioAndTheNotificationNeverCarriesThePrivateResult() {
        PhoneSession().use { phone ->
            VelodyRuntime.instance = phone.controller
            try {
                phone.controller.tasks.foreground(1, true)
                phone.controller.setLookupSurfaceReady(1, true)
                phone.capture()
                val service = Robolectric.buildService(VelodyService::class.java, shadowOf(phone.app).nextStartedService)
                    .create().startCommand(0, 1)
                service.get().onTaskRemoved(Intent())
                phone.offer("removed")
                phone.capture()
                service.destroy()
                phone.offer("destroyed")
                VelodyService.start(phone.app, listening = true, songOn = false, navigating = false)
                val next = Robolectric.buildService(VelodyService::class.java, shadowOf(phone.app).nextStartedService)
                    .create().startCommand(0, 2)
                try {
                    phone.capture()
                    phone.offer("new", accepted = true)
                    // Build the notification while the answer is actually on screen.
                    VelodyService.start(phone.app, listening = true, songOn = false, navigating = false)
                    next.get().onStartCommand(shadowOf(phone.app).nextStartedService, 0, 3)
                    val notice = shadowOf(next.get()).lastForegroundNotification
                    assertEquals("Talking with Velody", notice.extras.getCharSequence(Notification.EXTRA_TITLE))
                    assertFalse(notice.extras.toString().contains(phone.secret))
                    checkNotNull(notice.actions.single().actionIntent).send()
                    next.get().onStartCommand(shadowOf(phone.app).nextStartedService, 0, 4)
                    assertNull(phone.controller.tasks.lookupAnswer.value)
                } finally {
                    next.destroy()
                }
            } finally {
                VelodyRuntime.instance = null
            }
        }
    }
}
