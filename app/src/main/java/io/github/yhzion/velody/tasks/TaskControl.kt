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
) {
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
) {
    private val current = MutableStateFlow<TaskPanel?>(null)
    val panel: StateFlow<TaskPanel?> = current
    private var conversation = 0L
    private val used = mutableSetOf<String>()
    private var device: TaskDevice? = null
    private val exchanges = Mutex()
    private var poll: Job? = null
    private var failures = 0
    private var submittedRev = 0
    private var cancelSent = false

    /** Binding happens only after hello. A closed or superseded socket cannot come back to life.
     * A result is only read. It has no device and no say in a conversation, so it waits for the owner through a reconnect. */
    @Synchronized
    fun bind(link: Long) {
        if (link == conversation || link != 0L && link != origin()) return
        if (current.value?.finished != true) release()
        used.clear()
        conversation = link
    }

    /** Velody is turned off. Nothing stays, not even a result. */
    @Synchronized
    fun close() {
        release()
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
        cancelSent = false
        device = null
        current.value = null
        submittedRev = 0
        failures = 0
        if (ride == null) return
        if (old == null || !old.active) {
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
    fun open(): Boolean {
        if (!live()) return false
        current.value = current.value?.copy(visible = true) ?: TaskPanel(
            TaskTicket(conversation, UUID.randomUUID().toString().replace("-", ""), null),
        )
        return true
    }

    @Synchronized
    fun draft(event: ServerEvent.AndroidTask) {
        if (!live() || event.origin != conversation) return
        val view = current.value
        if (event.action == "start") {
            if (event.id in used) return
            if (view?.active == true || (view?.ticket?.spoken != null && !view.finished)) {
                used.add(event.id)
                return
            }
            release() // An unsent manual form is not approval for this incoming draft.
            used.add(event.id)
            current.value = TaskPanel(TaskTicket(conversation, event.id, event.text))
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
        if (!owns(view) || view.active || view.finished || view.review != null) return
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
        if (view.ticket !== latest.ticket || !live() && !latest.finished) return
        if (latest.active) current.value = latest.copy(visible = false, review = null)
        else if (view.finished == latest.finished) dismiss(latest)
    }

    @Synchronized
    fun dismiss(view: TaskPanel) {
        if (!owns(view)) return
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
        if (request.action == TaskAction.START) {
            if (view.remote && !vpn(ride.address)) {
                current.value = view.copy(notice = VPN_REQUIRED)
                return
            }
            used.add(view.ticket.id)
            if (!report(view.ticket, "active")) {
                finish(view, RideStatus(0, 1, 0, "blocked"), "대화 연결이 끊겨서 요청을 보내지 않았어요.", notify = false)
                return
            }
        } else {
            if (!view.active || view.cancelling) return
            if (request.action == TaskAction.GUIDE) {
                if (!view.canGuide || request.rev != view.progress?.rev) return
                submittedRev = request.rev + 1
            }
        }
        exchange(view.copy(active = true, review = null, cancelling = request.action == TaskAction.CANCEL), ride, request)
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
        current.value = view.copy(busy = true, notice = null)
        scope.launch(io) {
            exchanges.withLock {
                val routed = !view.remote || vpn(ride.address)
                synchronized(this@TaskControl) {
                    if (device !== ride || !live()) return@withLock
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
        if (notify) report(view.ticket, status.state, status.press)
    }

    private companion object {
        const val VPN_REQUIRED = "대상 기기로 연결되는 VPN이 필요해요."
    }
}
