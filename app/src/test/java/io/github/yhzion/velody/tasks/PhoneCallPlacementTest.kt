package io.github.yhzion.velody.tasks

import android.Manifest
import android.app.Application
import android.content.ComponentName
import android.net.Uri
import android.telecom.PhoneAccount
import android.telecom.PhoneAccountHandle
import android.telecom.TelecomManager
import android.telephony.SubscriptionManager
import android.telephony.TelephonyManager
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSubscriptionManager
import org.robolectric.shadows.ShadowSystemProperties
import org.robolectric.shadows.ShadowTelecomManager

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [30, 34])
class PhoneCallPlacementTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val telecom = requireNotNull(app.getSystemService(TelecomManager::class.java))
    private val phone = requireNotNull(app.getSystemService(TelephonyManager::class.java))
    private val subscriptions = requireNotNull(app.getSystemService(SubscriptionManager::class.java))
    private val outgoing = shadowOf(telecom)
    private val backend = AndroidPhoneCommsBackend(app)
    private val executor = PhoneCommsExecutors(backend)
    private val destination = "+12025550142"
    private val command = requireNotNull(PhoneCommandParser.parse("번호 ${destination}로 일반 전화를 걸어 줘"))
    private val first = PhoneAccountHandle(ComponentName(app, "test.Sim"), "Aa")
    private val second = PhoneAccountHandle(first.componentName, "BB")

    private fun register(handle: PhoneAccountHandle, sim: Boolean = true) {
        val capabilities = PhoneAccount.CAPABILITY_CALL_PROVIDER or (if (sim) PhoneAccount.CAPABILITY_SIM_SUBSCRIPTION else 0)
        telecom.registerPhoneAccount(PhoneAccount.builder(handle, "test").setCapabilities(capabilities)
            .addSupportedUriScheme(PhoneAccount.SCHEME_TEL).build())
        outgoing.enablePhoneAccount(handle, true)
        shadowOf(phone).setPhoneAccountHandleSubscriptionId(handle, 7)
    }

    private fun active(slot: Int) {
        shadowOf(subscriptions).setActiveSubscriptionInfos(ShadowSubscriptionManager.SubscriptionInfoBuilder.newBuilder()
            .setId(7).setSimSlotIndex(slot).buildSubscriptionInfo())
    }

    @Before fun setup() {
        shadowOf(app).grantPermissions(Manifest.permission.READ_PHONE_STATE, Manifest.permission.CALL_PHONE)
        outgoing.setReadPhoneStatePermission(true)
        outgoing.setCallPhonePermission(true)
        outgoing.setCallRequestMode(ShadowTelecomManager.CallRequestMode.MANUAL)
        shadowOf(phone).setReadPhoneStatePermission(true)
        shadowOf(subscriptions).setReadPhoneStatePermission(true)
        register(first)
        outgoing.setDefaultOutgoingPhoneAccount(PhoneAccount.SCHEME_TEL, first)
        active(1)
    }

    @Test fun oneBoundRequestIsNotEvidenceOfConnection() = runTest {
        val token = requireNotNull(executor.prepare(command))
        assertEquals(1, token.binding.simSlot)
        assertTrue(executor.current(token))
        assertTrue(outgoing.allOutgoingCalls.isEmpty())
        assertEquals(ToolResult.Stage.CONNECTION, (executor.dispatch(token) as ToolResult.Unverified).stage)
        assertSame(ToolResult.Ambiguous, executor.dispatch(token))
        val call = outgoing.onlyOutgoingCall
        assertEquals(Uri.fromParts("tel", destination, null), call.address)
        assertEquals(first, call.phoneAccount)
        assertNull(shadowOf(app).nextStartedActivity)
    }

    @Test fun anotherAccountEvenWithTheSameSubscriptionCannotInheritApproval() = runTest {
        register(second)
        val reviewed = requireNotNull(executor.prepare(command))
        outgoing.removeDefaultOutgoingPhoneAccount("tel")
        assertNull(executor.prepare(command))
        outgoing.setDefaultOutgoingPhoneAccount("tel", second)
        assertFalse(executor.current(reviewed))
        assertSame(ToolResult.Ambiguous, executor.dispatch(reviewed))
        assertSame(PhoneCommsDispatchOutcome.Ambiguous, backend.dispatch(reviewed))
        assertTrue(outgoing.allOutgoingCalls.isEmpty())
    }

    @Test fun lossOfEitherGrantWhileAwaitingConsentCannotPlaceACall() = runTest {
        for (permission in listOf(Manifest.permission.CALL_PHONE, Manifest.permission.READ_PHONE_STATE)) {
            val token = requireNotNull(executor.prepare(command))
            shadowOf(app).denyPermissions(permission)
            assertFalse(executor.current(token))
            assertNull(executor.prepare(command))
            assertTrue(executor.dispatch(token) is ToolResult.Unavailable)
            shadowOf(app).grantPermissions(permission)
            assertSame(ToolResult.Ambiguous, executor.dispatch(token))
        }
        assertTrue(outgoing.allOutgoingCalls.isEmpty())
    }

    @Test fun existingCallDisabledOrNonSimAccountAndMovedSimNeverDial() = runTest {
        val token = requireNotNull(executor.prepare(command))
        active(0)
        assertFalse(executor.current(token))
        assertSame(ToolResult.Ambiguous, executor.dispatch(token))
        outgoing.setIsInCall(true)
        assertNull(executor.prepare(command))
        outgoing.setIsInCall(false)
        outgoing.enablePhoneAccount(first, false)
        assertNull(executor.prepare(command))
        register(second, sim = false)
        outgoing.setDefaultOutgoingPhoneAccount("tel", second)
        assertNull(executor.prepare(command))
        assertTrue(outgoing.allOutgoingCalls.isEmpty())
    }

    @Test fun aLongDestinationNewlyClassifiedAsEmergencyAlsoStopsFinalDispatch() = runTest {
        val digits = "2025550142"
        val local = requireNotNull(PhoneCommandParser.parse("${digits}로 전화 걸어 줘"))
        val token = requireNotNull(executor.prepare(local))
        ShadowSystemProperties.override("ril.ecclist", digits)
        assertTrue(phone.isEmergencyNumber(digits))
        assertNull(executor.prepare(local))
        assertFalse(executor.current(token))
        assertSame(PhoneCommsDispatchOutcome.Ambiguous, backend.dispatch(token))
        for (invalid in listOf("112", "911", "*123#", "2025550142,1", "2025550142;2")) {
            assertNull(PhoneCommandParser.parse("${invalid}로 전화 걸어 줘"))
            assertNull(executor.prepare(PhoneCommand(command.tool, PhoneArgs.Number(invalid), command.target, command.proposal)))
        }
        assertTrue(outgoing.allOutgoingCalls.isEmpty())
    }
}
