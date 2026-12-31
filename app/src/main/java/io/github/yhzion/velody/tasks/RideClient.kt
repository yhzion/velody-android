package io.github.yhzion.velody.tasks

import java.io.IOException
import java.math.BigInteger
import java.net.Socket
import java.security.SecureRandom

// Deliberately not data classes: neither credentials nor findings belong in diagnostics.
internal class RideStatus(
    val rev: Int,
    val seq: Int,
    val steps: Int,
    val state: String,
    val text: String? = null,
    /** Blocked before a button that only the owner presses. */
    val press: Boolean = false,
)

private val RideStatus.terminal: Boolean
    get() = state != "approval" && state != "running" && state != "guidance" && state != "sharing"

internal class RideClient private constructor(private val wire: RideWire, private var invitationKey: String?) {
    val address: String get() = wire.address

    private val id = BigInteger(128, SecureRandom()).toString(16).padStart(32, '0')
    private var token: String? = null
    private var last: RideStatus? = null
    private var submittedRev = 0
    private var recoveryOnly = false

    companion object {
        fun parse(invitation: String, remote: Boolean, bind: ((Socket, String) -> Unit)? = null): RideClient = privateIO {
            require(invitation.length in 106..113)
            val parts = invitation.split(':')
            require(parts.size == 5 && parts[0] == "vr1")
            rideKeyBytes(parts[4])
            RideClient(RideWire(parts[1], parts[2], parts[3], remote, bind), parts[4])
        }
    }

    @Synchronized
    fun start(text: String): RideStatus = privateIO {
        val secret = requireNotNull(invitationKey)
        val goal = quoteRideText(text)
        invitationKey = null // Even a lost claim reply must not lead to another claim.
        token = wire.claim(secret)
        request("start", quotedText = goal)
    }

    @Synchronized
    fun status(): RideStatus = privateIO { request("status") }

    @Synchronized
    fun guide(rev: Int, text: String): RideStatus = privateIO {
        val current = requireNotNull(last)
        require(!recoveryOnly && current.state == "running" && current.rev == rev)
        require(rev < 4 && current.seq < Int.MAX_VALUE)
        val addition = quoteRideText(text)
        submittedRev = rev + 1
        request("guide", rev, addition)
    }

    @Synchronized
    fun cancel(): RideStatus = privateIO { request("cancel") }

    private fun request(op: String, rev: Int? = null, quotedText: String? = null): RideStatus {
        val previous = last
        if (previous != null && previous.terminal) return previous
        val key = requireNotNull(token)

        // Keep the id and token on an ambiguous exchange, but never resend a mutation.
        // A later explicit status/cancel can observe either side of an unacknowledged guide.
        val alreadyRecovering = recoveryOnly
        recoveryOnly = true
        val next = wire.request(op, key, id, rev, quotedText)
        require(next.rev <= submittedRev && (op != "guide" || next.rev == submittedRev))
        require(op != "cancel" || next.terminal)
        if (previous != null) {
            require(next.rev >= previous.rev && next.seq >= previous.seq && next.steps >= previous.steps)
            if (next.seq == previous.seq) {
                require(next.rev == previous.rev && next.steps == previous.steps &&
                    next.state == previous.state && next.text == previous.text && next.press == previous.press)
            }
            if (next.state == "approval") require(previous.state == "approval")
            if (next.state == "guidance" && next.rev == previous.rev) require(previous.state == "guidance")
        }
        recoveryOnly = alreadyRecovering
        last = next
        if (next.terminal) token = null
        return next
    }

    fun close() {
        // Interrupt an in-flight handshake/read before taking the operation lock.
        wire.close()
        synchronized(this) {
            invitationKey = null
            token = null
            last = null
        }
    }
}

// Socket, TLS and decoding exceptions can include peer details or the offending input.
// Do not propagate even a cause or a suppressed close exception across this boundary.
private inline fun <T> privateIO(block: () -> T): T = try {
    block()
} catch (_: Exception) {
    throw IOException()
}
