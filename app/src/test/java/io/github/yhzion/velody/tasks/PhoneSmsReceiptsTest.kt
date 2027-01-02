package io.github.yhzion.velody.tasks

import android.Manifest
import android.app.Activity
import android.app.Application
import android.app.PendingIntent
import android.content.Intent
import android.os.Build
import android.os.Looper
import android.telephony.SmsManager
import android.telephony.SmsMessage
import android.telephony.SubscriptionManager
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowSmsManager
import org.robolectric.shadows.ShadowSubscriptionManager

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [30, 34])
class PhoneSmsReceiptsTest {
    private lateinit var app: Application
    private lateinit var executor: PhoneCommsExecutors
    private lateinit var sms: ShadowSmsManager
    private val destination = "+12025550142"
    private val subscription = 7

    @Before fun setup() {
        app = ApplicationProvider.getApplicationContext()
        shadowOf(app).grantPermissions(Manifest.permission.SEND_SMS, Manifest.permission.READ_PHONE_STATE)
        if (Build.VERSION.SDK_INT < 33) {
            shadowOf(app).grantPermissions("${app.packageName}.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION")
        }
        val info = ShadowSubscriptionManager.SubscriptionInfoBuilder.newBuilder()
            .setId(subscription).setSimSlotIndex(1).buildSubscriptionInfo()
        shadowOf(requireNotNull(app.getSystemService(SubscriptionManager::class.java))).apply {
            setReadPhoneStatePermission(true)
            setActiveSubscriptionInfos(info)
        }
        // The default is deliberately not the approved line. Only inspect the selected manager.
        ShadowSmsManager.setDefaultSmsSubscriptionId(2)
        @Suppress("DEPRECATION")
        val manager = if (Build.VERSION.SDK_INT >= 31) {
            requireNotNull(app.getSystemService(SmsManager::class.java)).createForSubscriptionId(subscription)
        } else SmsManager.getSmsManagerForSubscriptionId(subscription)
        sms = shadowOf(manager)
        sms.clearLastSentTextMessageParams()
        sms.clearLastSentMultipartTextMessageParams()
        executor = PhoneCommsExecutors(AndroidPhoneCommsBackend(app))
    }

    private fun command(text: String = "연습") = PhoneCommand(
        requireNotNull(PhoneToolCatalog["sms.send"]), PhoneArgs.Sms(subscription, destination, text), "예시", "연습",
    )

    // Basic 3GPP status report: no SMSC, STATUS-REPORT, MR=42, 11-digit international
    // TP-RA in swapped BCD, two valid timestamps, then TP-ST. No live messaging involved.
    private fun pdu(status: Int) = byteArrayOf(
        0, 2, 42, 11, 0x91.toByte(), 0x21, 0x20, 0x55, 0x05, 0x41, 0xf2.toByte(),
        0x62, 0x10, 0x31, 0x21, 0x00, 0x00, 0, 0x62, 0x10, 0x31, 0x21, 0x00, 0x20, 0,
        status.toByte(),
    )

    private fun report(status: Int = 0) = Intent().putExtra("format", SmsMessage.FORMAT_3GPP).putExtra("pdu", pdu(status))

    private fun PendingIntent.fire(fill: Intent? = null, code: Int = Activity.RESULT_OK) {
        send(app, code, fill)
        shadowOf(Looper.getMainLooper()).idle()
    }

    private fun assertClean(vararg callbacks: PendingIntent) {
        for (callback in callbacks) {
            val shadow = shadowOf(callback)
            assertTrue(shadow.isCanceled)
            assertFalse(shadowOf(app).registeredReceivers.any { it.intentFilter.hasAction(shadow.savedIntent.action) })
        }
    }

    @Test fun callbackResultIsNotDeliveryAndOnlyMatchingTerminalReportsCount() = runTest {
        suspend fun outcome(fill: Intent, code: Int = Activity.RESULT_OK): ToolResult.Delivery {
            sms.clearLastSentTextMessageParams()
            val result = async(start = CoroutineStart.UNDISPATCHED) { executor.execute(command()) }
            val sent = requireNotNull(sms.lastSentTextMessageParams)
            assertEquals(destination, sent.destinationAddress)
            assertEquals("연습", sent.text)
            sent.sentIntent.fire()
            sent.deliveryIntent.fire(fill, code)
            val delivery = (result.await() as ToolResult.Sent).delivery
            assertClean(sent.sentIntent, sent.deliveryIntent)
            return delivery
        }
        assertEquals(ToolResult.Delivery.DELIVERED, outcome(report()))
        assertEquals(ToolResult.Delivery.FAILED, outcome(report(0x40)))
        assertEquals(ToolResult.Delivery.FAILED, outcome(report(0x65)))
        for (fill in listOf(
            Intent(), Intent().putExtra("pdu", pdu(0)), report().putExtra("format", SmsMessage.FORMAT_3GPP2),
            report().putExtra("pdu", pdu(0).copyOf(15)), report().putExtra("pdu", pdu(0).apply { this[1] = 0 }),
            report().putExtra("pdu", pdu(0).apply { this[10] = 0xf3.toByte() }),
            report().putExtra("pdu", pdu(0).apply { this[12] = 0 }),
            report().putExtra(SubscriptionManager.EXTRA_SUBSCRIPTION_INDEX, 2),
            report(0x01), report(0x20), report(0x3f), report(0x7f), report(0xff),
        )) assertEquals(ToolResult.Delivery.NO_REPORT, outcome(fill))
        assertEquals(ToolResult.Delivery.NO_REPORT, outcome(report(), Activity.RESULT_CANCELED))
    }

