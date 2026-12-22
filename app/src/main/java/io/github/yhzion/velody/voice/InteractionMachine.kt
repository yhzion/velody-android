package io.github.yhzion.velody.voice

/** How the microphone should behave in the current mode. */
enum class CaptureMode { OFF, FULL }

/**
 * Pure state machine for the interaction mode. The server `mode` message is authoritative for the
 * mode; orb gestures decide what `set_mode` the phone requests. The microphone opens only by the
 * person's gesture (tap or long press on the orb), so an idle Velody, and one the server moved into
 * a mode on its own (a report or a workstation message), keeps it closed for other apps. The server
 * ending the mode (idle) closes it too.
 */
class InteractionMachine {
    sealed interface Event {
        data object OrbTap : Event
        data object OrbLongPress : Event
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

    var mode: Mode = Mode.IDLE
        private set
    var connected: Boolean = false
        private set

    /** Whether the person opened the microphone here: it closes when the server ends the mode or the person cancels. */
    var listening: Boolean = false
        private set

    /** The microphone is open only for a conversation the person opened while the server is connected. */
    fun capturePolicy(): CaptureMode = if (listening && connected) CaptureMode.FULL else CaptureMode.OFF

    fun onEvent(event: Event): Transition {
        var sendSetMode = false
        var reason = ""
        when (event) {
            Event.OrbTap -> if (!listening) {
                // A closed microphone: the tap opens it, even when the server is already in a mode of its own.
                listening = true
                mode = Mode.TAP
                sendSetMode = true
                reason = "orb_tap"
            } else when (mode) {
                Mode.TAP -> {
                    listening = false
                    mode = Mode.IDLE
                    sendSetMode = true
                    reason = "orb_tap_cancel"
                }

                Mode.CONTINUOUS -> {
                    mode = Mode.TAP
                    sendSetMode = true
                    reason = "orb_tap"
                }

                Mode.IDLE -> listening = false
            }

            Event.OrbLongPress -> when {
                listening && mode == Mode.CONTINUOUS -> Unit

                else -> {
                    listening = true
                    mode = Mode.CONTINUOUS
                    sendSetMode = true
                    reason = "orb_long_press"
                }
            }

            is Event.ServerMode -> {
                mode = event.mode
                if (event.mode == Mode.IDLE) listening = false
                reason = event.reason
            }

            Event.Connected -> connected = true

            Event.Disconnected -> connected = false
        }
        return Transition(mode = mode, sendSetMode = sendSetMode, capture = capturePolicy(), reason = reason)
    }
}
