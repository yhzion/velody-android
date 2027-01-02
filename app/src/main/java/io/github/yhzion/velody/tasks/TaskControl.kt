package io.github.yhzion.velody.tasks

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.RouteInfo
import android.os.Build
import android.os.SystemClock
import io.github.yhzion.velody.voice.ServerEvent
import io.github.yhzion.velody.voice.WireCodec
import java.net.InetAddress
import java.util.UUID
import io.github.yhzion.velody.ServiceGate
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** The address has already passed RideClient's canonical numeric IPv4 check. No name lookup. */
private fun Context.taskNetwork(address: String): Network? = try {
    val cm = requireNotNull(getSystemService(ConnectivityManager::class.java))
    val network = cm.activeNetwork
    val bound = cm.boundNetworkForProcess
    if (network == null || (bound != null && bound != network) ||
        cm.getNetworkCapabilities(network)?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) != true
    ) null else {
        val ip = InetAddress.getByAddress(address.split('.').map { it.toInt().toByte() }.toByteArray())
        val route = cm.getLinkProperties(network)?.routes?.filter { it.matches(ip) }?.maxByOrNull { it.destination.prefixLength }
        network.takeIf { route != null && (Build.VERSION.SDK_INT < 33 || route.type == RouteInfo.RTN_UNICAST) && cm.activeNetwork == network }
    }
} catch (_: RuntimeException) {
    null
}

internal fun Context.hasTaskVpn(address: String) = taskNetwork(address) != null

/** Bound once, offline, at review. Neither this handle nor the invitation belongs in a UI snapshot. */
internal class TaskDevice(
    val address: String,
    val start: (String) -> RideStatus,
    val status: () -> RideStatus,
    val guide: (Int, String) -> RideStatus,
    val cancel: () -> RideStatus,
    val close: () -> Unit,
) {
    companion object {
        fun parse(context: Context, invitation: String, remote: Boolean): TaskDevice {
            var selected: Network? = null
            val ride = RideClient.parse(invitation, remote) { socket, address ->
                if (remote) {
                    val network = requireNotNull(context.taskNetwork(address))
                    check(selected == null || selected == network)
                    selected = network
                    network.bindSocket(socket)
                    check(context.taskNetwork(address) == network)
                }
            }
            return TaskDevice(ride.address, ride::start, ride::status, ride::guide, ride::cancel, ride::close)
        }
    }
}

internal class TaskTicket(val origin: Long, val id: String, val spoken: String?)
internal enum class TaskAction { START, GUIDE, CANCEL, STATUS }
internal class TaskReview(val action: TaskAction, val text: String, val rev: Int)

internal sealed interface Handoff {
    data object None : Handoff
    data object Offered : Handoff
    class Away(val owner: Int, val launch: String, val spoken: Boolean) : Handoff
    class Accepted(val spoken: Boolean) : Handoff
    data object Failed : Handoff
}

internal class TaskOffer(val launch: String, val text: String, val spoken: Boolean)
internal class TaskReturn(val launch: String, val invitation: String?, val reason: String? = null)

/** Immutable button snapshot. Not a part of the stage feed, voice history, preferences or saved state. */
internal data class TaskPanel(
    val ticket: TaskTicket,
    val target: String? = null,
    val remote: Boolean = false,
    val goal: String? = ticket.spoken,
    val review: TaskReview? = null,
    val progress: RideStatus? = null,
    val notice: String? = null,
    val active: Boolean = false,
    val busy: Boolean = false,
    val limited: Boolean = false,
    val cancelling: Boolean = false,
    val visible: Boolean = true,
    val handoff: Handoff = Handoff.None,
    val compact: Boolean = false,
    val additions: List<String> = emptyList(),
) {
    val pending get() = handoff == Handoff.Offered || handoff is Handoff.Away
    val localRun get() = handoff is Handoff.Accepted
    val finished get() = progress != null && progress.state in WireCodec.taskOutcomes
    val canGuide get() = active && !limited && !cancelling && progress?.state == "running" && progress.rev < 4
    override fun toString() = "TaskPanel"
}

/** One controller per voice link owner. Short, synchronized transitions; blocking exchanges only on IO.
 * A callback must still own both the connection and the particular task. A button must additionally
 * own the exact review it was drawn for. Neither a reconnect nor a late tap transfers consent. */
