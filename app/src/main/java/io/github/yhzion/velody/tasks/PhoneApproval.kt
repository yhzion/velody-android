package io.github.yhzion.velody.tasks

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.os.Bundle
import android.os.SystemClock
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import android.speech.tts.Voice
import io.github.yhzion.velody.voice.PhoneToolApproval
import io.github.yhzion.velody.voice.PhoneToolMode
import io.github.yhzion.velody.voice.PhoneToolResult
import io.github.yhzion.velody.voice.ServerEvent.PhoneToolOffer
import io.github.yhzion.velody.voice.WireCodec
import java.util.Locale
import java.util.UUID
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.coroutineScope

/** Only the local owner verifier may issue a final. Neither a gateway transcript nor
 * the existence of an open recorder proves who spoke or who was addressed. */
internal class PhoneFinal(
    val original: String,
    val source: Source,
    val began: Long,
    val ended: Long,
) {
    enum class Source { OWNER_HOLD, OWNER_WAKE, UNVERIFIED }
    val command by lazy { PhoneCommandParser.parse(original) }
    fun eligible(since: Long, now: Long) = source != Source.UNVERIFIED && began >= since &&
        ended in began..now && WireCodec.taskText(original)
}

/** Session-local resource. A final can only refer to samples pushed to this instance.
 * Closing discards all outstanding VAD and recognition work; never share across prompts. */
internal interface PhoneListener {
    fun push(samples: ShortArray, count: Int)
    fun close()
}

/** The request is taken once from the matching local capture, never from the offer.
 * prepare resolves one target and checks all grants; current rechecks those same bindings.
 * The executor is bound to that resolution, not a fresh search by name. */
internal interface PhoneRuntime {
    fun available(): Boolean
    /** Changes whenever an owner-verifier outage is observed. */
    fun verificationEpoch(): Long = 0L
    fun takeOriginal(offer: PhoneToolOffer): PhoneFinal?
    suspend fun prepare(command: PhoneCommand): Preparation?
    fun listen(final: (PhoneFinal) -> Unit): PhoneListener?
    fun localResult(result: ToolResult)

    sealed interface Preparation
    class Prepared(
        val command: PhoneCommand,
        val current: () -> Boolean,
        val callSlot: Int? = null,
        val executor: PhoneToolExecutor,
    ) : Preparation

    // Only fixed local explanations may cross from a failed resolver to the secure display.
    enum class Refusal(val text: String) : Preparation {
        AMBIGUOUS("대상을 하나로 정할 수 없어요. 대상을 다시 지정해 주세요."),
        SDK("이 안드로이드 버전에서는 지원하지 않아요."),
        SCHEDULE("이 앱에는 알람이나 타이머가 울릴 때 처리할 수신기가 없어요."),
        PROVIDER("이 앱에 연결된 자료 제공자가 없어요."),
        ACCOUNT("이 앱에 계정을 관리할 인증 서비스가 없어요."),
        CALL("일반 전화를 걸려면 전화 권한과 발신 가능한 회선, 긴급 번호가 아닌 대상 번호를 확인해야 해요."),
        SMS("문자를 보내려면 문자 전송 권한과 사용 가능한 회선, 수신 번호를 확인해야 해요."),
        CONTROL("이 앱에 연결된 조명 제어 서비스가 없어요."),
        WIDGET("이 앱에서 갱신할 수 있는 위젯을 찾지 못했어요."),
        LISTENER("알림 접근이 허용된 서비스에 연결할 수 없어요."),
        FUNCTION("실행 권한이 있는 앱 함수를 확인할 수 없어요."),
        UNAVAILABLE("필요한 권한이나 작업 대상을 확인할 수 없어 실행하지 않았어요."),
    }
}

internal interface PhonePrompt {
    /** True only on audible playback completion of this exact utterance. */
    suspend fun play(utterance: String, text: String): Boolean
    fun valid(): Boolean
    fun stop()
}

