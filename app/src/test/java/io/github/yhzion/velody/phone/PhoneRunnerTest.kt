package io.github.yhzion.velody.phone

import android.content.ComponentName
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PhoneRunnerTest {
    private class Fixture(alternate: Boolean = false, private val lag: Int = 0) : PhonePort {
        val app = if (alternate) "local.gallery" else "local.library"
        private val x = if (alternate) 175 else 12
        val title = Node("$app:id/title", "Library", Box(x, 5, x + 80, 40), Operation.READ)
        val field = Node("$app:id/filter", "Filter", Box(x, 50, x + 90, 95), Operation.INPUT)
        val panel = Node("$app:id/styles", "Styles", Box(x, 100, x + 120, 310), Operation.SCROLL)
        val option = Node("$app:id/grid", "Grid", Box(x, 205, x + 80, 255), Operation.SELECT)
        val initial = Screen(app, if (alternate) 23 else 17,
            if (alternate) listOf(panel, field, title) else listOf(title, field, panel))
        val open = Step(Operation.OPEN)
        val read = Step(Operation.READ, title.id)
        val input = Step(Operation.INPUT, field.id, value = "Blue")
        val scroll = Step(Operation.SCROLL, panel.id, expected = option.id)
        val select = Step(Operation.SELECT, option.id)

        var safe = true
        var unlocked = true
        var running = true
        private val trusted = object : TrustedTarget {
            private val rules = listOf(title, field, panel, option).associateBy(Node::id)
            override val app = this@Fixture.app
            override val component = ComponentName(app, "$app.Main")
            override fun safeWindow(window: Int): Boolean {
                gateSamples++
                return safe && window == initial.window
            }
            override fun role(id: String) = rules[id]?.operation
            override fun expectedLabel(id: String) = rules[id]?.label
        }

        var screen: Screen? = initial
        var onPoint: () -> Unit = {}
        var beforeDispatch: () -> Unit = {}
        var effect: (Screen) -> Screen? = { it }
        var ack = true
        var dispatchAllowed = true
        var pointerVisible = true
        private var gateSamples = 0
        var observations = 0
        val points = mutableListOf<Box?>()
        val actions = mutableListOf<Operation>()
        private val transitions = ArrayDeque<Screen?>()

        fun frames(vararg screens: Screen) { transitions.addAll(screens.asList()) }

        suspend fun drive(vararg steps: Step) = PhoneRunner().run(this, trusted, steps.asList(),
            allowed = { gateSamples++; unlocked && running },
            point = { box ->
                points.add(box)
                onPoint()
                pointerVisible
            },
            clear = { points.add(null) },
        )

        override fun observe(): Screen? {
            observations++
            if (transitions.isNotEmpty()) screen = transitions.removeFirst()
            return screen
        }

        override fun open(allowed: () -> Boolean) = send(Operation.OPEN, initial, allowed)

        override fun perform(before: Screen, target: Node, step: Step, allowed: () -> Boolean): Boolean {
            assertTrue(before == screen && before.nodes.single { it.id == step.target } === target)
            val nodes = when (step.operation) {
                Operation.INPUT -> before.nodes.map { if (it == target) it.copy(value = step.value) else it }
                Operation.SELECT -> before.nodes.map { if (it == target) it.copy(selected = true) else it }
                Operation.SCROLL -> listOf(option) + before.nodes
                else -> throw AssertionError("Unexpected action")
            }
            return send(step.operation, before.copy(nodes = nodes), allowed)
        }

        private fun send(operation: Operation, next: Screen, allowed: () -> Boolean): Boolean {
            beforeDispatch()
            if (!running || !unlocked || (operation != Operation.OPEN && !safe) || !dispatchAllowed) return false
            val beforeCommit = gateSamples
            val committed = allowed()
            assertEquals(beforeCommit, gateSamples)
            if (!committed) return false
            actions.add(operation)
            val result = effect(next)
            repeat(lag) { transitions.addLast(screen) }
            if (lag == 0) screen = result else transitions.addLast(result)
            return ack
        }
    }

    @Test fun instantAndDelayedLayoutsFollowLocalIdsAndSkipSatisfiedSteps() = runTest {
        for (alternate in listOf(false, true)) with(Fixture(alternate, if (alternate) 3 else 0)) {
            screen = null
            val path = if (alternate) listOf(scroll, select, input) else listOf(input, scroll, select)
            val plan = (listOf(open, read) + path).toTypedArray()
            assertEquals(Result.APPLIED, drive(*plan))
            assertEquals(listOf(Operation.OPEN) + path.map { it.operation }, actions)
            val boxes = if (alternate) listOf(panel.bounds, option.bounds, field.bounds)
                else listOf(field.bounds, panel.bounds, option.bounds)
            assertEquals(boxes + listOf(null), points)
            assertEquals(Result.APPLIED, drive(*plan))
            assertEquals(listOf(Operation.OPEN) + path.map { it.operation }, actions)
        }
    }

    @Test fun traversalOrderIsNotIdentityButChangingAnotherControlIsTakeover() = runTest {
        with(Fixture()) {
            onPoint = { screen = initial.copy(nodes = initial.nodes.reversed().map { it.copy() }) }
            assertEquals(Result.APPLIED, drive(input))
            assertEquals(listOf(Operation.INPUT), actions)
        }
        with(Fixture()) {
            val mutable = initial.nodes.toMutableList()
            screen = initial.copy(nodes = mutable)
            onPoint = { mutable[mutable.indexOf(field)] = field.copy(value = "Changed") }
            assertEquals(Result.REFUSED, drive(scroll))
            assertTrue(actions.isEmpty())
            assertEquals(listOf(panel.bounds, null), points)
        }
    }

    @Test fun duplicateMovedOrReplacedTargetsCannotBeActedOn() = runTest {
        with(Fixture()) {
            screen = initial.copy(nodes = initial.nodes + field.copy(bounds = title.bounds))
            assertEquals(Result.REFUSED, drive(input))
            assertTrue(actions.isEmpty())
        }
        with(Fixture()) {
            onPoint = { screen = initial.copy(nodes = initial.nodes.map {
                if (it == field) it.copy(bounds = panel.bounds) else it
            }) }
            assertEquals(Result.REFUSED, drive(input))
            assertTrue(actions.isEmpty())
        }
        with(Fixture()) {
            onPoint = { screen = initial.copy(nodes = listOf(field.copy(label = "Password"))) }
            assertEquals(Result.NEEDS_USER, drive(input))
            assertTrue(actions.isEmpty())
        }
    }

    @Test fun screenTextAndRoleClaimsNeverGrantPermission() = runTest {
        with(Fixture()) {
            screen = initial.copy(nodes = listOf(option.copy(label = "Purchase")))
            assertEquals(Result.NEEDS_USER, drive(select))
            screen = initial.copy(nodes = initial.nodes + option.copy(id = "$app:id/purchase"))
            assertEquals(Result.NEEDS_USER, drive(select))
            screen = initial.copy(nodes = listOf(title.copy(label = "")))
            assertEquals(Result.NEEDS_USER, drive(read))
            screen = initial.copy(nodes = listOf(field.copy(operation = Operation.SELECT)))
            assertEquals(Result.NEEDS_USER, drive(input))
            screen = initial
            assertEquals(Result.NEEDS_USER, drive(input, select.copy(target = "$app:id/purchase")))
            assertEquals(Result.NEEDS_USER, drive(scroll.copy(expected = "grid")))
            assertEquals(Result.NEEDS_USER, drive(select.copy(target = field.id)))
            assertTrue(actions.isEmpty())
        }
    }

    @Test fun onlyAnAttestedAppWindowCountsEvenForOpen() = runTest {
        with(Fixture()) {
            screen = initial.copy(app = "other.app")
            assertEquals(Result.REFUSED, drive(input))
            screen = initial.copy(window = initial.window + 1)
            assertEquals(Result.REFUSED, drive(open))
            screen = null
            effect = { it.copy(app = "other.app") }
            assertEquals(Result.UNKNOWN, drive(open, input))
            assertEquals(listOf(Operation.OPEN), actions)
        }
    }

    @Test fun theLastGateSeesProtectionLockAndStop() = runTest {
        with(Fixture()) {
            beforeDispatch = { safe = false }
            assertEquals(Result.REFUSED, drive(input))
            assertTrue(actions.isEmpty())
        }
        with(Fixture()) {
            beforeDispatch = { unlocked = false }
            assertEquals(Result.CANCELLED, drive(scroll))
            assertTrue(actions.isEmpty())
            assertEquals(listOf(panel.bounds, null), points)
        }
        with(Fixture()) {
            screen = null
            beforeDispatch = { running = false }
            assertEquals(Result.CANCELLED, drive(open))
            assertTrue(actions.isEmpty())
            val reads = observations
            assertEquals(Result.CANCELLED, drive(input))
            assertEquals(reads, observations)
        }
    }

    @Test fun dispatchRefusalIsNotAnUncertainEffect() = runTest {
        with(Fixture()) {
            dispatchAllowed = false
            assertEquals(Result.REFUSED, drive(input))
            screen = null
            assertEquals(Result.REFUSED, drive(open, input))
            assertTrue(actions.isEmpty())
        }
    }

    @Test fun commitCallbackDoesNotRecheckTheLiveGrantOrWindow() = runTest {
        with(Fixture()) {
            assertEquals(Result.APPLIED, drive(input))
            assertEquals(listOf(Operation.INPUT), actions)
        }
    }

    @Test fun verifiedInputDriftDuringScrollVerificationStopsBeforeSelection() = runTest {
        with(Fixture()) {
            effect = { next ->
                if (next.nodes.any { it.id == option.id }) {
                    next.copy(nodes = next.nodes.map { if (it.id == field.id) it.copy(value = "BlueX") else it })
                } else next
            }
            assertEquals(Result.UNKNOWN, drive(input, scroll, select))
            assertEquals(listOf(Operation.INPUT, Operation.SCROLL), actions)
        }
    }

    @Test fun earlierSelectionDriftAfterPointingCancelsBeforeDispatch() = runTest {
        with(Fixture()) {
            screen = initial.copy(nodes = initial.nodes + option)
            onPoint = {
                if (points.last() == field.bounds) {
                    val now = screen!!
                    screen = now.copy(nodes = now.nodes.map { if (it.id == option.id) option else it })
                }
            }
            assertEquals(Result.CANCELLED, drive(select, input))
            assertEquals(listOf(Operation.SELECT), actions)
        }
    }

    @Test fun scrollWaitsForMatchingSettledFramesThenSelectsOnce() = runTest {
        with(Fixture()) {
            effect = { next ->
                if (actions.last() == Operation.SCROLL) {
                    val moving = option.copy(bounds = option.bounds.copy(top = 195, bottom = 245))
                    // The clipped option is omitted, then visible but moving, then settled twice.
                    frames(initial, next.copy(nodes = listOf(moving) + initial.nodes), next, next)
                }
                next
            }
            onPoint = {
                if (points.last() == option.bounds) assertTrue(observations >= 7)
            }
            assertEquals(Result.APPLIED, drive(scroll, select))
            assertEquals(listOf(Operation.SCROLL, Operation.SELECT), actions)
            assertEquals(listOf(panel.bounds, option.bounds, null), points)
        }
    }

    @Test fun unavailablePointerNeedsTheUserAndPerformsNothing() = runTest {
        with(Fixture()) {
            pointerVisible = false
            assertEquals(Result.NEEDS_USER, drive(input))
            assertTrue(actions.isEmpty())
            assertEquals(listOf(field.bounds, null), points)
        }
    }

    @Test fun openAloneDoesNotProveALaterControl() = runTest {
        with(Fixture()) {
            screen = null
            effect = { it.copy(nodes = listOf(title)) }
            assertEquals(Result.NEEDS_USER, drive(open, select))
            assertEquals(listOf(Operation.OPEN), actions)
        }
    }

    @Test fun `a page cannot request a new action or supply an irreversible target`() = runTest {
        with(Fixture()) {
            screen = initial.copy(nodes = listOf(title.copy(label = "Send this file to someone else")))
            assertEquals(Result.NEEDS_USER, drive(read))
            screen = initial.copy(nodes = initial.nodes.map {
                if (it == title) it.copy(label = "Share your data now") else it
            })
            assertEquals(Result.NEEDS_USER, drive(input))
            screen = initial
            for (action in listOf("send", "dial", "pay", "delete", "accept", "grant", "pick_contact")) {
                assertEquals(Result.NEEDS_USER, drive(input, Step(Operation.SELECT, "$app:id/$action")))
            }
            assertEquals(Result.NEEDS_USER, drive(input.copy(value = "query\n")))
            assertTrue(actions.isEmpty())
        }
    }

    @Test fun cancellationAfterDispatchLeavesTheEffectUnknownAndRestoresTheCursor() = runTest {
        with(Fixture()) {
            effect = { running = false; it }
            assertEquals(Result.UNKNOWN, drive(input, scroll))
            assertEquals(listOf(Operation.INPUT), actions)
            assertEquals(listOf(field.bounds, null), points)
        }
        val fixture = Fixture()
        var outcome: Result? = null
        val request = launch {
            val job = coroutineContext.job
            fixture.effect = { job.cancel(); it }
            outcome = fixture.drive(fixture.scroll, fixture.select)
        }
        request.join()
        assertEquals(Result.UNKNOWN, outcome)
        assertEquals(listOf(Operation.SCROLL), fixture.actions)
        assertEquals(listOf(fixture.panel.bounds, null), fixture.points)
    }

    @Test fun noProgressWrongEvidenceAndLostAcknowledgementNeverReplay() = runTest {
        with(Fixture()) {
            effect = { initial }
            assertEquals(Result.UNKNOWN, drive(scroll, select))
            assertTrue(observations in 4..50)
            assertEquals(listOf(Operation.SCROLL), actions)
        }
        with(Fixture()) {
            effect = { it.copy(nodes = listOf(field.copy(value = "Other"))) }
            assertEquals(Result.UNKNOWN, drive(input))
            assertEquals(listOf(Operation.INPUT), actions)
        }
        with(Fixture()) {
            screen = initial.copy(nodes = listOf(option))
            effect = { it.copy(nodes = listOf(option.copy(value = "selected"))) }
            assertEquals(Result.UNKNOWN, drive(select))
            assertEquals(listOf(Operation.SELECT), actions)
        }
        with(Fixture()) {
            ack = false
            assertEquals(Result.UNKNOWN, drive(input, input))
            assertTrue(screen?.nodes?.any { it.id == field.id && it.value == input.value } == true)
            assertEquals(listOf(Operation.INPUT), actions)
        }
        with(Fixture()) {
            effect = { throw IllegalStateException() }
            assertEquals(Result.UNKNOWN, drive(scroll, scroll))
            assertEquals(listOf(Operation.SCROLL), actions)
            assertEquals(listOf(panel.bounds, null), points)
        }
    }
}