internal class TaskControl(
    private val scope: CoroutineScope,
    private val origin: () -> Long,
    private val send: (Long, String) -> Boolean,
    private val vpn: (String) -> Boolean,
    private val parse: (String, Boolean) -> TaskDevice,
    /** Whether the gateway understands that only a button of his is left. */
    private val knowsPress: () -> Boolean = { false },
    private val io: CoroutineDispatcher = Dispatchers.IO,
    private val pause: suspend () -> Unit = { delay(2_000) },
    private val local: () -> Boolean = { false },
    private val beforeLocalStart: suspend (TaskTicket) -> ServiceGate.Start? = { null },
    private val privateRoute: () -> Boolean = { true },
    private val beginReading: () -> Unit = {},
    private val drainReading: suspend () -> Unit = {},
    private val revoke: (Long) -> Unit = {},
    private val speechDeadline: suspend () -> Unit = { delay(120_000) },
    private val readFact: ((PhoneQuery) -> PhoneFact)? = null,
    private val lookupReady: () -> Boolean = { false },
    private val readAloud: () -> Boolean = { false },
    private val interruptReading: () -> Unit = {},
    private val elapsed: () -> Long = SystemClock::elapsedRealtime,
    private val lookupIo: CoroutineDispatcher = Dispatchers.IO,
    private val lookupTimers: CoroutineDispatcher = Dispatchers.Default,
    phoneRuntime: PhoneRuntime? = null,
    phoneAudio: PhoneAudio? = null,
    phonePrompt: (() -> PhonePrompt)? = null,
    phoneDevice: () -> String = { "" },
    phoneEligible: () -> Boolean = { false },
    private val invalidateCapture: () -> Unit = {},
) {
    private val current = MutableStateFlow<TaskPanel?>(null)
    val panel: StateFlow<TaskPanel?> = current
    private var conversation = 0L
    private var interruptedGoal: String? = null
    private val used = mutableSetOf<String>()
    private var device: TaskDevice? = null
    private val exchanges = Mutex()
    private var poll: Job? = null
    private var failures = 0
    private var submittedRev = 0
    private var cancelSent = false
    private var awaitingStart = false // active at the gateway but no request has gone to the device
    private var front: Int? = null
    private var foregroundEpoch = 0L
    private var focused = false
    private var speaks = false
    private val casts = mutableSetOf<Any>()
    private val reading = MutableStateFlow(false)
    val speaking: StateFlow<Boolean> = reading
    private var readingId: String? = null
    private var watchdog: Job? = null
    private val answer = MutableStateFlow<String?>(null)
    val lookupAnswer: StateFlow<String?> = answer
    val supportsLookups get() = readFact != null
    private var lookupSession: LookupSession? = null
    private var sampling = false
    private var lookupSpeech: LookupSession? = null
    private var attached = 0
    @Volatile private var visualHold = false
    private var tools = false
    private var captureGuard: Job? = null
    private var phoneDisplay: LookupSession? = null
    private val privatePhoneHost = {
        focused && front != null && current.value == null && casts.isEmpty() && lookupSession == null &&
            !sampling && !reading.value && !visualHold && attached == 0 && lookupReady() && privateRoute() && phoneEligible()
    }
    private val phone = PhoneApproval(
        this, scope, io, lookupTimers, elapsed,
        live = { tools && it == conversation && live() }, device = phoneDevice,
        privateHost = privatePhoneHost,
        send, phoneRuntime, phoneAudio, phonePrompt,
    ) { refusal ->
        val owner = front
        if (owner != null && captureEligible()) displayPhoneLine(conversation, owner, refusal.text)
    }

    fun phoneOffer(event: ServerEvent.PhoneToolOffer) = phone.offer(event)

    /** Only the off-recorder owner recognizer calls this. Guard pending work even when no
     * new samples arrive: the keyguard and private route can change without a focus event. */
    @Synchronized
    fun canCapturePhone(): Boolean {
        if (phone.busy) return false // PhoneApproval owns its own listener and guard.
        if (!captureEligible()) {
            if (captureGuard != null) discardCapture()
            return false
        }
        if (captureGuard == null) captureGuard = scope.launch(lookupTimers) {
            while (true) {
                delay(100)
                synchronized(this@TaskControl) {
                    if (captureGuard !== coroutineContext[Job]) return@launch
                    // takeOriginal has consumed the capture. Never reset the fresh approval
                    // listener while PhoneApproval is guarding it.
                    if (phone.busy) {
                        captureGuard = null
                        return@launch
                    }
                    if (!captureEligible()) {
                        discardCapture()
                        return@launch
                    }
                }
            }
        }
        return true
    }

    private fun captureEligible() = tools && live() && privatePhoneHost()

    private fun discardCapture() {
        captureGuard?.cancel()
        captureGuard = null
        invalidateCapture()
    }

    /** A normal turn end stops pending work, not the private display's own clock. */
    @Synchronized
    fun endPhoneTurn() {
        discardCapture()
        phone.endTurn()
    }

    @Synchronized
    fun cancelPhone() = cancelPhone(notify = true)

    private fun cancelPhone(notify: Boolean) {
        discardCapture()
        if (phoneDisplay != null) retireLookup()
        phone.revoke(notify)
    }

    /** Inline PhoneRuntime.localResult sink, before the consumed decision retires. Only
     * the secure, expiring lookup surface gets text. No wire ID, sample or speech grant. */
    @Synchronized
    fun phoneResult(result: ToolResult) {
        if (phone.state != PhoneApproval.State.CONSUMED || !captureEligible()) return
        val owner = front ?: return
        val link = conversation
        val text = when (result) {
            is ToolResult.Answer -> {
                if (result.text.length > 300 || '\n' in result.text || !WireCodec.taskText(result.text)) return
                result.text
            }
            is ToolResult.Verified -> "요청한 작업을 확인했어요."
            is ToolResult.Unverified -> if (result.stage == ToolResult.Stage.CONNECTION) {
                "전화 연결 여부를 확인하지 못했어요."
            } else "작업 결과를 확인하지 못했어요."
            is ToolResult.Failed -> "작업에 실패했어요."
            is ToolResult.Unavailable -> "지금은 이 작업을 할 수 없어요."
            ToolResult.Ambiguous -> "대상을 하나로 정할 수 없어요."
            is ToolResult.Sent -> when (result.delivery) {
                ToolResult.Delivery.DELIVERED -> "문자 전달을 확인했어요."
                ToolResult.Delivery.FAILED -> "문자를 보냈지만 전달에 실패했어요."
                ToolResult.Delivery.NO_REPORT -> "문자를 보냈지만 전달 여부는 확인되지 않았어요."
                ToolResult.Delivery.UNSUPPORTED -> "문자를 보냈지만 전달 확인은 지원되지 않아요."
            }
        }
        if (link != conversation || owner != front || phone.state != PhoneApproval.State.CONSUMED || !captureEligible()) return
        displayPhoneLine(link, owner, text)
    }

    @Synchronized
    fun phoneRejected(link: Long, tool: PhoneTool?, stillCurrent: () -> Boolean) {
        val owner = front ?: return
        if (link != conversation || phone.busy || !captureEligible() || !stillCurrent()) return
        val reason = if (tool == null) "한 번에 한 가지 작업만 정확히 말씀해 주세요. 실행하지 않았어요."
            else PhoneToolCatalog[tool.id]?.takeIf { it.mode == PhoneTool.Mode.X }?.reason ?: return
        displayPhoneLine(link, owner, reason)
    }

    private fun displayPhoneLine(link: Long, owner: Int, text: String) {
        val display = LookupSession(link, null, owner, PhoneQuery.UNSUPPORTED, false, elapsed)
        phoneDisplay = display
        lookupSession = display
        publish(display, PhoneFact(text, false))
    }

    @Synchronized
    fun disablePhone() {
        tools = false
        cancelPhone(notify = false)
    }

    /** Recheck at capture startup and each outgoing packet, independently of Compose. */
    val blocksCast get() = current.value != null || reading.value || visualHold || phone.busy

    @Synchronized
    fun casting(source: Any, on: Boolean): Boolean {
        if (on && phone.busy) {
            cancelPhone()
            return false
        }
        if (!on) casts.remove(source)
        else if (blocksCast) return false
        else if (casts.add(source)) invalidateLookup() // A cast wins against a read still on IO.
        return true
    }

    @Synchronized
    fun welcome(event: ServerEvent.Welcome) {
        if (!live() || event.origin != conversation) return
        speaks = event.taskSpeech
        if (!speaks) {
            lookupSession?.maySpeak = false
            interruptLookupSpeech()
        }
    }

    private fun canRead() = speaks && !reading.value && casts.isEmpty() && privateRoute()

    @Synchronized
    fun speechEnd(event: ServerEvent.TaskSpeechEnd) {
        if (!live() || event.origin != conversation || event.id != readingId) return
        if (lookupSpeech?.answerSent == false) return // No end can acknowledge a grant alone.
        endReading()
    }

    /** A new ticket, closing the result and ordinary voice states cannot lift this lock. */
    private fun endReading() {
        if (readingId == null) return
        watchdog?.cancel()
        watchdog = null
        readingId = null
        scope.launch(io) {
            drainReading()
            synchronized(this@TaskControl) {
                lookupSpeech = null
                reading.value = false
            }
        }
    }

    /** Binding happens only after hello. A closed or superseded socket cannot come back to life.
     * A result is only read. It has no device and no say in a conversation, so it waits for the owner through a reconnect. */
    @Synchronized
    fun bind(link: Long, phoneTools: Boolean = false) {
        if (link == conversation || link != 0L && link != origin()) return
        disablePhone()
        retireLookup(notify = false)
        interruptLookupSpeech(disconnected = true)
        speaks = false
        endReading()
        // Only the unsent words survive a pending handoff, whether or not we pass through bind(0).
        val view = current.value
        if (view?.pending == true || awaitingStart) interruptedGoal = view?.goal
        if (current.value?.finished != true) release()
        used.clear()
        conversation = link
        tools = link != 0L && phoneTools
        val goal = interruptedGoal
        if (goal != null && live()) {
            interruptedGoal = null
            current.value = manualDraft(goal, "대화 연결이 바뀌어 요청을 보내지 않았어요. 내용을 다시 확인해 주세요.")
        }
    }

    /** Velody is turned off. Nothing stays, not even a result. */
    @Synchronized
    fun close() {
        disablePhone()
        retireLookup(notify = false)
        interruptLookupSpeech(disconnected = true)
        interruptedGoal = null
        release()
        speaks = false
        endReading()
        used.clear()
        conversation = 0L
    }

    @Synchronized
    fun linkLost() {
        if (!live()) bind(0)
    }

    private fun release() {
        poll?.cancel()
        poll = null
        val old = current.value
        val ride = device
        val cancelled = cancelSent
        val unclaimed = awaitingStart
        awaitingStart = false
        cancelSent = false
        device = null
        current.value = null
        submittedRev = 0
        failures = 0
        if (ride == null) return
        if (old == null || !old.active || unclaimed) {
            ride.close()
            return
        }
        // The gateway is gone. Never announce success or replay an already requested cancellation.
        scope.launch(io) {
            exchanges.withLock {
                try {
                    if (!cancelled && (!old.remote || vpn(ride.address))) ride.cancel()
                } catch (_: Exception) {
                    // Best effort only; the owner can also stop the session in Veloride.
                } finally {
                    ride.close()
                }
            }
        }
    }

    private fun live() = conversation != 0L && conversation == origin()
    private fun owns(view: TaskPanel) = view == current.value && (live() || view.finished)

    @Synchronized
    fun ownsForeground(owner: Int): Boolean = front == owner

    fun lookup(event: ServerEvent.AndroidLookup) {
        val request = synchronized(this) {
            if (!live() || event.origin != conversation || !used.add(event.id)) return
            cancelPhone()
            val query = phoneQuery(event.text)
            if (query == null || current.value != null || !focused || !reserveLookup(query, event.id)) {
                done(event.origin, event.id)
                return
            }
            claimLookup() ?: return
        }
        sample(request)
    }

    private fun reserveLookup(query: PhoneQuery, id: String?): Boolean {
        val owner = front ?: return false
        if (!supportsLookups || lookupSession != null || sampling || reading.value || visualHold || attached != 0 ||
            casts.isNotEmpty() || !lookupReady()
        ) return false
        val request = LookupSession(conversation, id, owner, query, id != null && readAloud() && canRead(), elapsed)
        lookupSession = request
        armLookup(request)
        return true
    }

    private fun armLookup(request: LookupSession) {
        request.arm(scope, lookupTimers) {
            synchronized(this@TaskControl) {
                if (lookupSession === request && request.expired) {
                    checkSpeechPrivacy()
                    retireLookup()
                }
            }
        }
    }

    private fun privateHost(request: LookupSession) = request.origin == conversation && live() && front == request.owner &&
        focused && current.value == null && casts.isEmpty() && lookupReady() &&
        (request !== phoneDisplay || tools && privateRoute())

    private fun displayable(request: LookupSession) = lookupSession === request && privateHost(request) && !request.expired

    /** Only a submitted form can be waiting for focus. A timeout retires its ticket, not the
     * worker: a stalled system service must never accumulate another call behind it. */
    private fun claimLookup(): LookupSession? {
        val request = lookupSession ?: return null
        if (request.showing || !focused || sampling) return null
        if (request.expired) {
            retireLookup()
            return null
        }
        sampling = true
        return request
    }

    private fun sample(request: LookupSession) {
        scope.launch(lookupIo) {
            val allowed = synchronized(this@TaskControl) { displayable(request) }
            val fact = if (allowed) request.sample(checkNotNull(readFact)) else null
            synchronized(this@TaskControl) {
                sampling = false
                if (lookupSession !== request) return@launch
                if (fact == null || !displayable(request)) retireLookup() else publish(request, fact)
            }
        }
    }

    private fun publish(request: LookupSession, fact: PhoneFact) {
        if (!request.show()) return retireLookup()
        armLookup(request)
        visualHold = true
        answer.value = fact.text
        val id = request.id ?: return
        val link = request.origin
        if (!fact.speakable || !request.maySpeak || !displayable(request) || !readAloud() || !canRead()) {
            done(link, id)
            if (lookupSession === request && !displayable(request)) retireLookup()
            return
        }

        // Either enqueue can synchronously lose the link, the host or permission. Never retry
        // the acknowledgement, or apply the outcome to a replacement with the same ID.
        lookupSpeech = request
        protectReading(link, id)
        if (lookupSpeech !== request) return
        if (!canSendAnswer(request)) {
            endReading() // No grant has left the phone.
            done(link, id)
            return
        }
        val granted = done(link, id, speak = true)
        if (granted && canSendAnswer(request)) {
            request.answerSent = send(link, WireCodec.androidTaskAnswer(id, fact.text))
        }
        if (lookupSpeech !== request) return
        if (!request.answerSent || !speaks || !readAloud() || !privateRoute()) interruptLookupSpeech()
        if (lookupSession === request && !displayable(request)) invalidateLookup()
    }

    private fun canSendAnswer(request: LookupSession) = lookupSpeech === request && !request.interrupted &&
        displayable(request) && speaks && readAloud() && privateRoute()

    private fun done(link: Long, id: String, speak: Boolean = false) =
        link == conversation && live() && send(link, WireCodec.androidLookupDone(id, speak))

    private fun retireLookup(notify: Boolean = true) {
        val old = lookupSession ?: return
        lookupSession = null
        if (old === phoneDisplay) phoneDisplay = null
        old.disarm()
        if (old.showing) {
            answer.value = null
            if (attached == 0 && lookupSession == null) visualHold = false
        } else if (notify && old.id != null) done(old.origin, old.id)
    }

    private fun interruptLookupSpeech(disconnected: Boolean = false) {
        val speech = lookupSpeech ?: return
        if (speech.interrupted) return
        speech.interrupted = true
        interruptReading() // Also hush a tail already draining after the matching end.
        if (disconnected || readingId == null) return
        watchdog?.cancel()
        // revoke calls back into VoiceController. Never invoke it holding this monitor.
        scope.launch(lookupTimers) {
            val pending = synchronized(this@TaskControl) { lookupSpeech === speech && readingId != null && live() }
            if (pending) revoke(speech.origin)
        }
    }

    @Synchronized
    fun invalidateLookup() {
        cancelPhone()
        interruptLookupSpeech()
        retireLookup()
    }

    @Synchronized
    fun lookupVisible(owner: Int, text: String): Boolean {
        val request = lookupSession ?: run { checkSpeechPrivacy(); return false }
        if (owner != request.owner || text != answer.value) return false
        if (privateHost(request)) {
            if (!request.expired) return true
            retireLookup()
            return false
        }
        invalidateLookup()
        return false
    }

    private fun checkSpeechPrivacy() {
        val speech = lookupSpeech ?: return
        if (!speech.interrupted && !privateHost(speech)) interruptLookupSpeech()
    }

    @Synchronized
    fun drawLookup(owner: Int, text: String, draw: () -> Unit) {
        if (lookupVisible(owner, text)) draw()
    }

    @Synchronized
    fun lookupAttached() {
        attached++
    }

    @Synchronized
    fun lookupDetached() {
        if (attached == 0) return
        attached--
        if (attached != 0) return
        checkSpeechPrivacy()
        if (answer.value == null) visualHold = false
        else if (lookupSession?.expired == true) retireLookup()
        else invalidateLookup()
    }

    /** The top-resumed task owns launches. Its own sheet can have the window focus for a typed tap. */
    fun foreground(owner: Int, hasFocus: Boolean) {
        val request = synchronized(this) {
            val lost = front != owner || !hasFocus && focused
            if (front != owner) foregroundEpoch++
            if (lost) withdraw()
            front = owner
            focused = hasFocus
            if (lost) invalidateLookup()
            val view = current.value
            if (view?.handoff == Handoff.None && !view.compact && view.ticket.spoken != null && view.review == null &&
                !view.active && !view.finished && view.notice == null && local()
            ) current.value = view.copy(compact = true)
            claimLookup() ?: return
        }
        sample(request)
    }

    @Synchronized
    fun pause(owner: Int) {
        if (front != owner) return
        foregroundEpoch++
        front = null
        focused = false
        withdraw()
        invalidateLookup()
    }

    private fun withdraw() {
        val view = current.value ?: return
        if (view.handoff == Handoff.Offered) current.value = view.copy(handoff = Handoff.None)
    }

    fun offer(view: TaskPanel, typed: String) {
        val request = synchronized(this) {
            if (!owns(view) || view.pending || view.active || view.finished || view.review != null || front == null) return
            val goal = view.ticket.spoken ?: typed
            if (!WireCodec.taskText(goal)) return
            val query = if (supportsLookups && view.ticket.spoken == null) phoneQuery(goal) else null
            if (query == null) {
                val draft = view.copy(goal = goal, notice = null)
                current.value = if (local()) draft.copy(handoff = Handoff.Offered) else fallback(draft)
                return
            }
            if (view.target != null || !reserveLookup(query, null)) return
            current.value = null // Close only this submitted manual form. No words go to the gateway.
            claimLookup() ?: return
        }
        sample(request)
    }

    @Synchronized
    fun takeOffer(owner: Int): TaskOffer? {
        val view = current.value ?: return null
        if (view.handoff != Handoff.Offered || front != owner || !live()) return null
        if (!local()) {
            current.value = view.copy(handoff = Handoff.None, compact = false)
            return null
        }
        val away = Handoff.Away(owner, UUID.randomUUID().toString().replace("-", ""), canRead())
        current.value = view.copy(handoff = away)
        return TaskOffer(away.launch, checkNotNull(view.goal), away.spoken)
    }

    /** Called on resume, not when Android delivers a result to a paused activity. */
    @Synchronized
    fun returned(owner: Int, result: TaskReturn?) {
        val view = current.value ?: return
        val away = view.handoff as? Handoff.Away ?: return
        if (!live() || away.owner != owner) return
        if (result != null && front != owner) return
        val matched = result?.takeIf { it.launch == away.launch }
        val ride = if (matched?.invitation == null || !local()) null else try {
            parse(matched.invitation, false)
        } catch (_: Exception) {
            null
        }
        if (ride == null) {
            current.value = fallback(view, matched?.reason)
            return
        }
        val request = TaskReview(TaskAction.START, checkNotNull(view.goal), 0)
        val approved = view.copy(handoff = Handoff.Accepted(away.spoken), compact = false)
        device = ride
        start(approved, ride, request)
    }

    private fun fallback(view: TaskPanel, reason: String? = null) = view.copy(
        handoff = Handoff.Failed, compact = false,
        notice = when (reason) {
            "setup" -> "Veloride를 열어 설정을 마친 뒤 다시 시도해 주세요."
            "busy" -> "진행 중인 작업을 마친 뒤 다시 시도해 주세요."
            "locked" -> "잠금을 해제한 뒤 다시 시도해 주세요."
            "share" -> "화면 공유를 시작하지 못했어요. 요청은 보내지 않았어요."
            "expired" -> "확인 시간이 지났어요. 요청은 보내지 않았어요."
            else -> "요청을 보내지 않았어요."
        },
    )

    private fun manualDraft(goal: String? = null, notice: String? = null) = TaskPanel(
        TaskTicket(conversation, UUID.randomUUID().toString().replace("-", ""), null),
        goal = goal, notice = notice, compact = local(),
    )

    @Synchronized
    fun open(): Boolean {
        if (!live()) return false
        current.value = current.value?.copy(visible = true) ?: manualDraft()
        invalidateLookup()
        return true
    }

    @Synchronized
    fun draft(event: ServerEvent.AndroidTask) {
        if (!live() || event.origin != conversation || !WireCodec.taskText(event.text)) return
        val view = current.value
        if (event.action == "start") {
            if (!used.add(event.id)) return
            cancelPhone()
            if (lookupSession?.showing == false || supportsLookups && phoneQuery(event.text) != null) {
                report(TaskTicket(event.origin, event.id, null), "declined")
                return
            }
            if (view?.active == true || view?.pending == true || (view?.ticket?.spoken != null && !view.finished)) {
                return
            }
            release() // An unsent manual form is not approval for this incoming draft.
            val here = local()
            current.value = TaskPanel(
                TaskTicket(conversation, event.id, event.text), compact = here,
                handoff = if (here && front != null && focused) Handoff.Offered else Handoff.None,
            )
            invalidateLookup()
        } else if (view != null && view.active && view.ticket.id == event.id && view.review == null && !view.cancelling) {
            val action = when (event.action) {
                "cancel" -> TaskAction.CANCEL
                "guide" -> if (view.canGuide && !view.busy) TaskAction.GUIDE else return
                else -> return
            }
            current.value = view.copy(review = TaskReview(action, event.text, submittedRev), visible = true)
        }
    }

    @Synchronized
    fun reviewStart(view: TaskPanel, invitation: String, remote: Boolean, typed: String) {
        if (!owns(view) || view.pending || view.active || view.finished || view.review != null) return
        val text = view.ticket.spoken ?: typed
        if (!WireCodec.taskText(text)) return
        val ride = try {
            parse(invitation, remote)
        } catch (_: Exception) {
            current.value = view.copy(notice = "초대 코드와 선택한 기기가 일치하는지 확인해 주세요.")
            return
        }
        device = ride
        val portStart = invitation.indexOf(':', "vr1:".length) + 1
        val port = invitation.substring(portStart, invitation.indexOf(':', portStart))
        current.value = view.copy(
            target = "${ride.address}:$port", remote = remote, goal = text, notice = null,
            review = TaskReview(TaskAction.START, text, 0),
        )
    }

    @Synchronized
    fun reviewGuide(view: TaskPanel, text: String) {
        if (!owns(view) || !view.canGuide || view.busy || view.review != null || !WireCodec.taskText(text)) return
        current.value = view.copy(review = TaskReview(TaskAction.GUIDE, text, submittedRev))
    }

    @Synchronized
    fun reviewCancel(view: TaskPanel) {
        if (!owns(view) || !view.active || view.cancelling || view.review != null) return
        current.value = view.copy(review = TaskReview(TaskAction.CANCEL, "", submittedRev))
    }

    /** A sheet dismissal has already hidden its window. Reopening it must create a fresh sheet. */
    @Synchronized
    fun sheetClosed(view: TaskPanel) {
        val latest = current.value ?: return
        if (view.ticket !== latest.ticket || view.handoff !== latest.handoff || latest.pending || !live() && !latest.finished) return
        if (latest.active) current.value = latest.copy(visible = false, review = null)
        else if (view.finished == latest.finished) dismiss(latest)
    }

    @Synchronized
    fun dismiss(view: TaskPanel) {
        if (!owns(view) || view.pending) return
        when {
            view.active -> current.value = if (view.review != null) view.copy(review = null) else view.copy(visible = false)
            else -> {
                if (!view.finished && view.ticket.spoken != null) report(view.ticket, "declined")
                release()
            }
        }
    }

    @Synchronized
    fun confirm(view: TaskPanel) {
        if (!owns(view) || view.busy) return
        val request = view.review ?: return
        val ride = device ?: return
        if (request.action == TaskAction.START) return start(view, ride, request)
        if (!view.active || view.cancelling) return
        if (request.action == TaskAction.GUIDE) {
            if (!view.canGuide || request.rev != view.progress?.rev) return
            if (view.localRun && (front == null || !local())) return
            submittedRev = request.rev + 1
        }
        val additions = if (view.localRun && request.action == TaskAction.GUIDE) view.additions + request.text else view.additions
        exchange(view.copy(review = null, cancelling = request.action == TaskAction.CANCEL, additions = additions), ride, request)
    }

    private fun start(view: TaskPanel, ride: TaskDevice, request: TaskReview) {
        if (view.remote && !vpn(ride.address)) {
            current.value = view.copy(notice = VPN_REQUIRED)
            return
        }
        used.add(view.ticket.id)
        if (!report(view.ticket, "active")) {
            val notice = "대화 연결이 끊겨서 요청을 보내지 않았어요."
            if (view.localRun) unsent(view, notice) else finish(view, RideStatus(0, 1, 0, "blocked"), notice, notify = false)
            return
        }
        exchange(view.copy(active = true, review = null), ride, request)
    }

    private fun unsent(view: TaskPanel, notice: String) {
        release()
        current.value = manualDraft(view.goal, notice)
    }

    @Synchronized
    fun refresh(view: TaskPanel) {
        if (!owns(view) || !view.active || view.busy) return
        exchange(view, device ?: return, TaskReview(TaskAction.STATUS, "", submittedRev))
    }

    private fun report(ticket: TaskTicket, state: String, press: Boolean = false) =
        send(ticket.origin, WireCodec.androidTaskState(ticket.id, state, press && knowsPress()))

    private fun exchange(view: TaskPanel, ride: TaskDevice, request: TaskReview) {
        poll?.cancel()
        poll = null
        val launching = view.localRun && request.action == TaskAction.START
        val epoch = foregroundEpoch
        if (launching) awaitingStart = true
        current.value = view.copy(busy = true, notice = null)
        scope.launch(io) {
            val service = if (launching) beforeLocalStart(view.ticket) else null
            exchanges.withLock {
                val routed = !view.remote || vpn(ride.address)
                synchronized(this@TaskControl) {
                    if (device !== ride || !live()) {
                        // The socket origin can disappear before its disconnect callback reaches us.
                        if (launching && device === ride) linkLost()
                        return@withLock
                    }
                    if (launching && current.value?.ticket !== view.ticket) return@withLock
                    // A pause while starting the service or waiting for an older exchange revokes
                    // this dispatch, even if the owner already came back in the meantime.
                    if (launching && (epoch != foregroundEpoch || front == null || !local())) {
                        awaitingStart = false
                        finish(view, uncertain(null), "작업을 시작하기 전에 화면이 바뀌었어요. 요청을 보내지 않았어요.")
                        return@withLock
                    }
                    if (launching && service?.ready != true) {
                        unsent(view, "백그라운드에서 작업을 확인할 수 없어 요청을 보내지 않았어요. 다시 확인해 주세요.")
                        report(view.ticket, "blocked")
                        return@withLock
                    }
                    if (launching) awaitingStart = false
                    if (request.action == TaskAction.CANCEL) cancelSent = true
                }
                val status = if (!routed) null else try {
                    when (request.action) {
                        TaskAction.START -> ride.start(request.text)
                        TaskAction.GUIDE -> ride.guide(request.rev, request.text)
                        TaskAction.CANCEL -> ride.cancel()
                        TaskAction.STATUS -> ride.status()
                    }
                } catch (_: Exception) {
                    null // Never expose or log the exception, even from a malformed response.
                }
                receive(ride, request.action, status, routed && (!view.remote || vpn(ride.address)))
            }
        }
    }

    @Synchronized
    private fun receive(ride: TaskDevice, action: TaskAction, status: RideStatus?, routed: Boolean) {
        val view = current.value ?: return
        if (device !== ride || !owns(view)) return
        val last = view.progress
        if (!routed) {
            finish(view, uncertain(last), VPN_REQUIRED + " Veloride에서 작업 상태를 직접 확인해 주세요.")
            return
        }
        if (status == null || !advances(last, status)) {
            if (++failures >= 3) {
                finish(view, uncertain(last))
                return
            }
            // Lost ACK: even a later successful poll never authorizes replaying a mutation.
            val limited = view.limited || action != TaskAction.STATUS
            current.value = view.copy(
                busy = false, limited = limited, review = view.review?.takeUnless { limited && it.action == TaskAction.GUIDE },
                notice = "응답을 확인하지 못했어요. 요청을 다시 보내지 않고 상태만 확인할게요.",
            )
        } else if (status.state in WireCodec.taskOutcomes) {
            finish(view, status)
            return
        } else {
            failures = 0
            val waiting = status.state == "approval" || status.state == "guidance" || status.state == "sharing"
            current.value = view.copy(
                progress = status, busy = false, visible = view.visible || (waiting && status.state != last?.state),
                review = view.review?.takeUnless { it.action == TaskAction.GUIDE && status.state != "running" },
            )
        }
        poll = scope.launch {
            pause()
            synchronized(this@TaskControl) {
                if (device === ride) current.value?.let { refresh(it) }
            }
        }
    }

    private fun advances(last: RideStatus?, next: RideStatus): Boolean {
        if (next.rev > submittedRev || next.rev < (last?.rev ?: 0) || next.steps < (last?.steps ?: 0)) return false
        if (next.rev != submittedRev && current.value?.limited != true) return false
        if (last == null) return next.seq > 0
        if (next.seq == last.seq) return next.rev == last.rev && next.state == last.state && next.steps == last.steps
        return next.seq > last.seq
    }

    private fun uncertain(last: RideStatus?) = RideStatus(last?.rev ?: 0, last?.seq ?: 1, last?.steps ?: 0, "uncertain")

    private fun finish(view: TaskPanel, status: RideStatus, notice: String? = null, notify: Boolean = true) {
        device?.close()
        device = null
        current.value = view.copy(progress = status, active = false, busy = false, cancelling = false, review = null, visible = true, notice = notice)
        if (!notify || !report(view.ticket, status.state, status.press)) return
        val approval = view.handoff as? Handoff.Accepted ?: return
        val text = status.text ?: return
        if (!approval.spoken || status.state != "reply" || view.remote || !live() || !canRead() || !local() || !WireCodec.taskText(text)) return
        protectReading(view.ticket.origin, view.ticket.id)
        if (!send(view.ticket.origin, WireCodec.androidTaskAnswer(view.ticket.id, text))) endReading()
    }

    private fun protectReading(link: Long, id: String) {
        readingId = id
        reading.value = true
        beginReading()
        watchdog = scope.launch(io) {
            speechDeadline()
            // Expiry revokes this source; it does NOT itself unlock casting. Link loss must drain audio first.
            if (synchronized(this@TaskControl) { conversation == link && readingId == id }) revoke(link)
        }
    }

    private companion object {
        const val VPN_REQUIRED = "대상 기기로 연결되는 VPN이 필요해요."
    }
}