internal interface PhoneAudio {
    fun protect(): Boolean
    suspend fun clearEcho(): Boolean
    fun listen(listener: PhoneListener): Boolean
    fun release()
}

/** Fast ownership and route guards use TaskControl's monitor. Provider checks, prompt
 * lifecycle, transport and executor work run on IO without that monitor held. No pending
 * proposal, recognition callback, or consent is transferable to another decision. */
internal class PhoneApproval(
    private val lock: Any,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val timers: CoroutineDispatcher,
    private val elapsed: () -> Long,
    private val live: (Long) -> Boolean,
    private val device: () -> String,
    private val privateHost: () -> Boolean,
    private val send: (Long, String) -> Boolean,
    private val runtime: PhoneRuntime?,
    private val audio: PhoneAudio?,
    private val prompt: (() -> PhonePrompt)?,
    private val refused: (PhoneRuntime.Refusal) -> Unit,
) {
    enum class State { OFFERED, SPEAKING, LISTENING, CONSUMED, REVOKED }

    private class Execution(val until: Long) {
        val sent = CompletableDeferred<Boolean>()
    }

    private class Decision(
        val offer: PhoneToolOffer, val device: String, val command: PhoneCommand, val verifierEpoch: Long, now: Long,
    ) {
        val utterance = "${offer.nonce}:${UUID.randomUUID()}"
        var state = State.OFFERED
        var expires = now + 120_000
        var opened = 0L
        @Volatile var bound: PhoneRuntime.Prepared? = null
        @Volatile var speech: PhonePrompt? = null
        @Volatile var protected = false
        @Volatile var listener: PhoneListener? = null
        @Volatile var received = false
        var execution: Execution? = null
        var worker: Job? = null
        var guard: Job? = null
        var dispatched = false
        var terminalNotified = false
    }

    private val reserved = mutableSetOf<String>() // As on the gateway, never evict a replay reservation.
    private val resources = Mutex()
    private var resourceTail: Job? = null
    @Volatile private var active: Decision? = null
    private var retiring = 0
    val busy get() = synchronized(lock) { active != null || retiring > 0 }
    val state get() = synchronized(lock) { active?.state ?: State.REVOKED }

    /** Only cheap ownership/route checks belong here. In particular, prepared.current()
     * and PhonePrompt.valid() can call provider code and must be evaluated on IO. */
    private fun accepts(d: Decision): Boolean = try {
        val runtime = runtime ?: return false
        active === d && d.state != State.REVOKED && live(d.offer.origin) &&
            device() == d.device && privateHost() && runtime.available() && privateHost() &&
            runtime.verificationEpoch() == d.verifierEpoch &&
            elapsed() < d.expires && device() == d.device && live(d.offer.origin)
    } catch (_: Exception) {
        false
    }

    /** Run the slow binding/prompt checks outside the TaskControl monitor. The caller
     * rechecks accepts afterwards, so a revocation during either call wins. */
    private fun slowAccepts(d: Decision): Boolean {
        val snapshot = synchronized(lock) {
            if (active !== d || d.dispatched) null else d.bound to d.speech
        } ?: return false
        val (bound, speech) = snapshot
        return try {
            (bound == null || bound.current() != false) && (speech?.valid() != false)
        } catch (_: Exception) {
            false
        }
    }

    private fun checkCurrent(d: Decision): Boolean = synchronized(lock) {
        if (accepts(d)) true else {
            revoke(d)
            false
        }
    }

    private fun refuse(event: PhoneToolOffer): PhoneToolResult {
        if (live(event.origin)) send(event.origin, WireCodec.phoneToolApproval(event.id, event.nonce, PhoneToolApproval.REVOKED))
        return PhoneToolResult.UNAVAILABLE
    }

    fun offer(event: PhoneToolOffer): PhoneToolResult? {
        var refusal: PhoneToolOffer? = null
        synchronized(lock) {
            if (event.id.length !in 1..64 || event.nonce.length !in 1..64 ||
                event.id.any { it !in '!'..'~' } || event.nonce.any { it !in '!'..'~' }) return null
            if (!live(event.origin)) return null
            // Ignore only a retransmission of a still valid decision. Retire through the
            // original decision so cancellation cannot overtake an in-flight approval.
            val pending = active
            if (pending != null && pending.offer.origin == event.origin &&
                pending.offer.id == event.id && pending.offer.nonce == event.nonce
            ) {
                if (pending.offer.mode == event.mode && accepts(pending)) return null
                revoke(pending)
                return PhoneToolResult.UNAVAILABLE
            }
            // Only an exact retransmission of the current offer can safely go unanswered.
            // After a gateway restart, however, its replay registry may be younger than ours.
            if (event.id in reserved || event.nonce in reserved || reserved.size > 65_534) {
                active?.let { if (!accepts(it)) revoke(it) }
                refusal = event
            } else {
                reserved.add(event.id)
                reserved.add(event.nonce)
                revoke()
                val now = elapsed()
                val owner = device()
                val epoch = runtime?.verificationEpoch() ?: 0L
                val command = try {
                    val request = runtime?.takeOriginal(event)
                    if (request != null && owner.isNotBlank() && runtime != null && runtime.available() &&
                        privateHost() && runtime.verificationEpoch() == epoch &&
                        request.eligible(now - 30_000, now)
                    ) request.command else null
                } catch (_: Exception) {
                    null
                }
                val expected = if (event.mode == PhoneToolMode.READ) PhoneTool.Mode.R else PhoneTool.Mode.W
                if (runtime == null || command == null || command.tool.mode != expected || !live(event.origin)) {
                    refusal = event
                } else {
                    val d = Decision(event, owner, command, epoch, now)
                    active = d
                    d.guard = scope.launch(timers) { guard(d) }
                    d.worker = scope.launch(io) { prepare(d) }
                }
            }
        }
        return refusal?.let { refuse(it) }
    }

    private suspend fun guard(d: Decision): Unit = coroutineScope {
        var checking: Job? = null
        while (true) {
            delay(100)
            val dispatched = synchronized(lock) {
                if (active !== d) return@coroutineScope
                if (elapsed() >= d.expires || !d.dispatched && !accepts(d)) {
                    revoke(d)
                    return@coroutineScope
                }
                d.dispatched
            }
            // A slow resolver must neither suspend the deadline nor accumulate probes.
            if (!dispatched && checking?.isCompleted != false) checking = launch(io) {
                val current = slowAccepts(d)
                synchronized(lock) {
                    if (active === d && !d.dispatched && (!current || !accepts(d))) revoke(d)
                }
            }
        }
    }

    private suspend fun prepare(d: Decision) {
        try {
            val previous = synchronized(lock) { resourceTail }
            previous?.join()
            if (!checkCurrent(d)) return
            val preparation = checkNotNull(runtime).prepare(d.command)
            if (preparation !is PhoneRuntime.Prepared) {
                synchronized(lock) {
                    if (preparation is PhoneRuntime.Refusal && accepts(d)) refused(preparation)
                    revoke(d)
                }
                return
            }
            val bound = preparation
            val valid = synchronized(lock) {
                if (active !== d || bound.command !== d.command) false
                else {
                    d.bound = bound
                    true
                }
            }
            if (!valid || !slowAccepts(d) || !checkCurrent(d)) {
                revoke(d)
                return
            }
            if (d.offer.mode == PhoneToolMode.READ) {
                if (ready(d)) consume(d)
                return
            }
            openWrite(d)
        } catch (_: Exception) {
            revoke(d)
        }
    }

    /** The resource mutex is not TaskControl's monitor. It keeps a revoked prompt/audio
     * resource from being released concurrently with its replacement's setup. */
    private suspend fun openWrite(d: Decision) {
        resources.lock()
        try {
            if (!checkCurrent(d)) return
            val speech = prompt?.invoke()
            if (speech == null) {
                revoke(d)
                return
            }
            synchronized(lock) { d.speech = speech }
            if (!checkCurrent(d)) return
            val protected = audio?.protect() == true
            synchronized(lock) { d.protected = protected }
            if (!protected || !checkCurrent(d)) {
                revoke(d)
                return
            }
            if (!slowAccepts(d) || !checkCurrent(d)) {
                revoke(d)
                return
            }
            val speaking = synchronized(lock) {
                if (active === d && accepts(d)) {
                    d.state = State.SPEAKING
                    true
                } else false
            }
            if (!speaking) {
                revoke(d)
                return
            }
            val proposal = checkNotNull(d.command.proposal)
            val slot = d.bound?.callSlot
            val played = speech.play(d.utterance, if (slot == null) proposal else "${slot + 1}번 유심으로 $proposal")
            val clear = played && slowAccepts(d) && checkCurrent(d) && audio?.clearEcho() == true
            if (!slowAccepts(d) || !checkCurrent(d) || !clear) {
                revoke(d)
                return
            }
            val listener = checkNotNull(runtime).listen { final -> reply(d, final) }
            if (listener == null) {
                revoke(d)
                return
            }
            synchronized(lock) { d.listener = listener }
            if (!ready(d)) return
            val input = object : PhoneListener by listener {
                override fun push(samples: ShortArray, count: Int) {
                    val accepted = synchronized(lock) {
                        active === d && d.state == State.LISTENING && count > 0
                    }
                    if (!accepted) return
                    d.received = true
                    // The runtime listener must not be entered while TaskControl's monitor is held.
                    listener.push(samples, count)
                }
            }
            if (audio?.listen(input) != true) {
                revoke(d)
                return
            }
            if (!slowAccepts(d) || !checkCurrent(d)) {
                revoke(d)
                return
            }
            val listening = synchronized(lock) {
                if (active === d && accepts(d)) {
                    // The server's 30 seconds start at readiness. Never extend the window by setup time.
                    d.opened = elapsed()
                    d.state = State.LISTENING
                    true
                } else false
            }
            if (!listening) revoke(d)
        } finally {
            resources.unlock()
        }
    }

    private fun ready(d: Decision): Boolean {
        val e = d.offer
        val frame = WireCodec.phoneToolReady(e.id, e.nonce, e.mode)
        if (e.mode == PhoneToolMode.READ) return beginExecution(d, frame)
        synchronized(lock) {
            if (!checkCurrent(d)) return false
            d.expires = elapsed() + 30_000
        }
        if (!send(e.origin, frame)) {
            revoke(d)
            return false
        }
        return checkCurrent(d)
    }

    // The gateway starts its execution clock on read readiness or write approval.
    // A cancellation may retire the decision during send, but cannot overtake it.
    private fun beginExecution(d: Decision, frame: String): Boolean {
        val execution = synchronized(lock) {
            if (!checkCurrent(d)) return false
            val window = Execution(elapsed() + 120_000)
            d.execution = window
            // Keep the shorter consent deadline for writes until actual dispatch.
            if (d.offer.mode == PhoneToolMode.READ) d.expires = window.until
            window
        }
        var sent = false
        try {
            sent = send(d.offer.origin, frame)
        } finally {
            execution.sent.complete(sent)
        }
        if (!sent) {
            revoke(d)
            return false
        }
        return checkCurrent(d)
    }

    private fun reply(d: Decision, final: PhoneFinal) {
        val opened = synchronized(lock) {
            if (active !== d || d.state != State.LISTENING) return
            d.opened
        }
        val valid = try { d.received && final.eligible(opened, elapsed()) } catch (_: Exception) { false }
        val fast = synchronized(lock) {
            active === d && d.state == State.LISTENING && accepts(d)
        }
        if (!fast || !valid) {
            revokeIfListening(d, declined = false)
            return
        }
        when (final.original.trim().trimEnd('.', '!')) {
            "방금 들은 작업을 승인해", "벨로디 방금 들은 작업을 승인해", "헤이 벨로디 방금 들은 작업을 승인해" ->
                consume(d, requireListening = true)
            else -> revokeIfListening(d, declined = true)
        }
    }

    private fun revokeIfListening(d: Decision, declined: Boolean) {
        synchronized(lock) {
            if (active === d && d.state == State.LISTENING) revoke(d, declined = declined)
        }
    }

    private fun consume(d: Decision, requireListening: Boolean = false) {
        val claimed = synchronized(lock) {
            if (active !== d || d.state == State.CONSUMED || d.state == State.REVOKED ||
                requireListening && d.state != State.LISTENING || !accepts(d) ||
                d.bound?.command !== d.command
            ) false else {
                d.state = State.CONSUMED // Claim before posting, sending, or running a callback.
                d.worker = scope.launch(io) { consumeOnIo(d) }
                true
            }
        }
        if (!claimed) {
            synchronized(lock) {
                if (active === d && d.state != State.CONSUMED && d.state != State.REVOKED &&
                    (!requireListening || d.state == State.LISTENING)
                ) revoke(d)
            }
        }
    }

    private suspend fun consumeOnIo(d: Decision) {
        val e = d.offer
        try {
            val bound = synchronized(lock) { d.bound } ?: return
            if (e.mode == PhoneToolMode.WRITE) {
                if (!slowAccepts(d) || !checkCurrent(d)) {
                    revoke(d)
                    return
                }
                val approval = WireCodec.phoneToolApproval(e.id, e.nonce, PhoneToolApproval.APPROVED)
                if (!beginExecution(d, approval)) return
            }
            if (!slowAccepts(d)) {
                revoke(d)
                return
            }
            val dispatch = synchronized(lock) {
                val execution = d.execution
                if (active !== d || d.state != State.CONSUMED || d.dispatched ||
                    d.bound !== bound || d.bound?.command !== d.command ||
                    execution == null || !accepts(d) || elapsed() >= execution.until
                ) false else {
                    d.dispatched = true
                    d.expires = execution.until
                    true
                }
            }
            if (!dispatch) {
                revoke(d)
                return
            }
            // Once claimed, revocation cannot wait for or cancel a blocking provider call.
            // Any later result is prevented from publishing by the terminal/active checks.
            val result = try {
                currentCoroutineContext().ensureActive()
                bound.executor.execute(d.command)
            } catch (_: Exception) {
                ToolResult.Unverified(ToolResult.Stage.DISPATCH)
            }
            // Answer.current() is provider code too; keep it off TaskControl's monitor.
            val status = try { result.status(e.mode) } catch (_: Exception) { PhoneToolResult.UNVERIFIED }
            val note = synchronized(lock) {
                if (active !== d || d.state != State.CONSUMED || d.terminalNotified || !accepts(d)) null
                else {
                    d.terminalNotified = true
                    Pair(e.origin, WireCodec.phoneToolCompletion(e.id, e.nonce, status))
                }
            }
            if (note == null) {
                revoke(d)
                return
            }
            send(note.first, note.second)
            val fresh = result !is ToolResult.Answer || status == PhoneToolResult.VERIFIED && result.current()
            synchronized(lock) {
                if (fresh && accepts(d)) runtime?.localResult(result)
            }
            synchronized(lock) { if (active === d) retire(d) }
        } catch (_: Exception) {
            revoke(d)
        }
    }

    private fun ToolResult.status(mode: PhoneToolMode) = when (this) {
        is ToolResult.Answer -> if (mode == PhoneToolMode.READ && current()) PhoneToolResult.VERIFIED else PhoneToolResult.UNVERIFIED
        is ToolResult.Verified -> PhoneToolResult.VERIFIED
        is ToolResult.Sent -> when (delivery) {
            ToolResult.Delivery.DELIVERED -> PhoneToolResult.VERIFIED
            ToolResult.Delivery.FAILED -> PhoneToolResult.FAILED
            else -> PhoneToolResult.UNVERIFIED
        }
        is ToolResult.Unverified -> PhoneToolResult.UNVERIFIED
        is ToolResult.Failed -> PhoneToolResult.FAILED
        is ToolResult.Unavailable -> PhoneToolResult.UNAVAILABLE
        ToolResult.Ambiguous -> PhoneToolResult.AMBIGUOUS
    }

    fun endTurn() = synchronized(lock) {
        // The gateway can end the turn as soon as completion is queued, while the
        // local answer is still undergoing its last privacy and freshness checks.
        active?.let { if (!it.terminalNotified) revoke(it) }
    }

    fun revoke(notify: Boolean = true, declined: Boolean = false) {
        synchronized(lock) {
            val d = active
            if (d != null) revoke(d, notify, declined)
        }
    }

    private fun revoke(d: Decision, notify: Boolean = true, declined: Boolean = false) {
        synchronized(lock) {
            if (active !== d) return@synchronized
            val e = d.offer
            val shouldNotify = notify && live(e.origin) && !d.terminalNotified
            if (shouldNotify) d.terminalNotified = true
            d.state = State.REVOKED
            d.worker?.cancel()
            val reason = if (declined) PhoneToolApproval.DECLINED else PhoneToolApproval.REVOKED
            retire(d, if (shouldNotify) reason else null)
        }
    }

    /** Called with TaskControl's monitor held only to publish the retirement. All listener,
     * prompt and audio callbacks, and any terminal frame, run later on IO. */
    private fun retire(d: Decision, cancellation: PhoneToolApproval? = null) {
        active = null
        d.guard?.cancel()
        retiring++
        val previous = resourceTail
        resourceTail = scope.launch(io) {
            try {
                // Cleanup is ordered even when IO has several threads. A replacement waits
                // for this tail before touching the shared prompt/audio resources.
                previous?.join()
                resources.lock()
                try {
                    try {
                        try { d.listener?.close() } finally {
                            try { d.speech?.stop() } finally {
                                if (d.protected) audio?.release()
                            }
                        }
                    } finally {
                        if (cancellation != null) {
                            val e = d.offer
                            val frame = if (d.execution?.sent?.await() == true) {
                                val status = if (d.dispatched) PhoneToolResult.UNVERIFIED else PhoneToolResult.CANCELLED
                                WireCodec.phoneToolCompletion(e.id, e.nonce, status)
                            } else WireCodec.phoneToolApproval(e.id, e.nonce, cancellation)
                            send(e.origin, frame)
                        }
                    }
                } finally {
                    resources.unlock()
                }
            } finally {
                synchronized(lock) { retiring-- }
            }
        }
    }
}

