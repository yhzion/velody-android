package io.github.yhzion.velody.tasks

import android.content.Context
import android.os.Build
import android.os.SystemClock
import io.github.yhzion.velody.tasks.PhoneFinal.Source
import io.github.yhzion.velody.voice.AudioMath
import io.github.yhzion.velody.voice.ServerEvent.PhoneToolOffer
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch

/** A fresh, offline stream over only the supplied 24 kHz mono PCM. A non-null result must
 * cover the entire original utterance (elapsed-realtime ms), never a partial or correction.
 * Only a live enrolled owner addressing Velody, with playback, side-talk and other speakers
 * excluded, may be marked OWNER_HOLD or OWNER_WAKE. Reject uncertain speech as UNVERIFIED.
 * Android SpeechRecognizer, even on-device, provides no such speaker/liveness guarantee. */
internal interface PhoneOwnerRecognizer {
    /** Non-blocking; true only with enrolled owner and liveness verification ready locally. */
    fun available(): Boolean
    fun open(): Stream?

    interface Stream : AutoCloseable {
        fun accept(samples: ShortArray, ended: Long): PhoneFinal?
        fun finish(): PhoneFinal?
    }
}

/** One recorder, two disjoint streams: normal uplink PCM for the local request and only
 * PhoneAudio's post-playback private PCM for the reply. Neither path accepts text input. */
