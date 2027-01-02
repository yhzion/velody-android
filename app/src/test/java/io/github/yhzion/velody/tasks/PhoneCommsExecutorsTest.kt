package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.tasks.PhoneCommsDispatchOutcome.Observed
import io.github.yhzion.velody.tasks.PhoneCommsResolution.Resolved
import java.time.ZonedDateTime
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertFalse
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class PhoneCommsExecutorsTest {
    private val now = ZonedDateTime.parse("2027-01-01T08:00:00Z")

    @Test
    fun supportedIdsAreExactlyTheSettledCommunicationOperations() {
        val expected = setOf(
            "contact.read", "contact.create", "contact.edit", "contact.delete",
            "event.read", "event.create", "event.edit", "event.delete",
            "reminder.read", "reminder.create", "reminder.edit", "reminder.delete",
            "document.read", "document.create", "document.edit", "document.delete",
            "provider.read", "provider.create", "provider.edit", "provider.delete",
            "health.read", "health.create", "health.edit", "health.delete",
            "emergency.check", "smsInbox.read", "phone.sim", "phone.subscription", "phone.number",
            "call.placeCall", "sms.send", "instances.read", "function.metadata", "function.execute",
            "account.visible", "account.add", "account.change", "account.remove", "role.held",
        )
        val executor = PhoneCommsExecutors(FakeBackend())
        assertEquals(39, executor.supportedIds.size)
        assertEquals(expected, executor.supportedIds)
        assertTrue(executor.supportedIds.none { PhoneToolCatalog[it]?.mode == PhoneTool.Mode.X })
    }

    @Test
    fun prepareRetainsTheOriginalCommandAndDispatchRechecksBeforeWriting() = runTest {
        val command = command("주소록의 예시 연락처 값을 연습으로 변경해 줘")
        val binding = PhoneCommsBinding(rawContactId = 7, version = 6, fields = mapOf("aggregateId" to 11L))
        val backend = FakeBackend(binding)
        backend.dispatchResult = observed(
            command, binding, ToolResult.Evidence.READBACK,
            listOf("queryRaw", "queryUniqueWritableData", "queryAggregate"),
            mapOf(
                "rawId" to 7L, "dataId" to 11L, "structuredName" to "연습",
                "aggregateId" to 11L, "othersUnchanged" to true,
            ),
        )
        val executor = PhoneCommsExecutors(backend)
        val prepared = executor.prepare(command)!!
        assertSame(command, prepared.command)
        assertEquals(binding, prepared.binding)
        val result = executor.dispatch(prepared)
        assertTrue(result is ToolResult.Verified)
        assertEquals(1, backend.dispatchCalls)
    }

    @Test
    fun foreignSnapshotAndChangedRecheckCannotDispatch() = runTest {
        val command = command("개인 캘린더의 예시 일정 값을 연습으로 변경해 줘")
        val binding = PhoneCommsBinding(eventId = 7, calendarId = 2, version = 6)
        val backend = FakeBackend(binding)
        val executor = PhoneCommsExecutors(backend)
        val foreign = PreparedCommsCommand(
            PhoneCommand(command.tool, command.args, "다른 대상", command.proposal), binding,
        )
        assertSame(ToolResult.Ambiguous, executor.dispatch(foreign))
        assertEquals(0, backend.dispatchCalls)

        val prepared = executor.prepare(command)!!
        backend.recheckResult = Resolved(binding.copy(version = 7))
        assertSame(ToolResult.Ambiguous, executor.dispatch(prepared))
        assertEquals(0, backend.dispatchCalls)
    }

    @Test
    fun currentRejectsBindingMismatchWithoutConsumingSnapshot() = runTest {
        val command = command("주소록의 예시 연락처 삭제해 줘")
        val binding = PhoneCommsBinding(rawContactId = 7)
        val backend = FakeBackend(binding)
        val executor = PhoneCommsExecutors(backend)
        val prepared = executor.prepare(command)!!
        assertTrue(executor.current(prepared))
        backend.recheckResult = Resolved(binding.copy(rawContactId = 8))
        assertFalse(executor.current(prepared))
        assertEquals(0, backend.dispatchCalls)
        backend.recheckResult = Resolved(binding)
        assertTrue(executor.current(prepared))
        assertFalse(executor.current(PreparedCommsCommand(command, binding)))
    }

    @Test
    fun wrongTargetOrMissingEvidenceIsNeverVerified() = runTest {
        val command = command("주소록의 예시 연락처 삭제해 줘")
        val binding = PhoneCommsBinding(rawContactId = 7)
        val backend = FakeBackend(binding)
        backend.dispatchResult = observed(
            command, binding.copy(rawContactId = 8), ToolResult.Evidence.READBACK,
            listOf("queryRaw", "queryAggregate"),
            mapOf("removedRawIds" to listOf(7L), "othersUnchanged" to true),
        )
        val executor = PhoneCommsExecutors(backend)
        val result = executor.execute(command)
        assertTrue(result is ToolResult.Unverified)
        assertEquals(ToolResult.Stage.VERIFY, (result as ToolResult.Unverified).stage)

        val second = FakeBackend(binding)
        second.dispatchResult = observed(
            command, binding, ToolResult.Evidence.READBACK, emptyList(), emptyMap(),
        )
        val secondResult = PhoneCommsExecutors(second).execute(command)
        assertTrue(secondResult is ToolResult.Unverified)
        assertEquals(1, second.dispatchCalls)
    }

    @Test
    fun smsSeparatesSentDeliveryFailureAndMissingReports() = runTest {
        assertEquals(ToolResult.Delivery.DELIVERED, smsResult(
            listOf("sent:1", "sent:2", "delivered:2", "delivered:1"),
        ).let { (it as ToolResult.Sent).delivery })
        assertEquals(ToolResult.Delivery.NO_REPORT, smsResult(
            listOf("sent:1", "sent:2"),
        ).let { (it as ToolResult.Sent).delivery })
        assertEquals(ToolResult.Delivery.FAILED, smsResult(
            listOf("sent:1", "sent:2", "delivery-failed:2"),
        ).let { (it as ToolResult.Sent).delivery })
        assertTrue(smsResult(listOf("sent:1")) is ToolResult.Unverified)
        assertTrue(smsResult(listOf("sent:1", "sent:1", "sent:2")) is ToolResult.Unverified)
        assertEquals(
            ToolResult.Delivery.DELIVERED,
            smsResult(listOf("sent:1", "delivered:1"), parts = 1).let { (it as ToolResult.Sent).delivery },
        )
    }

    @Test
    fun callRequiresMatchingConnectedCallback() = runTest {
        val command = command("번호 +12025550142로 일반 전화를 걸어 줘")
        val binding = PhoneCommsBinding(
            accountId = 2, number = "+12025550142",
            fields = mapOf("accountCapable" to true, "simActive" to true, "emergency" to false),
        )
        val value = mapOf(
            "number" to "+12025550142", "account" to 2L, "state" to "ACTIVE", "emergency" to false,
        )
        val connected = FakeBackend(binding)
        connected.dispatchResult = observed(
            command, binding, ToolResult.Evidence.CALLBACK,
            listOf("InCallService.onCallAdded", "connected"), value,
        )
        assertTrue(PhoneCommsExecutors(connected).execute(command) is ToolResult.Verified)

        val requested = FakeBackend(binding)
        requested.dispatchResult = observed(
            command, binding, ToolResult.Evidence.CALLBACK, listOf("requested"), value,
        )
        val result = PhoneCommsExecutors(requested).execute(command)
        assertTrue(result is ToolResult.Unverified)
        assertEquals(ToolResult.Stage.CONNECTION, (result as ToolResult.Unverified).stage)
    }

    @Test
    fun accountAndFunctionEvidenceRequireResolvedAuthority() = runTest {
        val accountCommand = command("이 앱이 관리하는 예시 계정 추가해 줘")
        val accountBinding = PhoneCommsBinding(
            accountName = "예시", accountType = "com.example.practice",
            fields = mapOf("authenticatorSignature" to true),
        )
        val account = FakeBackend(accountBinding)
        account.dispatchResult = observed(
            accountCommand, accountBinding, ToolResult.Evidence.READBACK,
            listOf("signatureMatch", "add:true", "getAccountsByType"),
            mapOf("added" to listOf("예시"), "othersUnchanged" to true),
        )
        assertTrue(PhoneCommsExecutors(account).execute(accountCommand) is ToolResult.Verified)

        val functionCommand = command("권한을 받은 연습 기록 함수 연습 항목으로 실행해 줘")
        val functionBinding = PhoneCommsBinding(
            functionPackage = "com.example.practice", functionId = "record",
            fields = mapOf("schema" to "record/v1", "authorized" to true),
        )
        val function = FakeBackend(functionBinding)
        function.dispatchResult = observed(
            functionCommand, functionBinding, ToolResult.Evidence.CALLBACK,
            listOf("authorized", "OutcomeReceiver.onResult"),
            mapOf("schema" to "record/v1", "recordId" to 7L, "title" to "연습"),
        )
        assertTrue(PhoneCommsExecutors(function).execute(functionCommand) is ToolResult.Verified)
    }

    @Test
    fun documentProviderAndHealthReadbacksAreOperationSpecific() = runTest {
        val documentCommand = command("접근을 허용한 폴더의 예시 문서 삭제해 줘")
        val documentBinding = PhoneCommsBinding(documentId = "docs/4/81")
        val document = FakeBackend(documentBinding)
        document.dispatchResult = observed(
            documentCommand, documentBinding, ToolResult.Evidence.READBACK,
            listOf("flags:DELETE", "listParent"),
            mapOf(
                "grantValid" to true, "removedUris" to listOf("docs/4/81"), "othersUnchanged" to true,
            ),
        )
        assertTrue(PhoneCommsExecutors(document).execute(documentCommand) is ToolResult.Verified)

        val providerCommand = command("허용된 자료 제공자의 예시 항목 값을 연습으로 변경해 줘")
        val providerBinding = PhoneCommsBinding(providerAuthority = "allowed", providerRowId = 7)
        val provider = FakeBackend(providerBinding)
        provider.dispatchResult = observed(
            providerCommand, providerBinding, ToolResult.Evidence.READBACK,
            listOf("grant:update", "queryUniqueRow"),
            mapOf("rowId" to 7L, "title" to "연습", "othersUnchanged" to true),
        )
        assertTrue(PhoneCommsExecutors(provider).execute(providerCommand) is ToolResult.Verified)

        val healthCommand = command("이 앱의 예시 체중 기록 2026년 12월 31일 한국 시각 오전 8시 값으로 65킬로그램을 기록해 줘")
        val at = ZonedDateTime.parse("2026-12-31T08:00:00+09:00")
        val healthBinding = PhoneCommsBinding(
            recordId = "sample7",
            fields = mapOf("clientRecordId" to "예시", "at" to at, "kg" to 65),
        )
        val health = FakeBackend(healthBinding)
        health.dispatchResult = observed(
            healthCommand, healthBinding, ToolResult.Evidence.READBACK,
            listOf("OutcomeReceiver.onResult", "queryWeight"),
            mapOf(
                "newMetadataId" to "weight:7", "metadataId" to "weight:7",
                "at" to at, "kg" to 65,
            ),
        )
        assertTrue(PhoneCommsExecutors(health).execute(healthCommand) is ToolResult.Verified)
    }

    @Test
    fun readAnswerRequiresTheResolvedNumber() = runTest {
        val command = command("번호 2025550142의 긴급 번호 여부 확인해 줘")
        val binding = PhoneCommsBinding(number = "2025550142")
        val backend = FakeBackend(binding)
        backend.dispatchResult = observed(
            command, binding, ToolResult.Evidence.READBACK, listOf("isEmergencyNumber"),
            mapOf("number" to "2025550142", "emergency" to false),
        )
        val result = PhoneCommsExecutors(backend).execute(command)
        assertTrue(result is ToolResult.Answer)
        assertEquals("false", (result as ToolResult.Answer).text)
    }

    @Test
    fun calendarReadbacksCheckInstantZoneAndReminderPolicy() = runTest {
        val eventCommand = command("개인 캘린더의 예시 일정 2030년 5월 3일 한국 시각 오전 9시부터 한 시간 동안 등록해 줘")
        val start = ZonedDateTime.parse("2030-05-03T09:00:00+09:00")
        val end = ZonedDateTime.parse("2030-05-03T10:00:00+09:00")
        val eventBinding = PhoneCommsBinding(calendarId = 2)
        val event = FakeBackend(eventBinding)
        event.dispatchResult = observed(
            eventCommand, eventBinding, ToolResult.Evidence.READBACK, listOf("queryEvent"),
            mapOf(
                "newId" to 7L, "calendarId" to 2L, "title" to "예시", "start" to start,
                "end" to end, "zone" to "Asia/Seoul", "allDay" to false,
            ),
        )
        assertTrue(PhoneCommsExecutors(event).execute(eventCommand) is ToolResult.Verified)

        val reminderCommand = command("예시 일정의 알림 15분 전으로 등록해 줘")
        val reminderBinding = PhoneCommsBinding(eventId = 7)
        val reminder = FakeBackend(reminderBinding)
        reminder.dispatchResult = observed(
            reminderCommand, reminderBinding, ToolResult.Evidence.READBACK,
            listOf("calendarPolicy:ALERT", "queryReminder"),
            mapOf("newId" to 8L, "eventId" to 7L, "minutes" to 15, "method" to "ALERT"),
        )
        assertTrue(PhoneCommsExecutors(reminder).execute(reminderCommand) is ToolResult.Verified)
    }

    private suspend fun smsResult(events: List<String>, parts: Int = 2): ToolResult {
        val command = command("1번 회선에서 예시 번호 +12025550142로 연습이라는 문자를 보내 줘")
        val binding = PhoneCommsBinding(
            subscriptionId = 1, number = "+12025550142", body = "연습",
            fields = mapOf("simActive" to true, "emergency" to false),
        )
        val backend = FakeBackend(binding)
        backend.dispatchResult = observed(
            command, binding, ToolResult.Evidence.CALLBACK, events,
            mapOf(
                "number" to "+12025550142", "subscriptionId" to 1, "text" to "연습",
                "partIntents" to (1..parts).map { "m7:$it" },
            ),
        )
        return PhoneCommsExecutors(backend).execute(command)
    }

    private fun command(text: String): PhoneCommand =
        requireNotNull(PhoneCommandParser.parse(text, now)) { text }

    private fun observed(
        command: PhoneCommand,
        binding: PhoneCommsBinding,
        source: ToolResult.Evidence,
        events: List<String>,
        value: Map<String, Any?>,
        answer: String? = null,
    ) = Observed(command.tool.id, binding, source, events, value, answer)

    private class FakeBackend(
        var binding: PhoneCommsBinding = PhoneCommsBinding(),
    ) : PhoneCommsBackend {
        var prepareResult: PhoneCommsResolution = Resolved(binding)
        var recheckResult: PhoneCommsResolution = Resolved(binding)
        var currentResult: Boolean? = null
        var currentCalls = 0
        var dispatchResult: PhoneCommsDispatchOutcome = PhoneCommsDispatchOutcome.Unavailable("fake unavailable")
        var prepareCalls = 0
        var recheckCalls = 0
        var dispatchCalls = 0

        override suspend fun prepare(command: PhoneCommand): PhoneCommsResolution {
            prepareCalls++
            return prepareResult
        }

        override suspend fun recheck(prepared: PreparedCommsCommand): PhoneCommsResolution {
            recheckCalls++
            return recheckResult
        }

        override fun current(prepared: PreparedCommsCommand): Boolean {
            currentCalls++
            return currentResult ?: ((recheckResult as? Resolved)?.binding == prepared.binding)
        }

        override suspend fun dispatch(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
            dispatchCalls++
            return dispatchResult
        }
    }
}