/** The engine's playback signal is necessary but cannot override an earlier fault,
 * silent synthesis, or less elapsed playback than the duration of the supplied PCM. */
internal class PhonePlayback(
    private val utterance: String,
    private val elapsed: () -> Long,
    private val audible: () -> Boolean,
    private val pending: () -> Boolean,
) {
    private val outcome = CompletableDeferred<Boolean>()
    @Volatile private var failed = false
    private var start: Long? = null
    private var bytesPerSecond = 0L
    private var bytes = 0L
    private var sounded = false

    val valid get() = !failed && (!outcome.isCompleted || !pending())
    suspend fun await() = outcome.await() && valid

    @Synchronized fun fail() {
        failed = true
        outcome.complete(false)
    }

    @Synchronized fun start(id: String?) {
        if (id != utterance || start != null || !audible()) return fail()
        start = elapsed()
    }

    @Synchronized fun synthesis(id: String?, rate: Int, format: Int, channels: Int) {
        if (id != utterance || bytesPerSecond != 0L || format != AudioFormat.ENCODING_PCM_16BIT ||
            rate <= 0 || channels !in 1..2) return fail()
        bytesPerSecond = rate * channels * 2L
    }

    @Synchronized fun samples(id: String?, audio: ByteArray?) {
        if (id != utterance || audio == null || bytesPerSecond == 0L || outcome.isCompleted) return fail()
        bytes += audio.size
        sounded = sounded || audio.any { it.toInt() != 0 }
    }

    @Synchronized fun done(id: String?) {
        val at = start ?: return fail()
        if (id != utterance || !sounded || bytesPerSecond == 0L || !audible() || pending() ||
            elapsed() - at < bytes * 1000 / bytesPerSecond || outcome.isCompleted) return fail()
        outcome.complete(true)
    }
}

