package io.github.yhzion.velody.voice

/**
 * The call audio mode of one conversation (#90). It is entered once when the conversation opens, with
 * the headset or speaker route the boss chose, and left when the conversation ends. In between the sound
 * is routed again only when an output device comes or goes: Velody starting or stopping to speak changes
 * nothing, so the route never flips within a conversation.
 */
internal class CallMode(private val port: Port) {
    /** What the phone's audio manager is asked for; the real one lives in [DuplexAudio]. */
    interface Port {
        fun enter()

        fun reroute()

        fun leave()
    }

    var on: Boolean = false
        private set

    /** How often the sound was routed: once on entering, then once per change of output device. */
    var routes: Int = 0
        private set

    fun enter() {
        if (on) return
        on = true
        routes++
        port.enter()
    }

    /** An output device came or went while the conversation is open. */
    fun outputChanged() {
        if (!on) return
        routes++
        port.reroute()
    }

    fun leave() {
        if (!on) return
        on = false
        port.leave()
    }
}
