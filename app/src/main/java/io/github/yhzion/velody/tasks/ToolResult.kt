package io.github.yhzion.velody.tasks

// Private answer text and observations stay on the phone. A setter return or lack of
// exception is not confirmation. Verification must name the stage actually observed.
internal sealed class ToolResult {
    enum class Evidence { READBACK, CALLBACK }
    enum class Stage { PREPARE, READ, DISPATCH, VERIFY, CONNECTION, SEND, DELIVERY }

    class Answer(val text: String, val current: () -> Boolean = { true }) : ToolResult()
    class Verified(val evidence: Evidence) : ToolResult()
    class Unverified(val stage: Stage) : ToolResult()
    class Failed(val stage: Stage) : ToolResult()
    class Unavailable(val reason: String) : ToolResult()
    object Ambiguous : ToolResult()

    // Only after every part has a matching successful sent report. No implied delivery.
    class Sent(val delivery: Delivery) : ToolResult()
    enum class Delivery { DELIVERED, FAILED, NO_REPORT, UNSUPPORTED }
}

// R: eligible local read. W: only after separate approval and a live binding recheck.
// X is a local refusal and must never be dispatched.
internal fun interface PhoneToolExecutor {
    suspend fun execute(command: PhoneCommand): ToolResult
}
