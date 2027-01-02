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
    private val offer = PhoneToolOffer("one", "challenge", PhoneToolMode.WRITE, link)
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
    private val backend = object : PhoneCommsBackend {
        var binding = PhoneCommsBinding(rawContactId = 19, version = 2, fields = mapOf("name" to "예시"))
        var prepares = 0
        var approved: PreparedCommsCommand? = null
        val calls = mutableListOf<PreparedCommsCommand>()
        override suspend fun prepare(command: PhoneCommand): PhoneCommsResolution {
            prepares++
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
    )
    private val pcm = ShortArray(2400) { 3 }
    private fun drain() = dispatcher.scheduler.runCurrent()
    private fun hold() {
        owner.hold()
        owner.capture(pcm, continuous = false)
        owner.release()
        drain()
    }

    @After fun stop() { scope.cancel(); drain() }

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
            val prepared = checkNotNull(owner.prepare(command))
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
        heard = PhoneFinal("승인합니다", Source.OWNER_HOLD, now - 80, now)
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
        val unavailable = PhoneOwnerRuntime(context, scope, null, { link }, { true }, { error("result") }, { now })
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
            val prepared = checkNotNull(owner.prepare(command))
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
            val replaced = checkNotNull(owner.prepare(command))
            assertSame(command, replaced.command)
            assertSame(ToolResult.Ambiguous, replaced.executor.execute(checkNotNull(PhoneCommandParser.parse(original))))
            val initial = backend.binding
            for (changed in listOf(
                initial.copy(rawContactId = 21), initial.copy(version = 3), initial.copy(fields = mapOf("name" to "다른")),
            )) {
                backend.binding = initial
                val bound = checkNotNull(owner.prepare(command))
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
                val bound = checkNotNull(owner.prepare(command))
                assertTrue(bound.current())
                file.writeText("second")
                assertFalse(bound.current())
                assertSame(ToolResult.Ambiguous, bound.executor.execute(command))
                val fresh = checkNotNull(owner.prepare(checkNotNull(PhoneCommandParser.parse("앱 전용 파일 owner.txt 읽어 줘"))))
                assertEquals("second", (fresh.executor.execute(fresh.command) as ToolResult.Answer).text)
            }
        } finally { file.delete() }
    }
}
