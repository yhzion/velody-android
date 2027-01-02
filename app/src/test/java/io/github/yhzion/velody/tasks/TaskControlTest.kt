package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.ServiceGate
import io.github.yhzion.velody.voice.PhoneToolMode
import io.github.yhzion.velody.voice.ServerEvent
import io.github.yhzion.velody.voice.WireCodec
import java.io.IOException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestCoroutineScheduler
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** Synthetic peer; clocks are explicit and every call includes its real argument. */
@OptIn(ExperimentalCoroutinesApi::class)
internal class TaskFixture(
    lookupIo: CoroutineDispatcher,
    readFact: ((PhoneQuery) -> PhoneFact)?,
) {
    constructor(readFact: ((PhoneQuery) -> PhoneFact)? = null) : this(Dispatchers.Unconfined, readFact)

    val scope = CoroutineScope(Dispatchers.Unconfined)
    val ticks = Channel<Unit>()
    var link = 8L
    var online = true
    var routed = true
    var knowsPress = false
    var local = false
    var privateRoute = true
    var lookupReady = true
    var readAloud = false
    private val clock = TestCoroutineScheduler()
    var elapsedOffset = 0L
    var onRevoke: (Long) -> Unit = {}
    var draining: Channel<Unit>? = null
    val deadlines = Channel<Unit>()
    val revoked = mutableListOf<Long>()
    val audio = mutableListOf<String>()
    var sent: (JSONObject) -> Unit = {}
    var onStarting: () -> Unit = {}
    val service = ServiceGate().apply { open(); enter() }
    val gateway = mutableListOf<Pair<Long, JSONObject>>()
    val calls = mutableListOf<String>()
    val states get() = gateway.map { it.second.getString("state") }
    val target = "127.0.0.1:4555"
    val invitation = "vr1:$target:pin-for-test:key-for-test"
    private val remoteIp = "100.64.0.7"
    val remoteTarget = "$remoteIp:4555"
    val remoteInvitation = invitation.replace(target, remoteTarget)
    val goal = "  항목 Bébé 확인\n나머지는 그대로  "
    var answer: () -> RideStatus = { RideStatus(0, 1, 0, "approval") }
    val control = TaskControl(
        scope, { link },
        send = { epoch, message ->
            gateway.add(epoch to JSONObject(message))
            val delivered = online && epoch == link
            sent(gateway.last().second)
            delivered
        },
        vpn = { it == remoteIp && routed },
        parse = { code, remote ->
            val ip = if (remote) remoteIp else "127.0.0.1"
            if (code != (if (remote) remoteInvitation else invitation)) throw IOException(code)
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
        local = { local }, privateRoute = { privateRoute },
        beforeLocalStart = { onStarting(); service.request?.await() },
        beginReading = { audio.add("protected") },
        drainReading = { draining?.receive(); audio.add("drained") },
        speechDeadline = { deadlines.receive() }, revoke = { revoked.add(it); onRevoke(it) },
        readFact = readFact, lookupReady = { lookupReady }, readAloud = { readAloud },
        interruptReading = { audio.add("interrupted") }, elapsed = { clock.currentTime + elapsedOffset },
        lookupIo = lookupIo, lookupTimers = StandardTestDispatcher(clock),
    ).apply { bind(link) }
    val view get() = checkNotNull(control.panel.value)
    fun advanceLookup(ms: Long) {
        clock.advanceTimeBy(ms)
        clock.runCurrent()
    }
    fun lookup(text: String, id: String = "read", origin: Long = link) {
        val wire = JSONObject().put("type", "android_lookup").put("id", id).put("text", text)
        control.lookup(WireCodec.decodeServerEvent(wire.toString(), origin) as ServerEvent.AndroidLookup)
    }
    fun draft(action: String = "start", id: String = "first", text: String = goal, origin: Long = link) =
        control.draft(ServerEvent.AndroidTask(id, action, text, origin))
    fun tick() = check(ticks.trySend(Unit).isSuccess)
    fun front() {
        local = true
        control.foreground(1, true)
    }
    fun welcome(on: Boolean = true, origin: Long = link) = control.welcome(ServerEvent.Welcome("", "", emptyList(), on, origin))
    fun end(id: String = "first", origin: Long = link) = control.speechEnd(ServerEvent.TaskSpeechEnd(id, origin))
    fun take() = checkNotNull(control.takeOffer(1))
    fun approve(offer: TaskOffer) = control.returned(1, TaskReturn(offer.launch, invitation))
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
    fun oneOfferOnlyWhileFocusedAndUnlockedNeverReappearsAfterPauseOrReturn() = with(f) {
        local = true
        draft(id = "background")
        front()
        assertNull(control.takeOffer(1))
        assertTrue(view.compact)
        control.dismiss(view)
        control.foreground(1, false)
        draft(id = "covered")
        front()
        assertNull(control.takeOffer(1))
        control.dismiss(view)
        draft(id = "paused")
        assertTrue(view.pending)
        control.pause(1)
        front()
        assertNull(control.takeOffer(1))
        control.dismiss(view)
        draft(id = "lock")
        local = false
        assertNull(control.takeOffer(1))
        front()
        assertNull(control.takeOffer(1))
        control.dismiss(view)
        draft()
        assertNull(control.takeOffer(2))
        val once = take()
        assertTrue(once.launch.matches(Regex("[0-9a-f]{32}")))
        assertEquals(goal, once.text)
        assertFalse(once.spoken)
        assertNull(control.takeOffer(1))
        control.pause(1)
        front()
        draft(id = "not queued")
        control.returned(1, TaskReturn(once.launch, null, "declined"))
        draft()
        assertNull(control.takeOffer(1))
        assertEquals(goal, view.goal)
        assertTrue(calls.isEmpty())
        assertEquals(List(4) { "declined" }, states)
        control.dismiss(view)
        draft(id = "not queued")
        draft()
        assertNull(control.panel.value)
    }

    @Test
    fun typedGoalSurvivesEveryFailureAndOnlyTheCurrentLaunchMayStartIt() = with(f) {
        front()
        control.open()
        control.offer(view, "  ")
        assertNull(control.takeOffer(1))
        val reasons = listOf("declined", "share", "busy", "locked", "setup", "invalid", "expired")
        for (reason in reasons + listOf("missing", "malformed", "remote", "lock")) {
            control.offer(view, goal)
            val launch = take().launch
            draft(id = "crossed-$reason")
            val result = when (reason) {
                "missing" -> null
                "malformed" -> TaskReturn(launch, "not an invitation")
                "remote" -> TaskReturn(launch, remoteInvitation)
                "lock" -> TaskReturn(launch, invitation).also { local = false }
                else -> TaskReturn(launch, null, reason)
            }
            control.returned(1, result)
            local = true
            assertSame(Handoff.Failed, view.handoff)
            assertEquals(goal, view.goal)
            assertFalse(view.compact)
            if (reason == "setup") assertTrue("Veloride" in view.notice.orEmpty())
            assertFalse(invitation in view.notice.orEmpty())
            control.returned(1, TaskReturn(launch, invitation))
        }
        control.offer(view, goal)
        val old = take()
        control.returned(1, null)
        control.offer(view, goal)
        val replacement = take()
        assertFalse(old.launch == replacement.launch)
        approve(old)
        approve(replacement)
        assertTrue(gateway.isEmpty())
        assertTrue(calls.isEmpty())
        control.offer(view, goal)
        val latest = take()
        answer = { RideStatus(0, 1, 0, "running") }
        control.returned(2, TaskReturn(latest.launch, invitation))
        assertTrue(calls.isEmpty())
        approve(latest)
        approve(latest)
        assertEquals(listOf("start:$goal"), calls)
        assertEquals(listOf("active"), states)
        assertTrue(view.localRun)
        assertNull(view.target)
    }

    @Test
    fun losingTheLineWhileAwayRestoresEditableWordsButRequiresFreshApproval() = with(f) {
        front()
        welcome()
        draft()
        val old = take()
        assertTrue(old.spoken)
        val ticket = view.ticket
        control.pause(1)
        link = 0L
        control.linkLost()
        assertNull(control.panel.value)
        assertFalse(control.open())
        link = 9L
        control.bind(link)
        front()
        val restored = view
        assertEquals(goal, restored.goal)
        assertNull(restored.ticket.spoken)
        assertEquals(link, restored.ticket.origin)
        assertFalse(ticket.id == restored.ticket.id)
        assertTrue(restored.visible)
        assertTrue("다시 확인" in restored.notice.orEmpty())
        assertNull(restored.target)
        assertNull(restored.review)
        assertNull(control.takeOffer(1))
        approve(old)
        draft(origin = ticket.origin)
        welcome(origin = ticket.origin)
        assertSame(restored, view)

        val edited = "수정한 요청만 확인해 줘"
        control.offer(restored, edited)
        val fresh = take()
        assertFalse(old.launch == fresh.launch)
        assertFalse(fresh.spoken)
        assertEquals(edited, fresh.text)
        assertTrue(gateway.isEmpty())
        assertTrue(calls.isEmpty())
        welcome() // Speech support arriving now cannot revive the old approval.
        answer = { RideStatus(0, 1, 1, "reply", "화면 전용") }
        approve(fresh)
        assertEquals(listOf("start:$edited", "close"), calls)
        assertEquals(listOf("active", "reply"), states)
        assertTrue(gateway.all { it.first == link && it.second.getString("id") == restored.ticket.id })
        assertTrue(audio.isEmpty())
    }

    @Test
    fun replacingTheLineBeforeLaunchRestoresTypedWordsButRejectsTheOldForm() = with(f) {
        front()
        assertTrue(control.open())
        val old = view
        control.offer(old, goal)
        assertSame(Handoff.Offered, view.handoff)
        link++
        control.bind(link)
        val restored = view
        assertEquals(goal, restored.goal)
        assertNull(restored.ticket.spoken)
        assertEquals(link, restored.ticket.origin)
        assertFalse(old.ticket.id == restored.ticket.id)
        assertTrue("다시 확인" in restored.notice.orEmpty())
        assertNull(control.takeOffer(1))
        control.offer(old, "이전 요청")
        control.reviewStart(old, invitation, false, "이전 요청")
        control.sheetClosed(old)
        assertSame(restored, view)
        control.dismiss(restored)
        assertNull(control.panel.value)
        link++
        control.bind(link)
        assertNull(control.panel.value)
        assertTrue(gateway.isEmpty())
        assertTrue(calls.isEmpty())
    }

    @Test
    fun turningVelodyOffForgetsPendingWordsEvenBetweenLines() = with(f) {
        front()
        draft()
        val old = take()
        link = 0L
        control.linkLost()
        control.close()
        link = 9L
        control.bind(link)
        approve(old)
        assertNull(control.panel.value)
        assertTrue(control.open())
        assertNull(view.goal)
        control.offer(view, goal)
        control.close()
        link++
        control.bind(link)
        assertNull(control.panel.value)
        assertTrue(gateway.isEmpty())
        assertTrue(calls.isEmpty())
    }

    @Test
    fun aPausedClientDoesNotClaimAndAResumeWithoutItsResultDoesNotWait() = with(f) {
        front()
        draft()
        val offer = take()
        control.pause(1)
        approve(offer)
        assertTrue(calls.isEmpty())
        front()
        control.returned(1, null)
        approve(offer)
        assertSame(Handoff.Failed, view.handoff)
        assertEquals(goal, view.goal)
        assertTrue(gateway.isEmpty())
        assertTrue(calls.isEmpty())
    }

    @Test
    fun failedPromotionClosesTheUnclaimedSessionAndOnlyANewApprovalCanRetry() = with(f) {
        front()
        welcome()
        draft()
        val old = take()
        val ticket = view.ticket
        service.open()
        approve(old)
        assertTrue(view.active && view.busy)
        assertTrue(calls.isEmpty())
        service.failed(checkNotNull(service.request).id)
        assertEquals(listOf("close"), calls)
        assertEquals(listOf("active", "blocked"), states)
        assertEquals(goal, view.goal)
        assertTrue(view.visible && !view.active && !view.busy && !view.localRun)
        assertTrue("보내지 않았어요" in view.notice.orEmpty())
        assertNull(view.target)
        assertNull(view.review)
        assertNull(view.ticket.spoken)
        assertFalse(ticket.id == view.ticket.id)
        service.open()
        service.enter()
        approve(old)
        assertNull(control.takeOffer(1))
        assertEquals(listOf("close"), calls)
        control.offer(view, goal)
        val fresh = take()
        assertFalse(old.launch == fresh.launch)
        assertEquals(goal, fresh.text)
        answer = { RideStatus(0, 1, 0, "running") }
        approve(fresh)
        assertEquals(listOf("close", "start:$goal"), calls)
        assertEquals(listOf("active", "blocked", "active"), states)
    }

    @Test
    fun refusedServiceDoesNotClaimEvenATypedTask() = with(f) {
        front()
        control.open()
        control.offer(view, goal)
        service.refused(service.open())
        approve(take())
        assertEquals(listOf("close"), calls)
        assertEquals(listOf("active", "blocked"), states)
        assertEquals(goal, view.goal)
        assertNull(control.takeOffer(1))
    }

    @Test
    fun aLatePromotionCannotClaimAcrossLinksOrCancelAnUnsentRequest() = with(f) {
        front()
        draft()
        service.open()
        approve(take())
        assertTrue(calls.isEmpty())
        link++
        control.bind(link)
        val restored = view
        service.enter()
        assertSame(restored, view)
        assertEquals(goal, restored.goal)
        assertEquals(link, restored.ticket.origin)
        assertNull(control.takeOffer(1))
        assertEquals(listOf("close"), calls)
        assertEquals(listOf("active"), states)
    }

    @Test
    fun aReadyServiceCannotClaimAfterTheSocketOriginDisappears() = with(f) {
        front()
        draft()
        onStarting = { link = 0L }
        approve(take())
        assertEquals(listOf("close"), calls)
        assertNull(control.panel.value)
        link = 9L
        control.bind(link)
        assertEquals(goal, view.goal)
        assertNull(control.takeOffer(1))
        assertEquals(listOf("active"), states)
    }

    @Test
    fun promotionResumesOnlyTheWaitingLocalStart() = with(f) {
        front()
        draft()
        service.open()
        answer = { RideStatus(0, 1, 0, "running") }
        approve(take())
        assertEquals(listOf("active"), states)
        assertTrue(calls.isEmpty())
        service.enter()
        assertEquals(listOf("start:$goal"), calls)
    }

    @Test
    fun leavingWhileTheForegroundServiceStartsCannotDeferTheClaimUntilReturn() = with(f) {
        front()
        draft()
        onStarting = {
            control.pause(1)
            front()
        }
        approve(take())
        assertEquals(listOf("close"), calls)
        assertEquals(listOf("active", "uncertain"), states)
        assertTrue(view.finished)
        assertNull(control.takeOffer(1))
    }

    @Test
    fun exactClarificationsAreOnlySentByTheCurrentButtonAndOldRepliesStayOut() = with(f) {
        front()
        welcome()
        draft()
        answer = { RideStatus(0, 1, 1, "running") }
        approve(take())
        draft("guide", text = "  월요일만\n확인  ")
        val earlier = view
        assertEquals(listOf("start:$goal"), calls)
        answer = { RideStatus(1, 2, 2, "running") }
        control.confirm(earlier)
        assertEquals(listOf("  월요일만\n확인  "), view.additions)
        assertEquals("guide:0:  월요일만\n확인  ", calls.last())
        draft("guide", text = "다른 요청", origin = link - 1)
        draft("guide", text = "다른 요청", id = "second")
        assertNull(view.review)
        control.reviewGuide(view, " 한 줄 더 ")
        control.confirm(earlier)
        assertEquals(2, calls.size)
        val stale = view
        answer = {
            link++
            control.bind(link)
            draft(text = "다음 작업")
            answer = { RideStatus(0, 1, 0, "cancelled") }
            RideStatus(2, 3, 2, "reply", "오래된 답변")
        }
        control.confirm(stale)
        control.confirm(stale)
        assertEquals(listOf("start:$goal", "guide:0:  월요일만\n확인  ", "guide:1: 한 줄 더 ", "cancel", "close"), calls)
        assertEquals("다음 작업", view.goal)
        assertNull(view.progress)
        assertEquals(listOf("active"), states)
        assertFalse(take().spoken)
    }

    @Test
    fun replyThenOnePrivateAnswerAndEvenClosingCannotUnlockCastBeforeSameLinkEndAndDrain() = with(f) {
        front()
        welcome()
        draft()
        val once = take()
        assertTrue(once.spoken)
        val marker = "첫 알람은 오전 7시예요."
        val result = RideStatus(0, 2, 3, "reply", marker)
        answer = { RideStatus(0, 1, 1, "running") }
        approve(once)
        control.sheetClosed(view)
        assertTrue(control.blocksCast)
        val drained = Channel<Unit>()
        draining = drained
        sent = { if (it.getString("type") == "android_task_answer") {
            assertEquals(listOf("protected"), audio)
            assertTrue(control.speaking.value)
        } }
        answer = { result }
        tick()
        assertTrue(view.visible)
        assertEquals(marker, view.progress?.text)
        approve(once)
        control.refresh(view)
        assertEquals(listOf("android_task_state", "android_task_state", "android_task_answer"), gateway.map { it.second.getString("type") })
        assertEquals(listOf("active", "reply"), gateway.take(2).map { it.second.getString("state") })
        assertTrue(gateway.take(2).none { it.second.has("text") })
        assertEquals(marker, gateway.last().second.getString("text"))
        assertTrue(gateway.all { it.first == link && it.second.getString("id") == "first" })
        control.dismiss(view)
        assertNull(control.panel.value)
        assertFalse(control.casting(this, true))
        end(origin = link - 1)
        end(id = "second")
        assertFalse(drained.trySend(Unit).isSuccess)
        assertTrue(control.blocksCast)
        end()
        assertFalse(control.casting(this, true))
        assertTrue(drained.trySend(Unit).isSuccess)
        assertTrue(control.casting(this, true))
        assertFalse(control.speaking.value)
        end()
        assertEquals(listOf("protected", "drained"), audio)
        assertFalse(deadlines.trySend(Unit).isSuccess)
    }

    @Test
    fun missingEndRevokesTheSourceBeforeTheCastLockCanDrain() = with(f) {
        front()
        welcome()
        control.open()
        control.offer(view, goal)
        val id = view.ticket.id
        answer = { RideStatus(0, 2, 2, "reply", "읽어 주세요") }
        approve(take())
        assertEquals(id, gateway.last().second.getString("id"))
        assertEquals("android_task_answer", gateway.last().second.getString("type"))
        control.dismiss(view)
        assertTrue(deadlines.trySend(Unit).isSuccess)
        assertEquals(listOf(link), revoked)
        assertTrue(control.blocksCast)
        val drained = Channel<Unit>()
        draining = drained
        link++
        control.bind(link)
        assertTrue(control.blocksCast)
        assertTrue(drained.trySend(Unit).isSuccess)
        assertFalse(control.blocksCast)
        draft(id = id)
        assertFalse(take().spoken)
    }

    @Test
    fun manualInvitationsIncludingFallbackAndVpnNeverDiscloseEvenWithSpeechEnabled() = with(f) {
        front()
        welcome()
        answer = { RideStatus(0, 2, 2, "reply", "화면 전용") }
        for (remote in listOf(false, true)) {
            draft(id = "draft-$remote")
            val once = take()
            assertTrue(once.spoken)
            control.returned(1, null)
            val code = if (remote) remoteInvitation else invitation
            control.reviewStart(view, code, remote, "")
            control.confirm(view)
            assertEquals("화면 전용", view.progress?.text)
        }
        assertEquals(listOf("active", "reply", "active", "reply"), states)
        assertTrue(audio.isEmpty())
    }

    @Test
    fun bothApprovalAndReplyRequireTheSameFeaturePrivateRouteAndSuccessfulReport() = with(f) {
        front()
        answer = { RideStatus(0, 2, 2, "reply", "화면 전용") }
        val native = Any()
        val page = Any()
        assertTrue(control.casting(native, true))
        assertTrue(control.casting(page, true))
        control.casting(native, false)
        welcome()
        draft(id = "casting")
        val cast = take()
        assertFalse(cast.spoken)
        control.casting(page, false)
        approve(cast)
        for (condition in listOf("old", "lost", "muted", "report", "wrong-link")) {
            welcome(condition != "old")
            welcome(false, link - 1)
            draft(id = condition)
            val offered = take()
            assertEquals(condition != "old", offered.spoken)
            answer = { RideStatus(0, 1, 0, "running") }
            approve(offered)
            welcome(condition != "lost")
            privateRoute = condition != "muted"
            online = condition != "report"
            sent = { if (condition == "wrong-link" && it.optString("state") == "reply") link++ }
            answer = { RideStatus(0, 2, 2, "reply", "화면 전용") }
            tick()
            privateRoute = true
            online = true
            assertEquals("화면 전용", view.progress?.text)
        }
        assertEquals(List(6) { listOf("active", "reply") }.flatten(), states)
        assertTrue(audio.isEmpty())
    }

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
        control.reviewStart(view, remoteInvitation, true, "typed")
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

    @OptIn(ExperimentalCoroutinesApi::class)
    private class OwnerCapture(scope: CoroutineScope) : PhoneRuntime {
        val clock = TestCoroutineScheduler()
        private val dispatcher = StandardTestDispatcher(clock)
        var link = 8L
        var unlocked = true
        var routed = true
        var granted = true
        var pending: PhoneFinal? = null
        var result: ToolResult = ToolResult.Answer("비공개 음량")
        var onCompletion: () -> Unit = {}
        val frames = mutableListOf<JSONObject>()
        var executions = 0
        val control = TaskControl(
            scope, { link }, send = { _, text ->
                val frame = JSONObject(text)
                frames.add(frame)
                if (frame.getString("type") == "phone_completion") onCompletion()
                true
            }, vpn = { false }, parse = { _, _ -> error("no delegation") },
            io = dispatcher, lookupTimers = dispatcher, elapsed = { clock.currentTime },
            lookupReady = { unlocked }, privateRoute = { routed }, phoneEligible = { granted },
            phoneDevice = { "owner" }, phoneRuntime = this, invalidateCapture = { pending = null },
            readAloud = { true }, beginReading = { error("no ordinary speech") },
        ).apply {
            bind(link, phoneTools = true)
            foreground(1, true)
            welcome(ServerEvent.Welcome("", "", emptyList(), true, link))
        }

        fun capture() {
            assertTrue(control.canCapturePhone())
            pending = PhoneFinal("미디어 음량 알려 줘", PhoneFinal.Source.OWNER_HOLD, clock.currentTime, clock.currentTime)
        }

        fun offer() {
            control.phoneOffer(ServerEvent.PhoneToolOffer("read", "nonce", PhoneToolMode.READ, link))
            clock.runCurrent()
        }

        override fun available() = granted
        override fun takeOriginal(offer: ServerEvent.PhoneToolOffer) = pending.also { pending = null }
        var refusal: PhoneRuntime.Refusal? = null
        override suspend fun prepare(command: PhoneCommand): PhoneRuntime.Preparation = refusal ?: PhoneRuntime.Prepared(command, { true }) {
            executions++
            result
        }
        override fun listen(final: (PhoneFinal) -> Unit): PhoneListener = error("no approval for reads")
        override fun localResult(result: ToolResult) = control.phoneResult(result)
    }

    @Test
    fun preparationRefusalIsPrivateAndCannotAuthorizeAnythingOrSurviveLossOfFocus() {
        for (reason in PhoneRuntime.Refusal.entries) with(OwnerCapture(f.scope)) {
            refusal = reason
            capture()
            offer()
            assertEquals(reason.text, control.lookupAnswer.value)
            assertFalse(control.speaking.value)
            assertNull(control.panel.value)
            assertEquals(0, executions)
            assertEquals("revoked", frames.single().getString("authorization"))
            assertFalse(frames.toString().contains(reason.text))
            control.foreground(1, false)
            assertNull(control.lookupAnswer.value)
        }
    }

    @Test
    fun onlyACurrentExcludedLocalRequestCanShowItsCatalogReason() = with(OwnerCapture(f.scope)) {
        val excluded = requireNotNull(PhoneToolCatalog["clock.edit"])
        control.phoneRejected(link + 1, excluded) { true }
        control.phoneRejected(link, excluded) { false }
        control.phoneRejected(link, PhoneToolCatalog["sms.send"]) { true }
        assertNull(control.lookupAnswer.value)
        control.phoneRejected(link, excluded) { true }
        assertEquals(excluded.reason, control.lookupAnswer.value)
        assertTrue(frames.isEmpty())
        assertNull(control.panel.value)
        assertFalse(control.speaking.value)
        control.cancelPhone()
        assertNull(control.lookupAnswer.value)
    }

    @Test
    fun ownerCaptureIsLostBeforeAnOfferEvenIfThePrivateHostRecovers() {
        for (edge in listOf("pause", "covered", "owner", "cast", "manual", "cancel", "disable", "close", "disconnect", "replace")) {
            with(OwnerCapture(f.scope)) {
                capture()
                when (edge) {
                    "pause" -> control.pause(1)
                    "covered" -> control.foreground(1, false)
                    "owner" -> control.foreground(2, true)
                    "cast" -> { assertTrue(control.casting(this, true)); control.casting(this, false) }
                    "manual" -> { control.open(); control.dismiss(checkNotNull(control.panel.value)) }
                    "cancel" -> control.cancelPhone()
                    "disable" -> control.disablePhone()
                    "close" -> control.close()
                    "disconnect" -> { link = 0; control.linkLost() }
                    "replace" -> control.bind(++link, phoneTools = true)
                }
                assertNull(edge, pending)
                if (edge in listOf("disable", "close", "disconnect")) {
                    assertFalse(control.canCapturePhone())
                    control.bind(++link, phoneTools = true)
                }
                control.foreground(1, true)
                assertTrue(edge, control.canCapturePhone())
                offer()
                assertEquals(edge, "revoked", frames.single().getString("authorization"))
                assertEquals(edge, 0, executions)
            }
        }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun lockRouteAndPermissionLossDiscardRecognitionWithoutAnotherMicPacket() {
        for (edge in listOf("lock", "route", "permission")) with(OwnerCapture(f.scope)) {
            capture()
            unlocked = edge != "lock"
            routed = edge != "route"
            granted = edge != "permission"
            clock.advanceTimeBy(101)
            assertNull(edge, pending)
            assertFalse(control.canCapturePhone())
            unlocked = true; routed = true; granted = true
            offer()
            assertEquals(edge, "revoked", frames.single().getString("authorization"))
            assertEquals(0, executions)
        }
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun phoneAnswersUseOnlyTheSecureTimedSurfaceEvenWithSpeechEnabled() = with(OwnerCapture(f.scope)) {
        capture()
        offer()
        assertEquals(1, executions)
        assertEquals(listOf("phone_ready", "phone_completion"), frames.map { it.getString("type") })
        assertFalse(frames.toString().contains("비공개 음량"))
        assertFalse(frames.toString().contains("미디어 음량"))
        assertNull(control.panel.value)
        assertFalse(control.speaking.value)
        assertEquals("비공개 음량", control.lookupAnswer.value)
        assertFalse(control.canCapturePhone())
        control.lookupAttached()
        assertFalse(control.casting(this, true))
        assertFalse(control.lookupVisible(2, "비공개 음량"))
        clock.advanceTimeBy(7_999)
        assertTrue(control.lookupVisible(1, "비공개 음량"))
        clock.advanceTimeBy(1)
        clock.runCurrent()
        assertNull(control.lookupAnswer.value)
        assertTrue(control.blocksCast)
        control.lookupDetached()
        assertFalse(control.blocksCast)
        assertEquals(2, frames.size)
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun normalTurnEndKeepsTheSecureAnswerClockButNotAnUnfinishedRequest() {
        with(OwnerCapture(f.scope)) {
            capture()
            control.endPhoneTurn()
            offer()
            assertEquals("revoked", frames.single().getString("authorization"))
            assertEquals(0, executions)
        }
        with(OwnerCapture(f.scope)) {
            onCompletion = { control.endPhoneTurn() }
            capture()
            offer()
            assertEquals("비공개 음량", control.lookupAnswer.value)
            clock.advanceTimeBy(4_000)
            control.endPhoneTurn()
            clock.advanceTimeBy(3_999)
            assertTrue(control.lookupVisible(1, "비공개 음량"))
            clock.advanceTimeBy(1)
            clock.runCurrent()
            assertNull(control.lookupAnswer.value)
            assertEquals(1, executions)
        }
        with(OwnerCapture(f.scope)) {
            onCompletion = { control.cancelPhone() }
            capture()
            offer()
            assertEquals("verified", frames.last().getString("result"))
            assertNull(control.lookupAnswer.value)
        }
    }

    @Test
    fun staleOrUnsafePhoneAnswersCannotPublishOrFollowAnotherLink() {
        for (edge in listOf("stale", "throw", "multiline", "long", "invalid", "focus", "link")) with(OwnerCapture(f.scope)) {
            var current = true
            val marker = when (edge) {
                "multiline" -> "one\ntwo"
                "long" -> "x".repeat(301)
                "invalid" -> "vr1:private"
                else -> "secret"
            }
            result = ToolResult.Answer(marker) {
                if (!current && edge == "throw") throw SecurityException()
                current
            }
            onCompletion = {
                when (edge) {
                    "stale", "throw" -> current = false
                    "focus" -> control.foreground(1, false)
                    "link" -> control.bind(++link, phoneTools = true)
                }
            }
            capture()
            offer()
            // The fault fires during the verified completion, not the earlier status check.
            val completion = frames.first { it.getString("type") == "phone_completion" }
            assertEquals(edge, "verified", completion.getString("result"))
            assertNull(edge, control.lookupAnswer.value)
            assertFalse(control.blocksCast)
            control.phoneResult(ToolResult.Answer("late"))
            assertNull(control.lookupAnswer.value)
        }
    }

    @Test
    fun localOutcomeNeverDisplaysProviderDetailsOrConfusesSentWithDelivered() {
        val cases = listOf(
            ToolResult.Verified(ToolResult.Evidence.CALLBACK) to "작업을 확인",
            ToolResult.Unverified(ToolResult.Stage.DISPATCH) to "확인하지 못",
            ToolResult.Unverified(ToolResult.Stage.CONNECTION) to "전화 연결 여부를 확인하지 못",
            ToolResult.Failed(ToolResult.Stage.READ) to "실패",
            ToolResult.Unavailable("private reason") to "할 수 없",
            ToolResult.Ambiguous to "하나로",
            ToolResult.Sent(ToolResult.Delivery.DELIVERED) to "전달을 확인했",
            ToolResult.Sent(ToolResult.Delivery.FAILED) to "전달에 실패",
            ToolResult.Sent(ToolResult.Delivery.NO_REPORT) to "확인되지 않",
            ToolResult.Sent(ToolResult.Delivery.UNSUPPORTED) to "지원되지 않",
        )
        for ((outcome, expected) in cases) with(OwnerCapture(f.scope)) {
            result = outcome
            capture()
            offer()
            val text = checkNotNull(control.lookupAnswer.value)
            assertTrue(expected in text)
            assertFalse("private reason" in text || "private reason" in frames.toString() || text in frames.toString())
            control.bind(++link, phoneTools = true)
            assertNull(control.lookupAnswer.value)
            assertFalse(control.blocksCast)
        }
    }
}