/** One engine client per private utterance. Never synthesize to a file or fall back to
 * ordinary speech. Android documents onDone for speak() as playback completion. */
internal class OfflinePhonePrompt(private val context: Context) : PhonePrompt {
    private val manager = context.getSystemService(AudioManager::class.java)
    private val init = CompletableDeferred<Int>()
    @Volatile private var playback: PhonePlayback? = null
    @Volatile private var stopped = false
    @Volatile private var tts: TextToSpeech? = null
    @Volatile private var engine: String? = null
    @Volatile private var selected: Voice? = null

    private fun audible() = manager != null && !manager.isStreamMute(AudioManager.STREAM_VOICE_CALL) &&
        manager.getStreamVolume(AudioManager.STREAM_VOICE_CALL) > 0 && !manager.isMicrophoneMute

    override fun valid(): Boolean {
        if (stopped || !audible() || playback?.valid == false) return false
        val voice = selected ?: return true
        val client = tts ?: return false
        return client.defaultEngine == engine && client.voice == voice && !voice.isNetworkConnectionRequired
    }

    override suspend fun play(utterance: String, text: String): Boolean {
        val client = synchronized(this) {
            if (stopped || tts != null) return false
            TextToSpeech(context) { init.complete(it) }.also { tts = it }
        }
        if (init.await() != TextToSpeech.SUCCESS || stopped || !audible()) return false
        engine = client.defaultEngine?.takeIf { it.isNotBlank() } ?: return false
        val voice = client.voices?.firstOrNull {
            it.locale == Locale.KOREA && !it.isNetworkConnectionRequired &&
                TextToSpeech.Engine.KEY_FEATURE_NOT_INSTALLED !in it.features
        } ?: return false
        if (client.setVoice(voice) != TextToSpeech.SUCCESS) return false
        selected = voice
        val attrs = AudioAttributes.Builder().setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setAllowedCapturePolicy(AudioAttributes.ALLOW_CAPTURE_BY_NONE).build()
        if (client.setAudioAttributes(attrs) != TextToSpeech.SUCCESS) return false
        val proof = PhonePlayback(utterance, SystemClock::elapsedRealtime, ::valid) { client.isSpeaking }
        playback = proof
        val callbacks = object : UtteranceProgressListener() {
            override fun onStart(id: String?) = proof.start(id)
            override fun onBeginSynthesis(id: String?, rate: Int, format: Int, channels: Int) =
                proof.synthesis(id, rate, format, channels)
            override fun onAudioAvailable(id: String?, audio: ByteArray?) = proof.samples(id, audio)
            override fun onDone(id: String?) = proof.done(id)
            override fun onStop(id: String?, interrupted: Boolean) = proof.fail()
            @Deprecated("Android callback") override fun onError(id: String?) = proof.fail()
            override fun onError(id: String?, code: Int) = proof.fail()
        }
        if (client.setOnUtteranceProgressListener(callbacks) != TextToSpeech.SUCCESS) return false
        synchronized(this) {
            if (!valid() || client.speak(text, TextToSpeech.QUEUE_FLUSH, Bundle(), utterance) != TextToSpeech.SUCCESS) return false
        }
        return proof.await() && valid()
    }

    @Synchronized override fun stop() {
        stopped = true
        playback?.fail()
        tts?.stop()
        tts?.shutdown()
        tts = null
    }
}
