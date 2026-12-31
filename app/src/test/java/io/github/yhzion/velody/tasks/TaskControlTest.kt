package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.voice.ServerEvent
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** Synthetic peer; clocks are explicit and every call includes its real argument. */
internal class TaskFixture {
    val scope = CoroutineScope(Dispatchers.Unconfined)
    val ticks = Channel<Unit>()
    var link = 8L
    var online = true
    var routed = true
    var knowsPress = false
    val gateway = mutableListOf<Pair<Long, JSONObject>>()
    val calls = mutableListOf<String>()
    val states get() = gateway.map { it.second.getString("state") }
    val target = "127.0.0.1:4555"
    val invitation = "vr1:$target:pin-for-test:key-for-test"
    val goal = "  항목 Bébé 확인\n나머지는 그대로  "
    var answer: () -> RideStatus = { RideStatus(0, 1, 0, "approval") }
    val control = TaskControl(
        scope, { link },
        send = { epoch, message ->
            gateway.add(epoch to JSONObject(message))
            online && epoch == link
        },
        vpn = { it == "100.64.0.2" && routed },
        parse = { code, remote ->
            val ip = if (remote) "100.64.0.2" else "127.0.0.1"
            if (code != invitation.replace("127.0.0.1", ip)) throw IOException(code)
            TaskDevice(
                ip,
                start = { calls.add("start:$it"); answer() },
                status = { calls.add("status"); answer() },
                guide = { rev, text -> calls.add("guide:$rev:$text"); answer() },
                cancel = { calls.add("cancel"); answer() },
                close = { calls.add("close") },
            )
        },
        knowsPress = { knowsPress },
        io = Dispatchers.Unconfined,
        pause = { ticks.receive() },
    ).apply { bind(link) }
    val view get() = checkNotNull(control.panel.value)
    fun draft(action: String = "start", id: String = "first", text: String = goal, origin: Long = link) =
        control.draft(ServerEvent.AndroidTask(id, action, text, origin))
    fun tick() = check(ticks.trySend(Unit).isSuccess)
    fun review() {
        draft()
        control.reviewStart(view, invitation, false, "not the spoken goal")
    }
}

class TaskControlTest {
    private val f = TaskFixture()

    @After
    fun close() = f.scope.cancel()

    @Test
    fun aSupersededManualReviewAndDuplicateOrMismatchedDraftsCannotAct() = with(f) {
        assertTrue(control.open())
        control.reviewStart(view, invitation, false, "typed")
        val old = view
        review()
        control.confirm(old)
        draft(id = "other")
        draft("cancel")
        draft(text = "replacement")
        assertEquals(listOf("close"), calls)
        assertTrue(gateway.isEmpty())
        val shown = view
        assertEquals(goal, shown.review?.text)
        assertEquals(target, shown.target)
        assertFalse(shown.toString().contains(goal))
        control.confirm(shown)
        control.confirm(shown)
        assertEquals(listOf("close", "start:$goal"), calls)
        draft("guide") // awaiting device approval
        assertNull(view.review)
        answer = { RideStatus(0, 2, 4, "running") }
        tick()
        val running = view
        assertTrue(running.canGuide)
        draft(id = "replacement")
        draft("cancel", id = "another")
        draft("guide", id = "another")
        draft("guide", origin = link - 1)
        assertSame(running, view)
        draft("guide", text = "철자만 바꿔 줘")
        val declined = view
        control.dismiss(view)
        control.confirm(declined)
        assertTrue(view.active)
        assertNull(view.review)
        assertEquals(listOf("active"), states)
        assertEquals(listOf("close", "start:$goal", "status"), calls)
        draft("guide", text = "  정확히\n수정  ")
        answer = { RideStatus(1, 3, 4, "guidance") }
        control.confirm(view)
        assertEquals("guide:0:  정확히\n수정  ", calls.last())
        assertFalse(view.canGuide)
        answer = { RideStatus(1, 4, 5, "sharing") }
        tick()
        draft("guide")
        assertNull(view.review)
        assertFalse(view.canGuide)
        assertEquals(listOf("active"), states)
        answer = { RideStatus(1, 5, 5, "reply", "비공개 결과") }
        tick()
        assertEquals("비공개 결과", view.progress?.text)
        control.confirm(declined)
        control.refresh(view)
        assertEquals(listOf("active", "reply"), states)
        for ((epoch, frame) in gateway) {
            assertEquals(link, epoch)
            assertEquals(setOf("type", "id", "state"), frame.keys().asSequence().toSet())
            assertEquals("first", frame.getString("id"))
            assertEquals("android_task_state", frame.getString("type"))
        }
        control.dismiss(view)
        draft()
        assertNull("same socket cannot recycle an ID", control.panel.value)
    }

