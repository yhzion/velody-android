package io.github.yhzion.velody.voice

/** How the microphone should behave in the current mode. */
enum class CaptureMode { OFF, FULL, GATED }

/**
 * Pure state machine for the interaction mode. The server `mode` message is authoritative;
 * orb gestures only decide what `set_mode` the phone requests.
 */
class InteractionMachine(wakeEnabled: Boolean = true) {
    sealed interface Event {
        data object OrbTap : Event
        data object OrbLongPress : Event
        data class ServerMode(val mode: Mode, val reason: String = "") : Event
        data class WakeToggle(val on: Boolean) : Event
        data object Connected : Event
        data object Disconnected : Event
    }

    data class Transition(
        val mode: Mode,
        val sendSetMode: Boolean,
        val capture: CaptureMode,
        val reason: String = "",
    )

    var mode: Mode = Mode.IDLE
        private set
    var wakeEnabled: Boolean = wakeEnabled
        private set
    var connected: Boolean = false
        private set

    /** What the microphone does while the gateway link is [link]: the conversation ends with the link, so the
     * call audio mode and the microphone go with it and come back with the link. */
    fun captureWhile(link: Connection, policy: CaptureMode = capturePolicy()): CaptureMode =
        if (link == Connection.ONLINE) policy else CaptureMode.OFF

    fun capturePolicy(): CaptureMode = when (mode) {
        Mode.TAP, Mode.CONTINUOUS -> CaptureMode.FULL
        Mode.IDLE -> if (wakeEnabled) CaptureMode.GATED else CaptureMode.OFF
    }

    fun onEvent(event: Event): Transition {
        var sendSetMode = false
        var reason = ""
        when (event) {
            Event.OrbTap -> when (mode) {
                Mode.IDLE -> {
                    mode = Mode.TAP
                    sendSetMode = true
                    reason = "orb_tap"
                }

                Mode.TAP -> {
                    mode = Mode.IDLE
                    sendSetMode = true
                    reason = "orb_tap_cancel"
                }

                Mode.CONTINUOUS -> {
                    mode = Mode.TAP
                    sendSetMode = true
                    reason = "orb_tap"
                }
            }

            Event.OrbLongPress -> when (mode) {
                Mode.IDLE, Mode.TAP -> {
                    mode = Mode.CONTINUOUS
                    sendSetMode = true
                    reason = "orb_long_press"
                }

                Mode.CONTINUOUS -> Unit
            }

            is Event.ServerMode -> {
                mode = event.mode
                reason = event.reason
            }

            is Event.WakeToggle -> wakeEnabled = event.on

            Event.Connected -> connected = true

            Event.Disconnected -> connected = false
        }
        return Transition(mode = mode, sendSetMode = sendSetMode, capture = capturePolicy(), reason = reason)
    }
}