@org.junit.runner.RunWith(org.robolectric.RobolectricTestRunner::class)
@org.robolectric.annotation.Config(sdk = [30])
class PhoneCommsExecutorsSecurityTest {
    @org.junit.Test
    fun pre33ForgedBroadcastCannotForgeSmsReceipt() {
        val app = androidx.test.core.app.ApplicationProvider.getApplicationContext<android.app.Application>()
        val action = "io.github.yhzion.velody.tasks.test.SMS_RECEIPT"
        val received = java.util.concurrent.atomic.AtomicInteger(0)
        val receiver = object : android.content.BroadcastReceiver() {
            override fun onReceive(context: android.content.Context?, intent: android.content.Intent?) {
                received.incrementAndGet()
            }
        }
        val permission = "${app.packageName}.DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION"
        val shadow = org.robolectric.Shadows.shadowOf(app)
        shadow.grantPermissions(permission)
        registerSmsReceiptReceiver(app, receiver, android.content.IntentFilter(action))
        val wrapper = org.robolectric.Shadows.shadowOf(app).registeredReceivers.single {
            it.broadcastReceiver === receiver
        }
        org.junit.Assert.assertEquals(permission, wrapper.broadcastPermission)
        val forged = android.content.Intent(action)
            .putExtra("message", "m7")
            .putExtra("part", 1)
            .putExtra("kind", "sent")
        val main = org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
        try {
            val other = "example.unprivileged"
            org.robolectric.Shadows.shadowOf(app.packageManager).installPackage(android.content.pm.PackageInfo().apply {
                packageName = other
                applicationInfo = android.content.pm.ApplicationInfo().apply {
                    packageName = other
                    uid = android.os.Process.myUid() + 1
                }
            })
            val sender = app.createPackageContext(other, 0)
            assertEquals(other, sender.packageName)
            assertEquals(android.content.pm.PackageManager.PERMISSION_DENIED, app.packageManager.checkPermission(permission, other))
            sender.sendBroadcast(forged)
            main.idle()
            org.junit.Assert.assertEquals(0, received.get())
            org.junit.Assert.assertEquals(android.content.pm.PackageManager.PERMISSION_DENIED,
                app.checkSelfPermission(android.Manifest.permission.BROADCAST_SMS))
            android.app.PendingIntent.getBroadcast(app, 1, forged.setPackage(app.packageName),
                android.app.PendingIntent.FLAG_ONE_SHOT or android.app.PendingIntent.FLAG_IMMUTABLE).send()
            main.idle()
            org.junit.Assert.assertEquals(1, received.get())
        } finally {
            app.unregisterReceiver(receiver)
        }
    }
}