    @Test
    fun crossedVoiceDraftDoesNotReplaceOrReopenAConfirmedManualTask() = with(f) {
        control.open()
        control.reviewStart(view, invitation, false, "수동 요청")
        answer = { RideStatus(0, 1, 1, "running") }
        control.confirm(view)
        val manual = view.ticket.id
        draft(id = "crossed")
        draft("cancel", id = manual)
        assertEquals(TaskAction.CANCEL, view.review?.action)
        control.sheetClosed(view)
        assertFalse(view.visible)
        assertTrue(control.open())
        assertTrue(view.visible)
        assertNull(view.review)
        assertEquals(manual, view.ticket.id)
        answer = { RideStatus(0, 2, 1, "verified") }
        tick()
        control.dismiss(view)
        draft(id = "crossed")
        assertNull(control.panel.value)
        assertEquals(listOf(manual, manual), gateway.map { it.second.getString("id") })
        assertEquals(listOf("active", "verified"), states)
    }

    @Test
    fun disconnectWhileReadingNeverPublishesToAReusedIdOrCancelsTwice() = with(f) {
        review()
        control.confirm(view)
        answer = {
            link = 0L
            control.linkLost()
            control.linkLost()
            link = 9L
            control.bind(link)
            draft(text = "새로운 요청")
            answer = { RideStatus(0, 3, 3, "cancelled") }
            RideStatus(0, 2, 3, "reply", "이전 결과")
        }
        tick()
        assertEquals(listOf("start:$goal", "status", "cancel", "close"), calls)
        assertEquals(listOf("active"), states)
        assertEquals("새로운 요청", view.goal)
        assertNull(view.progress)
        control.dismiss(view)
        assertEquals(listOf(8L, 9L), gateway.map { it.first })
        assertEquals(listOf("active", "declined"), states)
    }

    @Test
    fun lostStartAndLostCancelUseOnlyStatusEvenIfRunningReturns() = with(f) {
        review()
        answer = { throw IOException(invitation) }
        control.confirm(view)
        assertFalse(view.notice.orEmpty().contains(invitation))
        answer = { RideStatus(0, 1, 2, "running") }
        tick()
        assertFalse(view.canGuide)
        draft("guide")
        assertNull(view.review)
        draft("cancel", text = "멈춰")
        assertEquals(TaskAction.CANCEL, view.review?.action)
        assertEquals(listOf("start:$goal", "status"), calls)
        answer = { throw IOException() }
        val stop = view
        control.confirm(stop)
        control.confirm(stop)
        assertTrue(view.cancelling)
        assertTrue(view.active)
        answer = { RideStatus(0, 2, 2, "cancelled") }
        tick()
        assertEquals(listOf("start:$goal", "status", "cancel", "status", "close"), calls)
        assertEquals(listOf("active", "cancelled"), states)
    }

    @Test
    fun ambiguousGuideCannotBeResentAndAStaleOrWrongRevisionCannotFinish() = with(f) {
        answer = { RideStatus(0, 6, 4, "running") }
        review()
        control.confirm(view)
        control.reviewGuide(view, "색만 변경")
        val checked = view
        answer = { throw IOException() }
        control.confirm(checked)
        answer = { RideStatus(1, 7, 4, "running") }
        tick()
        control.confirm(checked)
        control.reviewGuide(view, "색만 변경")
        assertNull(view.review)
        answer = { RideStatus(2, 8, 4, "verified") }
        tick()
        assertEquals("running", view.progress?.state)
        answer = { RideStatus(1, 6, 4, "verified") }
        tick()
        assertTrue(view.active)
        answer = { RideStatus(1, 8, 4, "verified") }
        tick()
        assertEquals(listOf("start:$goal", "guide:0:색만 변경", "status", "status", "status", "status", "close"), calls)
        assertEquals(listOf("active", "verified"), states)
    }

