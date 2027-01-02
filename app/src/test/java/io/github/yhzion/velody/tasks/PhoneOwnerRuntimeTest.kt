package io.github.yhzion.velody.tasks

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import io.github.yhzion.velody.tasks.PhoneFinal.Source
import io.github.yhzion.velody.voice.PhoneToolMode
import io.github.yhzion.velody.voice.ServerEvent.PhoneToolOffer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PhoneOwnerRuntimeTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val dispatcher = StandardTestDispatcher()
    private val scope = CoroutineScope(dispatcher)
    private var now = 50_000L
    private var link = 8L
    private var allowed = true
    private val requests = mutableListOf<PhoneToolOffer>()
    private val ordinary = mutableListOf<ShortArray>()
    private val offer get() = requests.lastOrNull() ?: PhoneToolOffer("one", "challenge", PhoneToolMode.WRITE, link)
    private val original = "주소록의 예시 연락처 삭제해 줘"
    private var heard = PhoneFinal(original, Source.OWNER_HOLD, now - 80, now)
    private var opened = 0
    private var closed = 0
    private val results = mutableListOf<ToolResult>()
    private var ready = true
    private var trailingFinal: PhoneFinal? = null
    private val voice = object : PhoneOwnerRecognizer {
        override fun available() = ready
        override fun open() = object : PhoneOwnerRecognizer.Stream {
            init { opened++ }
            private var pending: PhoneFinal? = null
            override fun accept(samples: ShortArray, ended: Long): PhoneFinal? {
                if (samples.all { it == 0.toShort() }) return null
                if (heard.source == Source.OWNER_WAKE) return heard
                pending = heard
                return null
            }
            override fun finish() = trailingFinal ?: pending
            override fun close() { closed++ }
        }
    }
    private val rejections = mutableListOf<PhoneTool?>()
    private var failure: PhoneCommsResolution? = null
    private var afterBlock: () -> Unit = {}
    private fun ownerMonitor(): Any = owner
    private val backend = object : PhoneCommsBackend {
        var binding = PhoneCommsBinding(rawContactId = 19, version = 2, fields = mapOf("name" to "예시"))
        var prepares = 0
        var approved: PreparedCommsCommand? = null
        val calls = mutableListOf<PreparedCommsCommand>()
        override suspend fun prepare(command: PhoneCommand): PhoneCommsResolution {
            prepares++
            failure?.let { return it }
            return PhoneCommsResolution.Resolved(binding)
        }
        override fun current(prepared: PreparedCommsCommand): Boolean {
            approved = prepared
            return binding == prepared.binding
        }
        override suspend fun recheck(prepared: PreparedCommsCommand) = PhoneCommsResolution.Resolved(binding)
        override suspend fun dispatch(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
            calls.add(prepared)
            return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        }
    }
    private val owner = PhoneOwnerRuntime(
        context, scope, voice, { link }, { allowed }, { results.add(it) }, { now }, comms = PhoneCommsExecutors(backend),
        requestOffer = { origin, id, mode ->
            assertFalse(Thread.holdsLock(ownerMonitor()))
            requests.add(PhoneToolOffer(id, "challenge", mode, origin))
        },
        ordinary = { _, block ->
            assertFalse(Thread.holdsLock(ownerMonitor()))
            ordinary.add(block)
            afterBlock()
            true
        },
        rejected = { origin, tool, current ->
            assertFalse(Thread.holdsLock(ownerMonitor()))
            assertEquals(link, origin)
            assertTrue(current())
            rejections.add(tool)
        },
    )
    private val pcm = ShortArray(2400) { 3 }
    private suspend fun prepare(command: PhoneCommand) = owner.prepare(command) as PhoneRuntime.Prepared
    private fun drain() = dispatcher.scheduler.runCurrent()
    private fun hold() {
        owner.hold()
        owner.capture(pcm, continuous = false)
        owner.release()
        drain()
    }

    @After fun stop() { scope.cancel(); drain() }

    @Test fun localRequestsNeverReachTheOrdinaryUplinkAndMustMatchTheOfferedId() {
        hold()
        assertEquals(PhoneToolMode.WRITE, requests.single().mode)
        assertTrue(ordinary.isEmpty())
        assertNull(owner.takeOriginal(offer.copy(id = "unrelated")))
        assertSame(heard, owner.takeOriginal(offer))
        heard = PhoneFinal("웹에서 서울 날씨 알려 줘", Source.OWNER_HOLD, now - 80, now)
        hold()
        assertSame(pcm, ordinary.single())
        assertEquals(1, requests.size)
        assertNull(owner.takeOriginal(offer))
        heard = PhoneFinal("벨로디 미디어 음량 알려 줘", Source.OWNER_WAKE, now - 80, now)
        owner.capture(pcm, true)
        drain()
        assertEquals(PhoneToolMode.READ, requests.last().mode)
        assertTrue(requests.first().id != requests.last().id)
        assertSame(heard, owner.takeOriginal(offer))
        assertEquals(1, ordinary.size)
    }

    @Test fun ambiguousEffectsAndExcludedOperationsDoNotBecomePlannerRequests() {
        for (request in listOf("손전등 켜 줘 그리고 문자 보내 줘", "오늘 25시 알람 설정해 줘", "와이파이 켜 줘")) {
            heard = PhoneFinal(request, Source.OWNER_HOLD, now - 80, now)
            hold()
            assertTrue(request, ordinary.isEmpty())
            assertTrue(request, requests.isEmpty())
        }
    }

    @Test fun ordinaryRequestsKeepTheirOriginalAudioAndInvalidationStopsTheNextBlock() {
        for (text in listOf("인터넷에서 손전등 찾아 주세요", "허용한 메일 읽어 줘", "연결한 캘린더 일정 확인해 줘",
            "웹에서 손전등 검색해 줘", "구글 캘린더에서 내일 일정 알려 줘", "가까운 충전소 길 안내해 줘",
            "역까지 길 안내해 줘", "다음 알람 언제야", "오늘 알람 언제야", "내일 알람 언제야", "배터리 몇 퍼센트야",
            "충전 중이야", "저장 공간 얼마나 남았어", "내 작업 시작해 줘", "두 번째 선택할게", "답을 읽어 줘", "초대", "검토", "거절", "확인")) {
            val count = ordinary.size
            heard = PhoneFinal(text, Source.OWNER_HOLD, now - 80, now)
            hold()
            assertEquals(text, count + 1, ordinary.size)
            assertSame(pcm, ordinary.last())
        }
        assertTrue(requests.isEmpty())
        assertTrue(rejections.isEmpty())
        val count = ordinary.size
        afterBlock = { owner.invalidate() }
        owner.hold()
        owner.capture(pcm, false)
        owner.capture(pcm.copyOf(), false)
        owner.release()
        drain()
        assertEquals(count + 1, ordinary.size)
    }

    @Test fun everyPrivateRejectionUsesTheOriginalLinkWithoutCallingAnExecutor() {
        for (text in listOf("웹에서 손전등 검색해 줘 그리고 수신 문자함 읽어 줘", "번호 2025550142로 전화하지 마",
            "미디어 볼륨 5단계로 바꿔 주고 불 꺼 줘", "다음 알람 꺼 줘", "알람을 예약해 줘", "앱 전용 파일 private.txt 찾아봐 줘",
            "이 앱의 비밀 알림 채널 삭제하지 마", "자료 제공자의 비밀 항목 삭제해", "신용카드로 결제한 체중 기록 취소해",
            "방금 들은 작업을 승인해", "기본 시계 앱의 전체 알람 읽어 줘")) {
            heard = PhoneFinal(text, Source.OWNER_HOLD, now - 80, now)
            val count = rejections.size
            hold()
            assertEquals(text, count + 1, rejections.size)
            assertNull(owner.takeOriginal(offer))
        }
        assertEquals("clock.list", rejections.last()?.id)
        assertTrue(ordinary.isEmpty())
        assertTrue(requests.isEmpty())
        assertTrue(backend.calls.isEmpty())
    }

    @Test fun ambiguousAndUnavailablePreparationNeverConferAnExecutor() = kotlinx.coroutines.runBlocking {
        val command = requireNotNull(PhoneCommandParser.parse(original))
        failure = PhoneCommsResolution.Ambiguous
        assertSame(PhoneRuntime.Refusal.AMBIGUOUS, owner.prepare(command))
        failure = PhoneCommsResolution.Unavailable("private provider detail")
        assertSame(PhoneRuntime.Refusal.UNAVAILABLE, owner.prepare(command))
        assertSame(PhoneRuntime.Refusal.SCHEDULE, owner.prepare(requireNotNull(PhoneCommandParser.parse(
            "이 앱의 요리 타이머 7번 10분으로 등록해 줘"))))
        assertTrue(backend.calls.isEmpty())
    }

    @Test fun nonDisplayableReadsShowOnlyAPrivateNoticeAndPreserveFreshnessChecks() {
        for (text in listOf("", "first\nsecond", "z".repeat(301))) {
            var fresh = true
            owner.localResult(ToolResult.Answer(text) { fresh })
            val shown = results.last() as ToolResult.Answer
            assertEquals("결과를 한 줄로 표시할 수 없어요.", shown.text)
            fresh = false
            assertFalse(shown.current())
        }
    }

    @Test fun onlyOneFreshFinalFromThisLinkAndHoldIsClaimable() {
        owner.capture(pcm, false)
        drain()
        assertNull(owner.takeOriginal(offer))
        hold()
        assertSame(heard, owner.takeOriginal(offer))
        assertNull(owner.takeOriginal(offer.copy(id = "two", nonce = "fresh")))
        hold()
        link++
        assertNull(owner.takeOriginal(offer.copy(origin = link)))
        link--
        hold()
        now = heard.began + 30_000
        assertNull(owner.takeOriginal(offer))
    }

    @Test fun rejectsUnverifiedWrongModeStaleFutureAndInvalidatedWork() {
        for (bad in listOf(
            PhoneFinal(original, Source.UNVERIFIED, now, now),
            PhoneFinal("벨로디 $original", Source.OWNER_WAKE, now, now),
            PhoneFinal(original, Source.OWNER_HOLD, now - 101, now),
            PhoneFinal(original, Source.OWNER_HOLD, now, now + 1),
        )) {
            heard = bad
            hold()
            assertNull(owner.takeOriginal(offer))
        }
        heard = PhoneFinal(original, Source.OWNER_HOLD, now, now)
        owner.hold()
        owner.capture(pcm, false)
        drain()
        owner.release()
        owner.invalidate()
        drain()
        assertNull(owner.takeOriginal(offer))
        allowed = false
        hold()
        allowed = true
        assertNull(owner.takeOriginal(offer))
        assertEquals(opened, closed)
    }

    @Test fun continuousNeedsAnExplicitWakeAndNeverReusesAnOlderFinal() {
        heard = PhoneFinal(original, Source.OWNER_WAKE, now, now)
        owner.capture(pcm, true)
        drain()
        assertNull(owner.takeOriginal(offer))
        heard = PhoneFinal("헤이 벨로디 $original", Source.OWNER_WAKE, now, now)
        owner.capture(pcm, true)
        drain()
        assertSame(heard, owner.takeOriginal(offer))
        owner.capture(pcm, true)
        drain()
        now++
        owner.capture(pcm, true)
        assertNull(owner.takeOriginal(offer))
        drain()
        assertNull(owner.takeOriginal(offer))
    }

    @Test fun wakeStreamCannotReplaceTheFirstFinalWithAnother() {
        heard = PhoneFinal("벨로디 $original", Source.OWNER_WAKE, now, now)
        trailingFinal = PhoneFinal("벨로디 손전등 켜 줘", Source.OWNER_WAKE, now, now)
        owner.capture(pcm, true)
        drain()
        assertEquals(1, closed)
        assertNull(owner.takeOriginal(offer))
        trailingFinal = null
        owner.capture(pcm, true)
        drain()
        owner.capture(pcm, true)
        drain()
        assertNull(owner.takeOriginal(offer))
        owner.capture(pcm, true)
        owner.capture(pcm, true) // Queued together, with identical elapsed timestamps.
        drain()
        assertNull(owner.takeOriginal(offer))
    }

    @Test fun verifierLossDiscardsCompletedRequestAndQueuedPrivateAudioWithoutRecovery() {
        hold()
        ready = false
        assertNull(owner.takeOriginal(offer))
        ready = true
        assertNull(owner.takeOriginal(offer))
        val replies = mutableListOf<PhoneFinal>()
        val input = checkNotNull(owner.listen { replies.add(it) })
        heard = PhoneFinal("벨로디 승인해", Source.OWNER_WAKE, now, now)
        input.push(pcm, pcm.size)
        ready = false
        input.push(pcm, pcm.size)
        ready = true
        input.push(pcm, pcm.size)
        drain()
        assertTrue(replies.isEmpty())
    }

    @Test fun preparedApprovalCannotResumeAfterVerifierLoss() {
        kotlinx.coroutines.runBlocking {
            val command = checkNotNull(PhoneCommandParser.parse(original))
            val prepared = prepare(command)
            assertTrue(prepared.current())
            ready = false
            assertFalse(prepared.current())
            ready = true
            assertFalse(prepared.current())
            assertSame(ToolResult.Ambiguous, prepared.executor.execute(command))
            assertTrue(backend.calls.isEmpty())
        }
    }

    @Test fun writeOnlyConsumesANewPrivateHoldAfterTheProposalAndEchoBoundary() {
        val frames = mutableListOf<JSONObject>()
        var input: PhoneListener? = null
        var spoken = ""
        var protected = false
        val control = TaskControl(
            scope, { link }, { _, text -> frames.add(JSONObject(text)) }, { false }, { _, _ -> error("delegation") },
            io = dispatcher, lookupTimers = dispatcher, elapsed = { now }, lookupReady = { true },
            phoneDevice = { "device" }, phoneEligible = { true }, phoneRuntime = owner,
            invalidateCapture = owner::invalidate,
            phoneAudio = object : PhoneAudio {
                override fun protect(): Boolean { protected = true; return true }
                override suspend fun clearEcho() = spoken.isNotEmpty()
                override fun listen(listener: PhoneListener): Boolean { input = listener; return true }
                override fun release() { protected = false }
            },
            phonePrompt = {
                object : PhonePrompt {
                    override suspend fun play(utterance: String, text: String): Boolean {
                        assertTrue(protected)
                        assertTrue(backend.calls.isEmpty())
                        assertEquals(1, backend.prepares)
                        spoken = text
                        return true
                    }
                    override fun valid() = true
                    override fun stop() = Unit
                }
            },
        )
        control.bind(link, phoneTools = true)
        control.foreground(1, true)
        hold()
        control.phoneOffer(offer)
        drain()
        assertEquals("phone_ready", frames.single().getString("type"))
        val review = checkNotNull(backend.approved)
        assertEquals(review.command.proposal, spoken)
        now += 200
        heard = PhoneFinal("방금 들은 작업을 승인해", Source.OWNER_HOLD, now - 80, now)
        val listener = checkNotNull(input)
        owner.hold()
        listener.push(pcm, pcm.size)
        drain()
        assertTrue(backend.calls.isEmpty())
        owner.release()
        drain()
        assertSame(review, backend.calls.single())
        assertEquals(1, backend.prepares)
        assertTrue(results.single() is ToolResult.Failed)
        assertEquals(listOf("phone_ready", "phone_approval", "phone_completion"), frames.map { it.getString("type") })
        assertFalse(frames.toString().contains("예시"))
        assertFalse(frames.toString().contains("승인"))
        assertEquals(2, opened)
        assertEquals(opened, closed)
        listener.push(pcm, pcm.size)
        control.phoneOffer(offer)
        drain()
        assertEquals(1, backend.calls.size)
    }

    @Test fun noVerifierOrSilentAudioCannotIssueOwnerEvidence() {
        val unavailable = PhoneOwnerRuntime(context, scope, null, { link }, { true }, { error("result") }, { now },
            requestOffer = { _, _, _ -> error("no request") }, ordinary = { _, _ -> error("no uplink") },
            rejected = { _, _, _ -> error("no local rejection") })
        unavailable.hold()
        unavailable.capture(pcm, false)
        unavailable.release()
        drain()
        assertNull(unavailable.takeOriginal(offer))
        assertNull(unavailable.listen { error("approval") })
        owner.hold()
        owner.capture(ShortArray(pcm.size), false)
        owner.release()
        drain()
        assertNull(owner.takeOriginal(offer))
    }

    @Test fun systemReadUsesThePreparedTokenOnlyOnce() {
        val command = checkNotNull(PhoneCommandParser.parse("미디어 음량 알려 줘"))
        kotlinx.coroutines.runBlocking {
            val prepared = prepare(command)
            assertSame(command, prepared.command)
            assertTrue(prepared.executor.execute(command) is ToolResult.Answer)
            assertFalse(prepared.current())
            assertSame(ToolResult.Ambiguous, prepared.executor.execute(command))
        }
    }

    @Test fun queuedRepliesCannotCrossCloseOrCarryAnOldHold() {
        val replies = mutableListOf<PhoneFinal>()
        heard = PhoneFinal("승인합니다", Source.OWNER_HOLD, now - 80, now)
        owner.hold()
        val first = checkNotNull(owner.listen { replies.add(it) })
        first.push(pcm, pcm.size)
        owner.release()
        drain()
        assertEquals(0, opened)
        owner.hold()
        first.push(pcm, pcm.size)
        owner.release()
        first.close()
        drain()
        assertTrue(replies.isEmpty())
        val next = checkNotNull(owner.listen { replies.add(it) })
        heard = PhoneFinal("벨로디 승인해", Source.OWNER_WAKE, now - 80, now)
        first.push(pcm, pcm.size)
        next.push(pcm, pcm.size)
        drain()
        assertSame(heard, replies.single())
    }

    @Test fun preparedTokenRejectsReplacementAndMutationsWithoutResolvingAgain() {
        val command = checkNotNull(PhoneCommandParser.parse(original))
        kotlinx.coroutines.runBlocking {
            val replaced = prepare(command)
            assertSame(command, replaced.command)
            assertSame(ToolResult.Ambiguous, replaced.executor.execute(checkNotNull(PhoneCommandParser.parse(original))))
            val initial = backend.binding
            for (changed in listOf(
                initial.copy(rawContactId = 21), initial.copy(version = 3), initial.copy(fields = mapOf("name" to "다른")),
            )) {
                backend.binding = initial
                val bound = prepare(command)
                assertTrue(bound.current())
                backend.binding = changed
                assertFalse(bound.current())
                assertSame(ToolResult.Ambiguous, bound.executor.execute(command))
                backend.binding = initial
                assertSame(ToolResult.Ambiguous, bound.executor.execute(command))
            }
        }
        assertEquals(4, backend.prepares)
        assertTrue(backend.calls.isEmpty())
    }

    @Test fun mediaReadUsesTheReviewedFileNotAReplacementWithTheSameName() {
        val file = context.getFileStreamPath("owner.txt")
        file.writeText("first")
        try {
            kotlinx.coroutines.runBlocking {
                val command = checkNotNull(PhoneCommandParser.parse("앱 전용 파일 owner.txt 읽어 줘"))
                val bound = prepare(command)
                assertTrue(bound.current())
                file.writeText("second")
                assertFalse(bound.current())
                assertSame(ToolResult.Ambiguous, bound.executor.execute(command))
                val fresh = prepare(checkNotNull(PhoneCommandParser.parse("앱 전용 파일 owner.txt 읽어 줘")))
                assertEquals("second", (fresh.executor.execute(fresh.command) as ToolResult.Answer).text)
            }
        } finally { file.delete() }
    }
}
