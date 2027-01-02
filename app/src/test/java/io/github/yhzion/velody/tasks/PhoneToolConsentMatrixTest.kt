package io.github.yhzion.velody.tasks

import android.Manifest
import android.app.Application
import android.content.ComponentName
import android.telecom.PhoneAccount
import android.telecom.PhoneAccountHandle
import android.telecom.TelecomManager
import android.telephony.SubscriptionManager
import android.telephony.TelephonyManager
import androidx.test.core.app.ApplicationProvider
import io.github.yhzion.velody.tasks.PhoneFinal.Source
import io.github.yhzion.velody.voice.PhoneToolMode
import io.github.yhzion.velody.voice.ServerEvent.PhoneToolOffer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSubscriptionManager
import org.robolectric.shadows.ShadowTelecomManager

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PhoneToolConsentMatrixTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val dispatcher = StandardTestDispatcher()
    private val scope = CoroutineScope(dispatcher)
    private val link = 9L
    private val pcm = ShortArray(2400) { 8 }
    private var now = 50_000L
    private var text = ""
    private var wake = false
    private var listener: PhoneListener? = null
    private var proposal = ""
    private val offers = mutableListOf<PhoneToolOffer>()
    private val frames = mutableListOf<JSONObject>()
    private lateinit var control: TaskControl
    private var verifierReady = true
    private val verifier = object : PhoneOwnerRecognizer {
        override fun available() = verifierReady
        override fun open() = object : PhoneOwnerRecognizer.Stream {
            private var held: PhoneFinal? = null
            override fun accept(samples: ShortArray, ended: Long): PhoneFinal? {
                if (wake) return PhoneFinal("헤이 벨로디 $text", Source.OWNER_WAKE, ended - 50, ended)
                held = PhoneFinal(text, Source.OWNER_HOLD, ended - 50, ended)
                return null
            }
            override fun finish() = held
            override fun close() = Unit
        }
    }
    private val owner = PhoneOwnerRuntime(
        app, scope, verifier, { link }, { control.canCapturePhone() }, { control.phoneResult(it) }, { now },
        requestOffer = { origin, id, mode -> offers.add(PhoneToolOffer(id, "fresh", mode, origin)) },
        ordinary = { _, _ -> error("private recording escaped") },
        rejected = { _, _, _ -> error("valid owner command rejected before preparation") },
    )

    private fun initialize() {
        control = TaskControl(
            scope, { link }, { _, frame -> frames.add(JSONObject(frame)) }, { false }, { _, _ -> error("delegation") },
            io = dispatcher, lookupTimers = dispatcher, elapsed = { now }, lookupReady = { true },
            phoneDevice = { "device" }, phoneEligible = { true }, phoneRuntime = owner, invalidateCapture = owner::invalidate,
            phoneAudio = object : PhoneAudio {
                override fun protect() = true
                override suspend fun clearEcho() = proposal.isNotEmpty()
                override fun listen(listener: PhoneListener): Boolean { this@PhoneToolConsentMatrixTest.listener = listener; return true }
                override fun release() { listener = null }
            },
            phonePrompt = { object : PhonePrompt {
                override suspend fun play(utterance: String, text: String): Boolean { proposal = text; return true }
                override fun valid() = true
                override fun stop() = Unit
            } },
        )
        control.bind(link, phoneTools = true)
        control.foreground(1, true)
    }

    private fun utter(words: String, reply: Boolean = false) {
        text = words
        now += 200
        if (!wake) owner.hold()
        if (reply) requireNotNull(listener).push(pcm, pcm.size) else owner.capture(pcm, wake)
        if (!wake) owner.release()
        dispatcher.scheduler.runCurrent()
    }

    @Test fun holdRequestAndFreshWakeApprovalSubmitOnlyTheSpokenSimAndNumber() {
        val telecom = requireNotNull(app.getSystemService(TelecomManager::class.java))
        val phone = requireNotNull(app.getSystemService(TelephonyManager::class.java))
        val subs = requireNotNull(app.getSystemService(SubscriptionManager::class.java))
        val account = PhoneAccountHandle(ComponentName(app, "test.Sim"), "local")
        shadowOf(app).grantPermissions(Manifest.permission.CALL_PHONE, Manifest.permission.READ_PHONE_STATE)
        shadowOf(telecom).apply {
            setCallRequestMode(ShadowTelecomManager.CallRequestMode.MANUAL)
            setReadPhoneStatePermission(true)
            setCallPhonePermission(true)
        }
        telecom.registerPhoneAccount(PhoneAccount.builder(account, "test")
            .setCapabilities(PhoneAccount.CAPABILITY_SIM_SUBSCRIPTION or PhoneAccount.CAPABILITY_CALL_PROVIDER)
            .addSupportedUriScheme("tel").build())
        shadowOf(telecom).enablePhoneAccount(account, true)
        shadowOf(phone).setReadPhoneStatePermission(true)
        shadowOf(phone).setPhoneAccountHandleSubscriptionId(account, 7)
        shadowOf(subs).setReadPhoneStatePermission(true)
        shadowOf(subs).setActiveSubscriptionInfos(ShadowSubscriptionManager.SubscriptionInfoBuilder.newBuilder()
            .setId(7).setSimSlotIndex(1).buildSubscriptionInfo())
        try {
            initialize()
            utter("번호 +12025550142로 일반 전화를 걸어 줘")
            val offer = offers.single()
            assertEquals(PhoneToolMode.WRITE, offer.mode)
            control.phoneOffer(offer)
            dispatcher.scheduler.runCurrent()
            assertEquals("2번 유심으로 번호 +12025550142로 일반 전화를 겁니다. 진행할까요?", proposal)
            assertEquals("phone_ready", frames.single().getString("type"))
            assertTrue(shadowOf(telecom).allOutgoingCalls.isEmpty())
            wake = true
            utter("방금 들은 작업을 승인해", reply = true)
            assertEquals(account, shadowOf(telecom).onlyOutgoingCall.phoneAccount)
            assertEquals("+12025550142", shadowOf(telecom).onlyOutgoingCall.address.schemeSpecificPart)
            assertEquals("approved", frames[1].getString("authorization"))
            assertEquals("unverified", frames.last().getString("result"))
            assertEquals("전화 연결 여부를 확인하지 못했어요.", control.lookupAnswer.value)
            assertFalse("12025550142" in frames.toString())
        } finally { scope.cancel() }
    }

    @Test fun directedWakeReadsTheActualAppFileWithoutSpeakingOrApproving() {
        val file = app.getFileStreamPath("readable.txt")
        try {
            file.writeText("privateValue")
            initialize()
            wake = true
            utter("앱 전용 파일 readable.txt 읽어 줘")
            assertEquals(PhoneToolMode.READ, offers.single().mode)
            control.phoneOffer(offers.single())
            dispatcher.scheduler.runCurrent()
            assertEquals("privateValue", control.lookupAnswer.value)
            assertEquals("", proposal)
            assertEquals(listOf("phone_ready", "phone_completion"), frames.map { it.getString("type") })
            assertFalse("privateValue" in frames.toString() || "readable.txt" in frames.toString())
        } finally {
            scope.cancel()
            file.delete()
        }
    }

    @Test fun verifierOutageAfterOfferCannotExecuteStaleReadAfterRecovery() {
        val file = app.getFileStreamPath("stale.txt")
        try {
            file.writeText("privateValue")
            initialize()
            wake = true
            utter("앱 전용 파일 stale.txt 읽어 줘")
            val offer = offers.single()
            control.phoneOffer(offer)
            verifierReady = false
            assertFalse(owner.available())
            verifierReady = true
            dispatcher.scheduler.runCurrent()
            assertNull(control.lookupAnswer.value)
            assertEquals(listOf("phone_approval"), frames.map { it.getString("type") })
            assertEquals("revoked", frames.single().getString("authorization"))
        } finally {
            scope.cancel()
            file.delete()
        }
    }
}