internal class PhoneOwnerRuntime(
    context: Context,
    private val scope: CoroutineScope,
    private val recognizer: PhoneOwnerRecognizer?,
    private val origin: () -> Long,
    private val canCapture: () -> Boolean,
    private val publish: (ToolResult) -> Unit,
    private val elapsed: () -> Long = SystemClock::elapsedRealtime,
    private val system: PhoneSystemExecutors = PhoneSystemExecutors(context),
    private val media: PhoneMediaExecutors = PhoneMediaExecutors(context),
    private val comms: PhoneCommsExecutors = PhoneCommsExecutors(AndroidPhoneCommsBackend(context)),
) : PhoneRuntime {
    // An observed outage invalidates old evidence even if the verifier recovers
    // before PhoneApproval's next guard tick.
    private val verifierEpoch = java.util.concurrent.atomic.AtomicLong()

    override fun available(): Boolean = try {
        recognizer?.available() == true
    } catch (_: Exception) {
        false
    }.also { if (!it) verifierEpoch.incrementAndGet() }

    private fun verified(epoch: Long) = available() && epoch == verifierEpoch.get()

    private class Block(val samples: ShortArray, val end: Long)
    private val wake = Regex("^(?:(?:하이|헤이) *)?벨로디(?:야|님)?(?:[,，! ]|$)")
    private var request: Capture? = null
    private var reply: Reply? = null
    private var held = false

    // The capture thread never waits for TaskControl, a provider, or the verifier. Dropping
    // an intervening block could change the meaning of a sentence: abandon the whole stream.
    private inner class Capture(val link: Long, val source: Source, val decision: Reply?) {
        val epoch = verifierEpoch.get()
        val blocks = Channel<Block>(8)
        var result: PhoneFinal? = null
        var expiry: Job? = null
        var discarded = false
        var offered = 0L
        var lastSound = 0L
        var processed = 0L
        var first = Long.MAX_VALUE
        var last = 0L
        val job = scope.launch {
            try {
                if (!verified(epoch) || decision == null && !canCapture()) return@launch
                val stream = recognizer?.open() ?: return@launch
                stream.use {
                    var candidate: PhoneFinal? = null
                    for (block in blocks) {
                        currentCoroutineContext().ensureActive()
                        if (origin() != link || decision == null && !canCapture()) return@launch
                        if (!verified(epoch)) return@launch
                        processed++
                        first = minOf(first, block.end - block.samples.size * 1000L / AudioMath.SAMPLE_RATE)
                        last = block.end
                        val final = stream.accept(block.samples, last) ?: continue
                        if (candidate != null) return@launch // Multiple finals in one hold.
                        candidate = final
                        // Seal at the first wake final. finish() can still expose a
                        // second buffered utterance, which invalidates both.
                        if (source == Source.OWNER_WAKE) break
                    }
                    currentCoroutineContext().ensureActive()
                    val end = stream.finish()
                    if (end != null && candidate != null) return@launch
                    (end ?: candidate)?.let { receive(this@Capture, it) }
                }
            } catch (_: Exception) {
                // Never log a recognition error: it can include the private transcript.
                synchronized(this@PhoneOwnerRuntime) { result = null }
            } finally {
                blocks.cancel()
            }
        }

        fun discard() {
            discarded = true
            expiry?.cancel()
            result = null
            blocks.cancel()
            job.cancel()
        }

        fun offer(samples: ShortArray) {
            if (discarded) return
            val now = elapsed()
            offered++
            if (samples.any { it != 0.toShort() }) {
                if (result != null) return discard()
                lastSound = offered
            } else if (result != null) {
                return // Never feed silence to an already sealed wake stream.
            }
            if (!blocks.trySend(Block(samples, now)).isSuccess) discard()
        }
    }

    private fun receive(capture: Capture, final: PhoneFinal) {
        val target = synchronized(this) {
            if (capture.discarded || capture.link != origin()) return
            if (!verified(capture.epoch)) return capture.discard()
            val decision = capture.decision
            if (decision == null && request !== capture || decision != null && reply?.capture !== capture) return
            val valid = final.source == capture.source && final.eligible(capture.first, capture.last) &&
                final.began > elapsed() - 30_000 && capture.lastSound in 1L..capture.processed &&
                (capture.source != Source.OWNER_WAKE || wake.containsMatchIn(final.original.trimStart()))
            if (decision == null) {
                capture.result = final.takeIf { valid }
                if (valid) {
                    capture.expiry?.cancel()
                    capture.expiry = scope.launch {
                        delay(30_000 - (elapsed() - final.began))
                        synchronized(this@PhoneOwnerRuntime) {
                            if (capture.result === final) capture.result = null
                        }
                    }
                }
                return
            }
            reply = null
            decision.final to valid
        }
        // Never enter PhoneApproval while holding the capture lock (revoke closes the listener).
        target.first(if (target.second) final else PhoneFinal("", Source.UNVERIFIED, 0, 0))
    }

    /** A new physical hold is required even if the button was down when listening opened. */
    @Synchronized fun hold() {
        held = true
        request?.discard()
        request = null
        reply?.let { if (it.capture == null) it.armed = true else it.close() }
    }

    /** Called after VoiceController's recorder-tail delay, never on the first touch-up. */
    @Synchronized fun release() {
        held = false
        request?.blocks?.close()
        reply?.capture?.blocks?.close()
    }

    /** The public chunker hands off an owned array. No work or buffering without a verifier. */
    @Synchronized fun capture(samples: ShortArray, continuous: Boolean) {
        if (recognizer == null || reply != null || samples.isEmpty()) return
        if (!available()) return invalidate()
        val source = if (continuous) Source.OWNER_WAKE else if (held) Source.OWNER_HOLD else return
        val link = origin().takeIf { it != 0L } ?: return
        val old = request
        if (old != null && (old.link != link || old.source != source || continuous && old.discarded)) {
            old.discard()
            request = null
        }
        val capture = request ?: Capture(link, source, null).also { request = it }
        capture.offer(samples)
    }

    @Synchronized fun invalidate() {
        held = false
        request?.discard()
        request = null
        reply?.close()
    }

    @Synchronized override fun takeOriginal(offer: PhoneToolOffer): PhoneFinal? {
        val capture = request ?: return null
        request = null
        val final = capture.result
        capture.discard()
        return final?.takeIf {
            verified(capture.epoch) && offer.origin == capture.link && origin() == capture.link && it.began > elapsed() - 30_000
        }
    }

    private inner class Reply(val link: Long, val final: (PhoneFinal) -> Unit) : PhoneListener {
        val epoch = verifierEpoch.get()
        var armed = false
        var capture: Capture? = null

        override fun push(samples: ShortArray, count: Int) = synchronized(this@PhoneOwnerRuntime) {
            if (reply !== this) return@synchronized
            if (!verified(epoch) || link != origin()) return@synchronized close()
            if (count !in 1..samples.size || held && !armed) return@synchronized
            val source = if (held) Source.OWNER_HOLD else Source.OWNER_WAKE
            val stream = capture ?: Capture(link, source, this).also { capture = it }
            if (stream.source == source) stream.offer(samples.copyOf(count)) else close()
        }

        override fun close() = synchronized(this@PhoneOwnerRuntime) {
            if (reply === this) reply = null
            capture?.discard()
            capture = null
        }
    }

    @Synchronized override fun listen(final: (PhoneFinal) -> Unit): PhoneListener? {
        if (reply != null || !available()) return null
        val link = origin().takeIf { it != 0L } ?: return null
        request?.discard()
        request = null
        return Reply(link, final).also { reply = it }
    }

    override fun localResult(result: ToolResult) = publish(result)

    // PhoneApproval schedules prepare and consumption on TaskControl's IO dispatcher.
    // Keep the exact issued token alive; never repeat name resolution via execute(command).
    override suspend fun prepare(command: PhoneCommand): PhoneRuntime.Prepared? {
        val tool = command.tool
        val epoch = verifierEpoch.get()
        if (!verified(epoch)) return null
        if (PhoneToolCatalog[tool.id] !== tool || tool.mode == PhoneTool.Mode.X || Build.VERSION.SDK_INT < tool.sdk) return null
        return when (tool.id) {
            in PhoneSystemExecutors.supportedIds -> {
                val token = system.prepare(command) ?: return null
                bind(token.command, { system.current(token) }) { system.dispatch(token) }
            }
            in media.supportedIds -> {
                val token = media.prepare(command) ?: return null
                bind(token.command, { media.current(token) }) { media.dispatch(token) }
            }
            in comms.supportedIds -> {
                val token = comms.prepare(command) ?: return null
                bind(token.command, { comms.current(token) }) { comms.dispatch(token) }
            }
            else -> null
        }?.takeIf { it.command === command && it.current() && verified(epoch) }
    }

    private fun bind(command: PhoneCommand, current: () -> Boolean, dispatch: suspend () -> ToolResult): PhoneRuntime.Prepared {
        val unused = AtomicBoolean(true)
        val epoch = verifierEpoch.get()
        fun valid() = verified(epoch) && current() && verified(epoch)
        return PhoneRuntime.Prepared(command, { unused.get() && valid() }) { approved ->
            if (!unused.compareAndSet(true, false) || approved !== command || !valid()) ToolResult.Ambiguous
            else {
                currentCoroutineContext().ensureActive()
                dispatch()
            }
        }
    }
}
