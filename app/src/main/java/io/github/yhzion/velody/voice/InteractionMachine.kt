package io.github.yhzion.velody.voice

/** LOCAL is private on-device detection. MUTED is a live turn sending silence only. */
enum class CaptureMode { OFF, FULL, MUTED, LOCAL }

/**
 * Pure state machine for the interaction mode. The microphone is muted or not. Unmuted is [Mode.CONTINUOUS]. While it is
 * muted he is heard for as long as he holds the screen: that opens one exchange ([Mode.TAP]), which goes on without his
 * voice when he lets go, until the gateway ends it. The server `mode` message is authoritative once the gateway has
 * answered all that he did; what he does only decides which `set_mode` the phone requests.
 */
class InteractionMachine {
    sealed interface Event {
        data object OrbTap : Event
        data object Hold : Event
        data object Release : Event
        data object MuteToggle : Event

        /** The button of the notification: all of it ends at once. */
        data object Stop : Event

        data class ServerMode(val mode: Mode, val reason: String = "") : Event
        data object Connected : Event
        data object Disconnected : Event
    }

    data class Transition(
        val mode: Mode,
        val sendSetMode: Boolean,
        val capture: CaptureMode,
        val reason: String = "",
    )

    @Volatile
    var mode: Mode = Mode.IDLE
        private set
    var connected: Boolean = false
        private set

    /** His finger is on the screen to talk. The gateway may end an exchange meanwhile and open the next one for it. */
    @Volatile
    var held = false
        private set

    /**
     * The reasons of the modes the gateway was asked for and has not answered yet. It answers all of them, in order and
     * with the reason: a mode that comes before the last answer was sent before it knew what he has done meanwhile.
     */
    private val asked = ArrayDeque<String>()

    /** He holds the screen and the exchange is open: what he says is for her. */
    val talking: Boolean get() = held && mode == Mode.TAP

    /** What the microphone does while the gateway link is [link]: the conversation ends with the link, so the
     * call audio mode and the microphone go with it and come back with the link. */
    fun captureWhile(link: Connection, policy: CaptureMode = capturePolicy()): CaptureMode =
        if (link == Connection.ONLINE) policy else CaptureMode.OFF

    fun capturePolicy(): CaptureMode = when (mode) {
        Mode.CONTINUOUS -> CaptureMode.FULL
        Mode.TAP -> if (held) CaptureMode.FULL else CaptureMode.MUTED
        Mode.IDLE -> CaptureMode.OFF
    }

    @Synchronized
    internal fun localOnly() {
        asked.clear()
        held = false
        mode = Mode.IDLE
    }

    /** His touches and the gateway's words come on threads of their own. */
    @Synchronized
    fun onEvent(event: Event): Transition {
        var reason: String? = null
        when (event) {
            Event.OrbTap -> when (mode) {
                Mode.IDLE -> Unit
                Mode.TAP -> {
                    mode = Mode.IDLE
                    reason = "orb_tap_cancel"
                }

                Mode.CONTINUOUS -> reason = "orb_tap" // the conversation stays; the gateway hears that he turns to her
            }

            Event.Hold -> if (connected && mode != Mode.CONTINUOUS) {
                held = true
                mode = Mode.TAP
                reason = "orb_hold"
            }

            Event.Release -> held = false

            Event.MuteToggle -> if (mode != Mode.CONTINUOUS) {
                mode = Mode.CONTINUOUS
                reason = "orb_unmute"
            } else {
                // What she is saying or looking up goes on to its end; without the link there is nothing to go on.
                mode = if (connected) Mode.TAP else Mode.IDLE
                reason = "mute"
            }

            Event.Stop -> {
                mode = Mode.IDLE
                reason = "service_stop"
            }

            is Event.ServerMode -> {
                repeat(asked.indexOf(event.reason) + 1) { asked.removeFirst() }
                if (asked.isEmpty()) mode = event.mode
                return Transition(mode, sendSetMode = false, capturePolicy(), event.reason)
            }

            Event.Connected -> connected = true

            Event.Disconnected -> {
                connected = false
                held = false
                asked.clear() // the next session answers only what it is asked itself
                if (mode == Mode.TAP) mode = Mode.IDLE // the exchange is gone with the session that answered it
            }
        }
        if (reason != null && connected) asked.addLast(reason)
        return Transition(mode, sendSetMode = reason != null, capturePolicy(), reason.orEmpty())
    }
}