    @Test
    fun aButtonThatIsLeftToHimIsToldOnlyToAGatewayThatKnowsTheWord() {
        for (knows in listOf(false, true)) {
            val f = TaskFixture()
            with(f) {
                knowsPress = knows
                review()
                answer = { RideStatus(0, 2, 1, "blocked", press = true) }
                control.confirm(view)
                assertEquals(listOf("active", "blocked"), states)
                assertEquals(if (knows) "press" else "", gateway.last().second.optString("reason"))
                assertFalse(gateway.first().second.has("reason"))
                draft(id = "next")
                control.reviewStart(view, invitation, false, "")
                answer = { RideStatus(0, 2, 1, "blocked") }
                control.confirm(view)
                assertFalse("nothing is left to press here", gateway.last().second.has("reason"))
                scope.cancel()
            }
        }
    }

    @Test
    fun persistentFailureEndsOnceAndNeverPretendsItWasCancelled() = with(f) {
        review()
        answer = { throw IOException() }
        control.confirm(view)
        repeat(2) { tick() }
        assertTrue(view.finished)
        control.refresh(view)
        control.dismiss(view)
        control.bind(0)
        assertEquals(listOf("start:$goal", "status", "status", "close"), calls)
        assertEquals(listOf("active", "uncertain"), states)
        assertFalse(ticks.trySend(Unit).isSuccess)
    }

    @Test
    fun aResultWaitsThroughALostLineButHasNoSayInTheNextConversation() = with(f) {
        review()
        answer = { RideStatus(0, 2, 1, "reply", "확인된 결과") }
        control.confirm(view)
        val result = view
        assertTrue(result.finished)
        link = 0L
        control.linkLost()
        assertSame(result, view)
        assertFalse("no form without a line", control.open())
        link = 9L
        control.bind(link)
        assertSame(result, view)
        control.confirm(view)
        control.refresh(view)
        control.reviewCancel(view)
        assertSame(result, view)
        assertEquals(listOf("start:$goal", "close"), calls)
        assertEquals(listOf(8L to "active", 8L to "reply"), gateway.map { it.first to it.second.getString("state") })
        draft(id = "next", text = "새로운 요청")
        assertEquals("새로운 요청", view.goal)
        control.reviewStart(view, invitation, false, "")
        control.confirm(view)
        link = 0L
        control.linkLost()
        control.sheetClosed(view)
        assertNull("it can be closed without a line", control.panel.value)
    }

    @Test
    fun turningVelodyOffTakesTheResultWithIt() = with(f) {
        review()
        answer = { RideStatus(0, 2, 1, "reply", "확인된 결과") }
        control.confirm(view)
        control.close()
        assertNull(control.panel.value)
        control.bind(link)
        assertTrue(control.open())
    }

    @Test
    fun fourthAcceptedRevisionClosesVoiceAndTypedGuidanceButNotCancel() = with(f) {
        review()
        answer = { RideStatus(0, 1, 3, "running") }
        control.confirm(view)
        repeat(4) { rev ->
            assertTrue(view.canGuide)
            control.reviewGuide(view, "수정 $rev")
            answer = { RideStatus(rev + 1, rev + 2, 3, "running") }
            control.confirm(view)
            assertEquals("guide:$rev:수정 $rev", calls.last())
        }
        assertFalse(view.canGuide)
        draft("guide")
        control.reviewGuide(view, "다섯 번째")
        assertNull(view.review)
        draft("cancel")
        assertEquals(TaskAction.CANCEL, view.review?.action)
        control.dismiss(view)
        assertTrue(view.active)
        assertEquals(listOf("active"), states)
    }

    @Test
    fun wrongTargetAndLostVpnBlockEvenWithAnOtherwiseLiveConversation() = with(f) {
        control.open()
        control.reviewStart(view, invitation, true, "typed")
        assertNull(view.target)
        assertFalse(view.notice.orEmpty().contains(invitation))
        control.reviewStart(view, invitation.replace("127.0.0.1", "100.64.0.2"), true, "typed")
        routed = false
        control.confirm(view)
        assertTrue(gateway.isEmpty())
        assertTrue(calls.isEmpty())
        routed = true
        control.confirm(view)
        assertEquals(listOf("start:typed"), calls)
        routed = false
        tick()
        assertEquals(listOf("start:typed", "close"), calls)
        assertEquals(listOf("active", "uncertain"), states)
        assertTrue(gateway.first().second.getString("id").matches(Regex("[0-9a-f]{32}")))
    }

    @Test
    fun failedGatewayBindingNeverClaimsTheInvitation() = with(f) {
        review()
        online = false
        control.confirm(view)
        assertEquals(listOf("close"), calls)
        assertEquals("blocked", view.progress?.state)
        assertFalse(view.active)
    }
}
