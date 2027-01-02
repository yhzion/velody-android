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
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Only the local owner verifier may issue a final. Neither a gateway transcript nor
 * the existence of an open recorder proves who spoke or who was addressed. */
internal class PhoneFinal(
    val original: String,
    val source: Source,
    val began: Long,
    val ended: Long,
) {
    enum class Source { OWNER_HOLD, OWNER_WAKE, UNVERIFIED }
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
    fun takeOriginal(offer: PhoneToolOffer): PhoneFinal?
    suspend fun prepare(command: PhoneCommand): Prepared?
    fun listen(final: (PhoneFinal) -> Unit): PhoneListener?
    fun localResult(result: ToolResult)

    class Prepared(val command: PhoneCommand, val current: () -> Boolean, val executor: PhoneToolExecutor)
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

/** Uses TaskControl's monitor, including for foreground loss and the final dispatch check.
 * No pending proposal, recognition callback, or consent is transferable to another decision. */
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
) {
    enum class State { OFFERED, SPEAKING, LISTENING, CONSUMED, REVOKED }

    private class Decision(val offer: PhoneToolOffer, val device: String, val command: PhoneCommand, now: Long) {
        val utterance = "${offer.nonce}:${UUID.randomUUID()}"
        var state = State.OFFERED
        var expires = now + 120_000
        var opened = 0L
        var bound: PhoneRuntime.Prepared? = null
        var speech: PhonePrompt? = null
        var protected = false
        var listener: PhoneListener? = null
        @Volatile var received = false
        var approved = false
        var worker: Job? = null
        var guard: Job? = null
        var dispatched = false
    }

    private val reserved = mutableSetOf<String>() // As on the gateway, never evict a replay reservation.
    @Volatile private var active: Decision? = null
    val busy get() = active != null
    val state get() = synchronized(lock) { active?.state ?: State.REVOKED }

    private fun accepts(d: Decision): Boolean = try {
        active === d && live(d.offer.origin) && device() == d.device && privateHost() &&
            d.speech?.valid() != false && d.bound?.current?.invoke() != false &&
            // A live binding check may outlast a change of verifier, route or foreground.
            runtime?.available() == true && privateHost() && active === d &&
            elapsed() < d.expires && device() == d.device && live(d.offer.origin)
    } catch (_: Exception) {
        false
    }

    private fun checkCurrent(d: Decision): Boolean {
        if (accepts(d)) return true
        if (active === d) revoke()
        return false
    }

    private fun refuse(event: PhoneToolOffer): PhoneToolResult {
        if (live(event.origin)) send(event.origin, WireCodec.phoneToolApproval(event.id, event.nonce, PhoneToolApproval.REVOKED))
        return PhoneToolResult.UNAVAILABLE
    }

    fun offer(event: PhoneToolOffer): PhoneToolResult? = synchronized(lock) {
        if (event.id.length !in 1..64 || event.nonce.length !in 1..64 ||
            event.id.any { it !in '!'..'~' } || event.nonce.any { it !in '!'..'~' }) return null
        if (!live(event.origin)) return null
        // Only an exact retransmission of the current offer can safely go unanswered.
        // After a gateway restart, however, its replay registry may be younger than ours.
        val pending = active?.offer
        if (pending?.origin == event.origin && pending.id == event.id && pending.nonce == event.nonce &&
            pending.mode == event.mode) return null
        if (event.id in reserved || event.nonce in reserved || reserved.size > 65_534) return refuse(event)
        reserved.add(event.id)
        reserved.add(event.nonce)
        revoke()
        val now = elapsed()
        val owner = device()
        val command = try {
            val request = runtime?.takeOriginal(event)
            if (request != null && owner.isNotBlank() && runtime.available() && privateHost() && request.eligible(now - 30_000, now)) {
                PhoneCommandParser.parse(request.original)
            } else null
        } catch (_: Exception) {
            null
        }
        val expected = if (event.mode == PhoneToolMode.READ) PhoneTool.Mode.R else PhoneTool.Mode.W
        if (runtime == null || command == null || command.tool.mode != expected || !live(event.origin)) return refuse(event)
        val d = Decision(event, owner, command, now)
        active = d
        d.guard = scope.launch(timers) {
            while (true) {
                delay(100)
                synchronized(lock) {
                    if (active !== d) return@launch
                    if (d.dispatched) {
                        if (elapsed() >= d.expires) revoke()
                    } else if (!checkCurrent(d)) return@launch
                }
            }
        }
        d.worker = scope.launch(io) {
            try {
                val bound = runtime.prepare(command)
                synchronized(lock) {
                    if (active !== d) return@launch
                    if (bound == null || bound.command !== command) return@launch revoke()
                    d.bound = bound
                    if (!checkCurrent(d)) return@launch
                    if (event.mode == PhoneToolMode.READ) {
                        if (ready(d)) consume(d)
                        return@launch
                    }
                    val speech = prompt?.invoke() ?: return@launch revoke()
                    d.speech = speech
                    d.protected = audio?.protect() == true
                    if (!d.protected) return@launch revoke()
                    if (!checkCurrent(d)) return@launch
                    d.state = State.SPEAKING
                }
                val played = checkNotNull(d.speech).play(d.utterance, checkNotNull(command.proposal))
                val clear = played && synchronized(lock) { checkCurrent(d) } && audio?.clearEcho() == true
                synchronized(lock) {
                    if (!checkCurrent(d)) return@launch
                    if (!clear) return@launch revoke()
                    val listener = runtime.listen { final -> reply(d, final) } ?: return@launch revoke()
                    d.listener = listener
                    if (!ready(d)) return@launch
                    d.opened = elapsed()
                    d.expires = d.opened + 30_000
                    d.state = State.LISTENING
                    val input = object : PhoneListener by listener {
                        override fun push(samples: ShortArray, count: Int) {
                            if (active !== d || count <= 0) return
                            d.received = true
                            listener.push(samples, count)
                        }
                    }
                    if (audio?.listen(input) != true) revoke() else checkCurrent(d)
                }
            } catch (_: Exception) {
                synchronized(lock) { if (active === d) revoke() }
            }
        }
        null
    }

    private fun ready(d: Decision): Boolean {
        val e = d.offer
        if (!checkCurrent(d)) return false
        if (!send(e.origin, WireCodec.phoneToolReady(e.id, e.nonce, e.mode))) {
            if (active === d) revoke()
            return false
        }
        return checkCurrent(d)
    }

    private fun reply(d: Decision, final: PhoneFinal) = synchronized(lock) {
        if (active !== d || d.state != State.LISTENING || !checkCurrent(d)) return@synchronized
        if (!d.received || !final.eligible(d.opened, elapsed())) return@synchronized revoke()
        when (final.original.trim().trimEnd('.', '!')) {
            "승인해", "승인해 줘", "승인합니다", "벨로디 승인해", "헤이 벨로디 승인해" -> consume(d)
            else -> revoke(declined = true)
        }
    }

    private fun consume(d: Decision) {
        d.state = State.CONSUMED // Before posting, sending anything or running any callback.
        d.worker = scope.launch(io) {
            val e = d.offer
            val bound = checkNotNull(d.bound)
            synchronized(lock) {
                if (!checkCurrent(d)) return@launch
                if (e.mode == PhoneToolMode.WRITE) {
                    d.approved = true // The transport can synchronously call back and revoke this decision.
                    if (!send(e.origin, WireCodec.phoneToolApproval(e.id, e.nonce, PhoneToolApproval.APPROVED))) {
                        d.approved = false
                        if (active === d) revoke()
                        return@launch
                    }
                    if (!checkCurrent(d)) return@launch
                }
                d.dispatched = true
                d.expires = elapsed() + 120_000
                // Enter the bound executor in this critical section. If it suspends, its job
                // remains cancellable. No queued continuation can *begin* a revoked call.
                launch(start = CoroutineStart.UNDISPATCHED) {
                    val result = try {
                        bound.executor.execute(d.command)
                    } catch (_: Exception) {
                        ToolResult.Unverified(ToolResult.Stage.DISPATCH)
                    }
                    synchronized(lock) {
                        if (active === d) {
                            val status = try { result.status(e.mode) } catch (_: Exception) { PhoneToolResult.UNVERIFIED }
                            if (live(e.origin) && d.device == device()) {
                                send(e.origin, WireCodec.phoneToolCompletion(e.id, e.nonce, status))
                                if (active === d && live(e.origin) && privateHost() &&
                                    (result !is ToolResult.Answer || status == PhoneToolResult.VERIFIED)
                                ) runtime?.localResult(result)
                            }
                            if (active === d) retire(d)
                        }
                    }
                }
            }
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

    fun revoke(notify: Boolean = true, declined: Boolean = false) {
        synchronized(lock) {
            val d = active ?: return
            val e = d.offer
            val consumed = d.state == State.CONSUMED
            d.state = State.REVOKED
            retire(d)
            d.worker?.cancel()
            if (!notify || !live(e.origin)) return
            if (d.dispatched || d.approved || consumed && e.mode == PhoneToolMode.READ) {
                val status = if (d.dispatched) PhoneToolResult.UNVERIFIED else PhoneToolResult.CANCELLED
                send(e.origin, WireCodec.phoneToolCompletion(e.id, e.nonce, status))
            } else {
                val reason = if (declined) PhoneToolApproval.DECLINED else PhoneToolApproval.REVOKED
                send(e.origin, WireCodec.phoneToolApproval(e.id, e.nonce, reason))
            }
        }
    }

    private fun retire(d: Decision) {
        active = null
        d.guard?.cancel()
        try {
            d.listener?.close()
        } finally {
            try {
                d.speech?.stop()
            } finally {
                if (d.protected) audio?.release()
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
