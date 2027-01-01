package io.github.yhzion.velody.tasks

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.RouteInfo
import android.os.Build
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

    /** Recheck at capture startup and each outgoing packet, independently of Compose. */
    val blocksCast get() = current.value != null || reading.value

    @Synchronized
    fun casting(source: Any, on: Boolean): Boolean {
        if (!on) casts.remove(source)
        else if (blocksCast) return false
        else casts.add(source)
        return true
    }

    @Synchronized
    fun welcome(event: ServerEvent.Welcome) {
        if (live() && event.origin == conversation) speaks = event.taskSpeech
    }

    private fun canRead() = speaks && !reading.value && casts.isEmpty() && privateRoute()

    @Synchronized
    fun speechEnd(event: ServerEvent.TaskSpeechEnd) {
        if (live() && event.origin == conversation && event.id == readingId) endReading()
    }

    /** A new ticket, closing the result and ordinary voice states cannot lift this lock. */
    private fun endReading() {
        if (readingId == null) return
        watchdog?.cancel()
        watchdog = null
        readingId = null
        scope.launch(io) {
            drainReading()
            reading.value = false
        }
    }

    /** Binding happens only after hello. A closed or superseded socket cannot come back to life.
     * A result is only read. It has no device and no say in a conversation, so it waits for the owner through a reconnect. */
    @Synchronized
    fun bind(link: Long) {
        if (link == conversation || link != 0L && link != origin()) return
        speaks = false
        endReading()
        // Only the unsent words survive a pending handoff, whether or not we pass through bind(0).
        val view = current.value
        if (view?.pending == true || awaitingStart) interruptedGoal = view?.goal
        if (current.value?.finished != true) release()
        used.clear()
        conversation = link
        val goal = interruptedGoal
        if (goal != null && live()) {
            interruptedGoal = null
            current.value = manualDraft(goal, "대화 연결이 바뀌어 요청을 보내지 않았어요. 내용을 다시 확인해 주세요.")
        }
    }

    /** Velody is turned off. Nothing stays, not even a result. */
    @Synchronized
    fun close() {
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

    /** The top-resumed task owns launches. Its own sheet can have the window focus for a typed tap. */
    @Synchronized
    fun foreground(owner: Int, hasFocus: Boolean) {
        if (front != owner) foregroundEpoch++
        if (front != owner || !hasFocus && focused) withdraw()
        front = owner
        focused = hasFocus
        val view = current.value ?: return
        if (view.handoff == Handoff.None && !view.compact && view.ticket.spoken != null && view.review == null &&
            !view.active && !view.finished && view.notice == null && local()
        ) current.value = view.copy(compact = true)
    }

    @Synchronized
    fun pause(owner: Int) {
        if (front != owner) return
        foregroundEpoch++
        front = null
        focused = false
        withdraw()
    }

    private fun withdraw() {
        val view = current.value ?: return
        if (view.handoff == Handoff.Offered) current.value = view.copy(handoff = Handoff.None)
    }

    @Synchronized
    fun offer(view: TaskPanel, typed: String) {
        if (!owns(view) || view.pending || view.active || view.finished || view.review != null || front == null) return
        val goal = view.ticket.spoken ?: typed
        if (!WireCodec.taskText(goal)) return
        val draft = view.copy(goal = goal, notice = null)
        current.value = if (local()) draft.copy(handoff = Handoff.Offered) else fallback(draft)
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
        return true
    }

    @Synchronized
    fun draft(event: ServerEvent.AndroidTask) {
        if (!live() || event.origin != conversation || !WireCodec.taskText(event.text)) return
        val view = current.value
        if (event.action == "start") {
            if (event.id in used) return
            if (view?.active == true || view?.pending == true || (view?.ticket?.spoken != null && !view.finished)) {
                used.add(event.id)
                return
            }
            release() // An unsent manual form is not approval for this incoming draft.
            used.add(event.id)
            val here = local()
            current.value = TaskPanel(
                TaskTicket(conversation, event.id, event.text), compact = here,
                handoff = if (here && front != null && focused) Handoff.Offered else Handoff.None,
            )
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
        reading.value = true
        readingId = view.ticket.id
        beginReading()
        val link = view.ticket.origin
        val id = view.ticket.id
        watchdog = scope.launch(io) {
            speechDeadline()
            // Expiry revokes this source; it does NOT itself unlock casting. Link loss must drain audio first.
            if (synchronized(this@TaskControl) { conversation == link && readingId == id }) revoke(link)
        }
        if (!send(link, WireCodec.androidTaskAnswer(id, text))) endReading()
    }

    private companion object {
        const val VPN_REQUIRED = "대상 기기로 연결되는 VPN이 필요해요."
    }
}