    @Test fun multipartKeepsOneMessageAndRequiresEveryDistinctSentAndDeliveryIntent() = runTest {
        val body = "가".repeat(80)
        val result = async(start = CoroutineStart.UNDISPATCHED) { executor.execute(command(body)) }
        val sent = requireNotNull(sms.lastSentMultipartTextMessageParams)
        assertNull(sms.lastSentTextMessageParams)
        assertEquals(destination, sent.destinationAddress)
        assertEquals(body, sent.parts.joinToString(""))
        assertEquals(2, sent.parts.size)
        val callbacks = sent.sentIntents + sent.deliveryIntents
        assertEquals(4, callbacks.toSet().size)
        for (callback in callbacks) {
            assertEquals(app.packageName, shadowOf(callback).savedIntent.`package`)
            assertTrue(shadowOf(callback).flags and PendingIntent.FLAG_ONE_SHOT != 0)
            assertEquals(callback in sent.sentIntents, shadowOf(callback).flags and PendingIntent.FLAG_IMMUTABLE != 0)
        }
        sent.sentIntents[1].fire()
        sent.deliveryIntents[0].fire(report())
        sent.sentIntents[0].fire()
        sent.deliveryIntents[1].fire(report())
        assertEquals(ToolResult.Delivery.DELIVERED, (result.await() as ToolResult.Sent).delivery)
        assertClean(*callbacks.toTypedArray())

        val incomplete = async(start = CoroutineStart.UNDISPATCHED) { executor.execute(command(body)) }
        val next = requireNotNull(sms.lastSentMultipartTextMessageParams)
        next.sentIntents.forEach { it.fire() }
        next.deliveryIntents.first().fire(report())
        assertEquals(ToolResult.Delivery.NO_REPORT, (incomplete.await() as ToolResult.Sent).delivery)
        assertClean(*next.deliveryIntents.toTypedArray())
    }

    @Test fun simultaneousMessagesCannotBorrowEachOthersReports() = runTest {
        val first = async(start = CoroutineStart.UNDISPATCHED) { executor.execute(command()) }
        val a = requireNotNull(sms.lastSentTextMessageParams)
        val second = async(start = CoroutineStart.UNDISPATCHED) { executor.execute(command()) }
        val b = requireNotNull(sms.lastSentTextMessageParams)
        a.sentIntent.fire()
        b.deliveryIntent.fire(report())
        assertEquals(ToolResult.Delivery.NO_REPORT, (first.await() as ToolResult.Sent).delivery)
        assertEquals(ToolResult.Stage.SEND, (second.await() as ToolResult.Unverified).stage)
        assertClean(a.sentIntent, a.deliveryIntent, b.sentIntent, b.deliveryIntent)
    }

    @Test fun sendFailureAndCancellationDisposeOutstandingReceipts() = runTest {
        val failed = async(start = CoroutineStart.UNDISPATCHED) { executor.execute(command()) }
        val a = requireNotNull(sms.lastSentTextMessageParams)
        a.sentIntent.fire(code = SmsManager.RESULT_ERROR_NO_SERVICE)
        assertEquals(ToolResult.Stage.SEND, (failed.await() as ToolResult.Failed).stage)
        assertClean(a.sentIntent, a.deliveryIntent)

        val unknown = async(start = CoroutineStart.UNDISPATCHED) { executor.execute(command()) }
        val noStatus = requireNotNull(sms.lastSentTextMessageParams)
        noStatus.sentIntent.fire(code = 999)
        assertEquals(ToolResult.Stage.SEND, (unknown.await() as ToolResult.Unverified).stage)
        assertClean(noStatus.sentIntent, noStatus.deliveryIntent)

        var returned = false
        val cancelled = async(start = CoroutineStart.UNDISPATCHED) {
            executor.execute(command())
            returned = true
        }
        val b = requireNotNull(sms.lastSentTextMessageParams)
        assertFalse(shadowOf(b.deliveryIntent).isCanceled)
        cancelled.cancel()
        cancelled.join()
        assertFalse(returned)
        assertClean(b.sentIntent, b.deliveryIntent)
    }
}
