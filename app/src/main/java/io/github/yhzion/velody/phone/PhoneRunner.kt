package io.github.yhzion.velody.phone

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive

internal class PhoneRunner {
    suspend fun run(
        port: PhonePort,
        trusted: TrustedTarget,
        steps: List<Step>,
        allowed: () -> Boolean,
        point: suspend (Box) -> Boolean,
        clear: () -> Unit,
    ): Result {
        val context = currentCoroutineContext()
        var window: Int? = null
        var stopped: Result? = null
        var pending = false

        val remembered = HashMap<String, Node>()
        fun remember(step: Step, screen: Screen) {
            if (step.operation == Operation.INPUT || step.operation == Operation.SELECT) {
                remembered[step.target] = screen.nodes.single { it.id == step.target }
            }
        }

        fun stop(): Result? {
            val id = window
            if (stopped == null) {
                if (!context.isActive) return Result.CANCELLED.also { stopped = it }
                val safe = id == null || trusted.safeWindow(id)
                if (!context.isActive || !allowed()) stopped = Result.CANCELLED
                else if (!safe) stopped = Result.REFUSED
            }
            return stopped
        }
        val gate = { stop() == null }

        try {
            stop()?.let { return it }
            val plan = steps.toList()
            if (plan.isEmpty() || trusted.app.isBlank() || plan.any { !trusted.permits(it) }) {
                return Result.NEEDS_USER
            }
            for (step in plan) {
                stop()?.let { return it }
                val before = port.observe()
                stop()?.let { return it }
                val fresh = if (before == null) {
                    // Never relaunch over a window lost during the request.
                    if (window != null || step.operation != Operation.OPEN) return Result.REFUSED
                    null
                } else {
                    if (window != null && window != before.window) return Result.REFUSED
                    if (before.drifted(remembered)) return Result.CANCELLED
                    before.problem(trusted)?.let { return it }
                    window = before.window
                    if (step.satisfied(before)) {
                        remember(step, before)
                        continue
                    }

                    // Freeze the whole observation across pointing, independent of traversal order.
                    val nodes = before.nodes.associateBy(Node::id)
                    val target = nodes[step.target] ?: return Result.NEEDS_USER
                    if (!point(target.bounds)) return Result.NEEDS_USER
                    delay(100)
                    stop()?.let { return it }
                    val now = port.observe()
                    stop()?.let { return it }
                    if (now == null || now.window != before.window) return Result.REFUSED
                    if (now.drifted(remembered)) return Result.CANCELLED
                    now.problem(trusted)?.let { return it }
                    if (!now.matches(nodes)) return Result.REFUSED
                    now
                }

                // Called inside dispatch; the port owns the last live-grant check.
                val commit = {
                    val permitted = context.isActive && stopped == null
                    if (permitted) pending = true
                    permitted
                }
                val acknowledged = if (fresh == null) {
                    stop()?.let { return it }
                    port.open(commit)
                } else {
                    val target = fresh.nodes.single { it.id == step.target }
                    stop()?.let { return it }
                    port.perform(fresh, target, step, commit)
                }
                if (!pending) return stop() ?: Result.REFUSED
                if (!acknowledged) return Result.UNKNOWN
                val verified = verify(port, trusted, step, window, remembered, gate) ?: return Result.UNKNOWN
                window = verified.window
                remember(step, verified)
                pending = false
            }
            return stop() ?: Result.APPLIED
        } catch (_: CancellationException) {
            return if (pending) Result.UNKNOWN else Result.CANCELLED
        } catch (_: SecurityException) {
            return if (pending) Result.UNKNOWN else Result.REFUSED
        } catch (_: IllegalStateException) {
            return if (pending) Result.UNKNOWN else Result.REFUSED
        } finally {
            clear()
        }
    }

    // Poll only observations, starting immediately. Only OPEN may start without a window.
    private suspend fun verify(
        port: PhonePort,
        trusted: TrustedTarget,
        step: Step,
        window: Int?,
        remembered: Map<String, Node>,
        gate: () -> Boolean,
    ): Screen? {
        var previousWindow: Int? = null
        var previousNodes: Map<String, Node>? = null
        repeat(21) { attempt ->
            if (attempt > 0) delay(75)
            if (!gate()) return null
            val after = port.observe()
            if (!gate()) return null
            if (after == null) {
                if (window != null) return null
            } else {
                if (window != null && after.window != window) return null
                if (after.problem(trusted) != null) return null
                if (after.drifted(remembered)) return null
                if (step.satisfied(after)) {
                    val nodes = previousNodes
                    if (after.window == previousWindow && nodes != null && after.matches(nodes)) return after
                    previousWindow = after.window
                    previousNodes = after.nodes.associateBy(Node::id)
                    return@repeat
                }
            }
            previousNodes = null
        }
        return null
    }
}

private fun Screen.matches(snapshot: Map<String, Node>): Boolean =
    nodes.size == snapshot.size && nodes.all { snapshot[it.id] == it }

private fun Screen.drifted(remembered: Map<String, Node>): Boolean = nodes.any { node ->
    val earlier = remembered[node.id] ?: return@any false
    if (earlier.operation == Operation.INPUT) node.value != earlier.value else node.selected != earlier.selected
}

private fun TrustedTarget.permits(step: Step): Boolean {
    fun known(id: String, operation: Operation? = null): Boolean {
        val prefix = "$app:id/"
        if (!id.startsWith(prefix) || id.length == prefix.length) return false
        val role = role(id) ?: return false
        return role != Operation.OPEN && (operation == null || role == operation) &&
            !expectedLabel(id).isNullOrBlank()
    }
    if (step.operation != Operation.INPUT && step.value.isNotEmpty()) return false
    if (step.operation != Operation.OPEN && !known(step.target, step.operation)) return false
    return when (step.operation) {
        Operation.OPEN -> (step.target.isEmpty() || step.target == app) && step.expected.isEmpty()
        Operation.READ -> step.expected.isEmpty() || step.expected == expectedLabel(step.target)
        Operation.SCROLL -> step.expected != step.target && known(step.expected)
        Operation.INPUT -> step.value.isNotBlank() && step.value.length <= 256 &&
            step.value.none { it.isISOControl() } && step.expected.isEmpty()
        Operation.SELECT -> step.expected.isEmpty()
    }
}

private fun Screen.problem(trusted: TrustedTarget): Result? {
    if (app != trusted.app || !trusted.safeWindow(window)) return Result.REFUSED
    val ids = HashSet<String>()
    for (node in nodes) {
        val box = node.bounds
        if (!ids.add(node.id) || box.left >= box.right || box.top >= box.bottom) return Result.REFUSED
        if (node.operation != trusted.role(node.id) || node.label.isBlank() ||
            node.label != trusted.expectedLabel(node.id)
        ) return Result.NEEDS_USER
    }
    return null
}

// Called only on an attested screen with unique IDs and exact local role/label matches.
private fun Step.satisfied(screen: Screen): Boolean = when (operation) {
    Operation.OPEN -> true
    Operation.READ -> screen.nodes.any { it.id == target }
    Operation.SCROLL -> screen.nodes.any { it.id == expected }
    Operation.INPUT -> screen.nodes.any { it.id == target && it.value == value }
    Operation.SELECT -> screen.nodes.any { it.id == target && it.selected }
}
