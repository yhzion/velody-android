package io.github.yhzion.velody.tasks

import androidx.core.content.ContextCompat
import androidx.core.net.toUri
import android.annotation.SuppressLint
import android.Manifest
import android.accounts.AccountManager
import android.app.Activity
import android.app.PendingIntent
import android.app.appfunctions.AppFunctionException
import android.app.appfunctions.AppFunctionManager
import android.app.appfunctions.AppFunctionName
import android.app.appfunctions.ExecuteAppFunctionRequest
import android.app.appfunctions.ExecuteAppFunctionResponse
import android.app.appsearch.GenericDocument
import android.app.role.RoleManager
import android.content.BroadcastReceiver
import android.content.ContentProviderOperation
import android.content.ContentResolver
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.database.Cursor
import android.health.connect.HealthConnectManager
import android.health.connect.HealthPermissions
import android.health.connect.RecordIdFilter
import android.health.connect.InsertRecordsResponse
import android.health.connect.ReadRecordsRequestUsingIds
import android.health.connect.datatypes.DataOrigin
import android.health.connect.datatypes.Metadata
import android.health.connect.datatypes.WeightRecord
import android.health.connect.datatypes.units.Mass
import android.net.Uri
import android.os.Build
import android.os.CancellationSignal
import android.os.OutcomeReceiver
import android.provider.CalendarContract
import android.provider.ContactsContract
import android.provider.DocumentsContract
import android.provider.Telephony
import android.telephony.SmsManager
import android.telephony.SubscriptionManager
import android.telephony.TelephonyManager
import io.github.yhzion.velody.tasks.PhoneArgs as A
import io.github.yhzion.velody.tasks.PhoneCommsResolution.Resolved
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Collections
import java.util.UUID
import java.util.WeakHashMap
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.Executor
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.coroutines.resume

/**
 * The resolved, device-owned identity of one command. Selectors in [PhoneArgs] are never
 * copied into this object as identities. In particular, account types, provider authorities,
 * document IDs and function packages come from the live backend, not from request text.
 */
internal data class PhoneCommsBinding(
    val accountId: Long? = null,
    val accountName: String? = null,
    val accountType: String? = null,
    val subscriptionId: Int? = null,
    val simSlot: Int? = null,
    val number: String? = null,
    val body: String? = null,
    val calendarId: Long? = null,
    val eventId: Long? = null,
    val reminderId: Long? = null,
    val rawContactId: Long? = null,
    val documentId: String? = null,
    val providerAuthority: String? = null,
    val providerRowId: Long? = null,
    val recordId: String? = null,
    val functionPackage: String? = null,
    val functionId: String? = null,
    val version: Long = 0,
    val fields: Map<String, Any?> = emptyMap(),
)

/** The original command is retained by identity; it is never serialized or replaced. */
internal class PreparedCommsCommand internal constructor(
    val command: PhoneCommand,
    binding: PhoneCommsBinding,
) {
    val binding: PhoneCommsBinding = binding.copy(fields = freezeFields(binding.fields))
}

internal sealed interface PhoneCommsResolution {
    data class Resolved(val binding: PhoneCommsBinding) : PhoneCommsResolution
    data object Missing : PhoneCommsResolution
    data object Ambiguous : PhoneCommsResolution
    data class Unavailable(val reason: String) : PhoneCommsResolution
}

/**
 * Live Android boundary used by the executor. Implementations must use only the named public
 * APIs and preconfigured provider/function contracts. [recheck] must return the current binding;
 * [dispatch] must return observations from the actual call, never from a setter's return value.
 * There is deliberately no default/no-op implementation: missing Android support is unavailable.
 */
internal interface PhoneCommsBackend {
    suspend fun prepare(command: PhoneCommand): PhoneCommsResolution
    suspend fun recheck(prepared: PreparedCommsCommand): PhoneCommsResolution
    /** Non-suspending grant/snapshot check for approval; dispatch still performs the full live recheck. */
    fun current(prepared: PreparedCommsCommand): Boolean
    suspend fun dispatch(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome
}

internal sealed interface PhoneCommsDispatchOutcome {
    /** [binding] is the pre-dispatch binding, while [value] contains the observed result. */
    data class Observed(
        val operation: String,
        val binding: PhoneCommsBinding,
        val source: ToolResult.Evidence,
        val events: List<String>,
        val value: Map<String, Any?>,
        val answer: String? = null,
    ) : PhoneCommsDispatchOutcome

    data class Failed(val stage: ToolResult.Stage) : PhoneCommsDispatchOutcome
    data object Ambiguous : PhoneCommsDispatchOutcome
    data class Unavailable(val reason: String) : PhoneCommsDispatchOutcome
}

/**
 * Low-level communication executors. W callers must obtain PhoneApproval before calling
 * [dispatch]; [execute] is only a convenience for an already approved caller and still goes
 * through prepare, recheck and dispatch. A prepared command is single-use.
 */
internal class PhoneCommsExecutors(
    private val backend: PhoneCommsBackend,
) : PhoneToolExecutor {
    val supportedIds: Set<String> = Collections.unmodifiableSet(
        PhoneToolCatalog.all.asSequence()
            .filter { tool -> tool.mode != PhoneTool.Mode.X && COMMUNICATION_PREFIXES.any { tool.id.startsWith(it) } }
            .map { it.id }
            .toCollection(LinkedHashSet())
    )

    // Weak identity keys prevent an abandoned approval from retaining its private command.
    private val issued = Collections.synchronizedMap(WeakHashMap<PreparedCommsCommand, Boolean>())

    suspend fun prepare(command: PhoneCommand): PreparedCommsCommand? {
        val resolution = resolve(command)
        val binding = (resolution as? PhoneCommsResolution.Resolved)?.binding ?: return null
        return PreparedCommsCommand(command, binding).also { issued[it] = true }
    }

    /** True only for a live, unconsumed snapshot whose synchronous grant/binding checks pass. */
    fun current(prepared: PreparedCommsCommand): Boolean =
        issued[prepared] == true && prepared.command.tool.id in supportedIds && backend.current(prepared)

    suspend fun dispatch(prepared: PreparedCommsCommand): ToolResult {
        // A foreign or already consumed snapshot cannot be dispatched, even by this object.
        if (issued.remove(prepared) != true || prepared.command.tool.id !in supportedIds) {
            return ToolResult.Ambiguous
        }
        return when (val recheck = backend.recheck(prepared)) {
            is PhoneCommsResolution.Resolved -> {
                if (recheck.binding != prepared.binding) return ToolResult.Ambiguous
                when (val outcome = backend.dispatch(prepared)) {
                    is PhoneCommsDispatchOutcome.Observed -> verify(prepared, outcome)
                    is PhoneCommsDispatchOutcome.Failed -> ToolResult.Failed(outcome.stage)
                    PhoneCommsDispatchOutcome.Ambiguous -> ToolResult.Ambiguous
                    is PhoneCommsDispatchOutcome.Unavailable -> ToolResult.Unavailable(outcome.reason)
                }
            }
            PhoneCommsResolution.Missing -> ToolResult.Unverified(ToolResult.Stage.VERIFY)
            PhoneCommsResolution.Ambiguous -> ToolResult.Ambiguous
            is PhoneCommsResolution.Unavailable -> ToolResult.Unavailable(recheck.reason)
        }
    }

    override suspend fun execute(command: PhoneCommand): ToolResult {
        if (command.tool.id !in supportedIds) {
            return ToolResult.Unavailable("Unsupported phone operation")
        }
        return when (val resolution = resolve(command)) {
            is PhoneCommsResolution.Resolved -> {
                val prepared = PreparedCommsCommand(command, resolution.binding).also { issued[it] = true }
                dispatch(prepared)
            }
            PhoneCommsResolution.Missing -> ToolResult.Unavailable("Target not found")
            PhoneCommsResolution.Ambiguous -> ToolResult.Ambiguous
            is PhoneCommsResolution.Unavailable -> ToolResult.Unavailable(resolution.reason)
        }
    }

    private suspend fun resolve(command: PhoneCommand): PhoneCommsResolution {
        if (command.tool.id !in supportedIds || command.tool.mode == PhoneTool.Mode.X) {
            return PhoneCommsResolution.Unavailable("Unsupported phone operation")
        }
        return backend.prepare(command)
    }

    private fun verify(
        prepared: PreparedCommsCommand,
        observed: PhoneCommsDispatchOutcome.Observed,
    ): ToolResult {
        val command = prepared.command
        val id = command.tool.id
        // Evidence for another command or target is never reusable, even if its values match.
        if (observed.operation != id || observed.binding != prepared.binding) {
            return ToolResult.Unverified(ToolResult.Stage.VERIFY)
        }
        if (command.tool.mode == PhoneTool.Mode.R) return verifyRead(prepared, observed)
        if (id == "sms.send") return verifySms(prepared, observed)
        if (id == "call.placeCall") return verifyCall(prepared, observed)
        val events = WRITE_EVENTS[id] ?: return ToolResult.Unverified(ToolResult.Stage.VERIFY)
        if (observed.source != WRITE_SOURCE[id] || observed.events != events ||
            !validWriteValue(prepared, observed.value)
        ) return ToolResult.Unverified(ToolResult.Stage.VERIFY)
        return ToolResult.Verified(observed.source)
    }

    private fun verifyRead(
        prepared: PreparedCommsCommand,
        observed: PhoneCommsDispatchOutcome.Observed,
    ): ToolResult {
        val id = prepared.command.tool.id
        val expectedSource = if (id == "function.metadata") {
            ToolResult.Evidence.CALLBACK
        } else {
            ToolResult.Evidence.READBACK
        }
        val eventsValid = if (id == "role.held") validRoleEvents(observed.value, observed.events)
        else observed.events == READ_EVENTS[id]
        if (observed.source != expectedSource || !eventsValid || !validReadValue(prepared, observed.value)) {
            return ToolResult.Unverified(ToolResult.Stage.READ)
        }
        val answer = observed.answer ?: when (id) {
            "emergency.check" -> observed.value["emergency"]?.toString()
            "smsInbox.read" -> observed.value["body"] as? String
            "phone.sim" -> observed.value["state"] as? String
            "phone.number" -> observed.value["number"] as? String
            "function.metadata" -> observed.value["enabled"]?.toString()
            "role.held" -> when (observed.value["available"] as? Boolean) {
                false -> "unavailable"
                true -> observed.value["held"]?.toString()
                else -> null
            }
            else -> null
        } ?: return ToolResult.Unverified(ToolResult.Stage.READ)
        return ToolResult.Answer(answer)
    }

    private fun verifyCall(
        prepared: PreparedCommsCommand,
        observed: PhoneCommsDispatchOutcome.Observed,
    ): ToolResult {
        val args = prepared.command.args as? A.Number ?: return ToolResult.Unverified(ToolResult.Stage.VERIFY)
        val binding = prepared.binding
        val value = observed.value
        if (observed.source != ToolResult.Evidence.CALLBACK || binding.number != args.number ||
            binding.accountId == null || binding.fields["accountCapable"] != true ||
            binding.fields["simActive"] != true || binding.fields["emergency"] != false ||
            value["number"] != args.number || longValue(value["account"]) != binding.accountId ||
            value["emergency"] != false
        ) return ToolResult.Unverified(ToolResult.Stage.VERIFY)
        return when {
            observed.events == listOf("InCallService.onCallAdded", "connected") &&
                value["state"] == "ACTIVE" -> ToolResult.Verified(ToolResult.Evidence.CALLBACK)
            observed.events == listOf("failed") || observed.events == listOf("InCallService.onCallAdded", "failed") ->
                ToolResult.Failed(ToolResult.Stage.CONNECTION)
            else -> ToolResult.Unverified(ToolResult.Stage.CONNECTION)
        }
    }

    private fun verifySms(
        prepared: PreparedCommsCommand,
        observed: PhoneCommsDispatchOutcome.Observed,
    ): ToolResult {
        val args = prepared.command.args as? A.Sms ?: return ToolResult.Unverified(ToolResult.Stage.VERIFY)
        val binding = prepared.binding
        val value = observed.value
        val partCount = partCount(value["partIntents"])
            ?: return ToolResult.Unverified(ToolResult.Stage.VERIFY)
        if (observed.source != ToolResult.Evidence.CALLBACK ||
            binding.subscriptionId != args.subscriptionId || binding.number != args.number ||
            binding.body != args.text || binding.fields["simActive"] != true ||
            binding.fields["emergency"] != false || value["number"] != args.number ||
            intValue(value["subscriptionId"]) != args.subscriptionId || value["text"] != args.text
        ) return ToolResult.Unverified(ToolResult.Stage.VERIFY)
        val expectedParts = (1..partCount).toSet()

        val receipts = SmsReceipts.parse(observed.events)
        if (receipts.duplicates) return ToolResult.Unverified(ToolResult.Stage.SEND)
        val sendFailed = receipts.sendFailed.isNotEmpty()
        val sent = receipts.sent == expectedParts && !sendFailed
        if (sendFailed) return ToolResult.Failed(ToolResult.Stage.SEND)
        if (!sent) return ToolResult.Unverified(ToolResult.Stage.SEND)
        val delivery = when {
            receipts.deliveryFailed.isNotEmpty() -> ToolResult.Delivery.FAILED
            receipts.unsupported -> ToolResult.Delivery.UNSUPPORTED
            receipts.delivered == expectedParts -> ToolResult.Delivery.DELIVERED
            else -> ToolResult.Delivery.NO_REPORT
        }
        // A sent report is retained separately; it never implies delivery.
        return ToolResult.Sent(delivery)
    }

    private fun validReadValue(prepared: PreparedCommsCommand, value: Map<String, Any?>): Boolean {
        val command = prepared.command
        val binding = prepared.binding
        return when (command.tool.id) {
            "contact.read" -> {
                val args = command.args as? A.Contact ?: return false
                longValue(value["rawContactId"]) == binding.rawContactId &&
                    binding.rawContactId != null && value["structuredName"] == args.displayName &&
                    longValue(value["aggregateId"]) != null
            }
            "event.read" -> {
                val args = command.args as? A.Event ?: return false
                longValue(value["eventId"]) == binding.eventId && binding.eventId != null &&
                    longValue(value["calendarId"]) == binding.calendarId && value["title"] == args.title &&
                    sameInstant(value["start"], binding.fields["start"]) &&
                    sameInstant(value["end"], binding.fields["end"]) &&
                    value["zone"] == binding.fields["zone"] && value["allDay"] is Boolean
            }
            "reminder.read" -> {
                longValue(value["eventId"]) == binding.eventId && binding.eventId != null &&
                    longValue(value["reminderId"]) == binding.reminderId && binding.reminderId != null &&
                    value["method"] == "ALERT" && intValue(value["minutes"]) != null
            }
            "document.read" -> {
                val args = command.args as? A.Document ?: return false
                !binding.documentId.isNullOrBlank() && value["documentId"] == binding.documentId &&
                    value["name"] == args.name
            }
            "provider.read" -> {
                val args = command.args as? A.Item ?: return false
                binding.providerRowId != null && !binding.providerAuthority.isNullOrBlank() &&
                    longValue(value["rowId"]) == binding.providerRowId &&
                    value["authority"] == binding.providerAuthority && value["title"] == args.title
            }
            "health.read" -> {
                binding.recordId != null && matchesClientRecord(binding, (command.args as? A.WeightRecord)?.name) &&
                    value["metadataId"] == binding.recordId && instantValue(value["at"]) != null &&
                    intValue(value["kg"]) != null &&
                    binding.fields["at"]?.let { sameInstant(value["at"], it) } != false &&
                    binding.fields["kg"]?.let { intValue(value["kg"]) == intValue(it) } != false
            }
            "emergency.check" -> {
                val args = command.args as? A.Number ?: return false
                binding.number == args.number && value["number"] == args.number && value["emergency"] is Boolean
            }
            "smsInbox.read" -> {
                (command.args as? A.LatestSms)?.limit == 1 && intValue(value["rowCount"]) == 1 &&
                    value["body"] is String && value["address"] is String && value["date"] != null
            }
            "phone.sim" -> {
                val args = command.args as? A.Sim ?: return false
                binding.simSlot == args.slot && intValue(value["slot"]) == args.slot && value["state"] is String
            }
            "phone.subscription" -> value["subscriptions"] is List<*>
            "phone.number" -> {
                val args = command.args as? A.Line ?: return false
                binding.subscriptionId == args.subscriptionId && intValue(value["subscriptionId"]) == args.subscriptionId &&
                    (value["number"] as? String)?.isNotBlank() == true
            }
            "instances.read" -> {
                val args = command.args as? A.CalendarRange ?: return false
                sameInstant(binding.fields["start"], args.start) && sameInstant(binding.fields["end"], args.end) &&
                    sameInstant(value["start"], args.start) && sameInstant(value["end"], args.end) &&
                    value["instances"] is List<*>
            }
            "function.metadata" -> {
                val args = command.args as? A.FunctionMetadata ?: return false
                binding.functionId == args.functionId && !binding.functionPackage.isNullOrBlank() &&
                    value["functionId"] == args.functionId &&
                    value["package"] == binding.functionPackage && value["enabled"] is Boolean
            }
            "account.visible" -> value["accounts"] is List<*>
            "role.held" -> {
                val args = command.args as? A.Dialer ?: return false
                value["role"] == args.role && value["available"] is Boolean &&
                    (value["available"] != true || value["held"] is Boolean)
            }
            else -> false
        }
    }

    private fun validRoleEvents(value: Map<String, Any?>, events: List<String>): Boolean = when (value["available"] as? Boolean) {
        false -> events == listOf("isRoleAvailable")
        true -> events == listOf("isRoleAvailable", "isRoleHeld") && value["held"] is Boolean
        else -> false
    }

    private fun validWriteValue(prepared: PreparedCommsCommand, value: Map<String, Any?>): Boolean {
        val command = prepared.command
        val binding = prepared.binding
        return when (command.tool.id) {
            "contact.create" -> {
                val args = command.args as? A.Contact ?: return false
                positiveLong(value["newRawId"]) && positiveLong(value["linkedDataId"]) &&
                    value["structuredName"] == args.displayName && positiveLong(value["aggregateId"])
            }
            "contact.edit" -> {
                val args = command.args as? A.RenameContact ?: return false
                binding.rawContactId != null && longValue(value["rawId"]) == binding.rawContactId &&
                    positiveLong(value["dataId"]) && value["structuredName"] == args.newDisplayName &&
                    longValue(binding.fields["aggregateId"]) != null &&
                    longValue(value["aggregateId"]) == longValue(binding.fields["aggregateId"]) &&
                    value["othersUnchanged"] == true
            }
            "contact.delete" -> {
                binding.rawContactId != null && longIds(value["removedRawIds"], binding.rawContactId) &&
                    value["othersUnchanged"] == true
            }
            "event.create" -> {
                val args = command.args as? A.CreateEvent ?: return false
                positiveLong(value["newId"]) &&
                    longValue(value["calendarId"]) == binding.calendarId && binding.calendarId != null &&
                    value["title"] == args.title && sameInstant(value["start"], args.start) &&
                    sameInstant(value["end"], args.end) && value["zone"] == args.start.zone.id &&
                    args.start.zone == args.end.zone && args.end.isAfter(args.start) && value["allDay"] == false
            }
            "event.edit" -> {
                val args = command.args as? A.RenameEvent ?: return false
                binding.eventId != null && longValue(value["id"]) == binding.eventId &&
                    value["title"] == args.newTitle && sameInstant(value["start"], binding.fields["start"]) &&
                    sameInstant(value["end"], binding.fields["end"]) &&
                    binding.fields["zone"] is String && value["zone"] == binding.fields["zone"] &&
                    binding.fields["allDay"] is Boolean && value["allDay"] == binding.fields["allDay"] &&
                    value["othersUnchanged"] == true
            }
            "event.delete" -> {
                binding.eventId != null && longIds(value["tombstones"], binding.eventId) &&
                    value["othersUnchanged"] == true
            }
            "reminder.create" -> {
                val args = command.args as? A.ReminderTime ?: return false
                positiveLong(value["newId"]) &&
                    longValue(value["eventId"]) == binding.eventId && binding.eventId != null &&
                    intValue(value["minutes"]) == args.minutes && value["method"] == "ALERT"
            }
            "reminder.edit" -> {
                val args = command.args as? A.ReminderTime ?: return false
                binding.reminderId != null && binding.eventId != null &&
                    longValue(value["id"]) == binding.reminderId &&
                    longValue(value["eventId"]) == binding.eventId &&
                    intValue(value["minutes"]) == args.minutes && value["method"] == "ALERT" &&
                    value["othersUnchanged"] == true
            }
            "reminder.delete" -> {
                binding.reminderId != null && binding.eventId != null &&
                    longValue(value["eventId"]) == binding.eventId &&
                    longIds(value["removedIds"], binding.reminderId) && value["othersUnchanged"] == true
            }
            "document.create" -> {
                val args = command.args as? A.CreateDocument ?: return false
                !binding.documentId.isNullOrBlank() && !value["newUri"].let { it as? String }.isNullOrBlank() &&
                    value["newUri"] == value["listedUri"] && value["name"] == args.name &&
                    value["mime"] == args.mime && intValue(value["bytes"]) == 0
            }
            "document.edit" -> {
                val args = command.args as? A.RenameDocument ?: return false
                !binding.documentId.isNullOrBlank() && value["oldUri"] == binding.documentId &&
                    !value["returnedUri"].let { it as? String }.isNullOrBlank() &&
                    value["returnedUri"] == value["listedUri"] && value["name"] == args.newName &&
                    value["contentUnchanged"] == true
            }
            "document.delete" -> {
                !binding.documentId.isNullOrBlank() && value["grantValid"] == true &&
                    stringList(value["removedUris"]) == listOf(binding.documentId) &&
                    value["othersUnchanged"] == true
            }
            "provider.create" -> {
                val args = command.args as? A.Item ?: return false
                positiveLong(value["newId"]) &&
                    value["title"] == args.title && !binding.providerAuthority.isNullOrBlank() &&
                    value["authority"] == binding.providerAuthority
            }
            "provider.edit" -> {
                val args = command.args as? A.RenameItem ?: return false
                binding.providerRowId != null && !binding.providerAuthority.isNullOrBlank() &&
                    longValue(value["rowId"]) == binding.providerRowId &&
                    value["title"] == args.newTitle && value["othersUnchanged"] == true
            }
            "provider.delete" -> {
                binding.providerRowId != null && !binding.providerAuthority.isNullOrBlank() &&
                    longIds(value["removedIds"], binding.providerRowId) &&
                    value["grantValid"] == true && value["othersUnchanged"] == true
            }
            "health.create" -> {
                val args = command.args as? A.CreateWeight ?: return false
                val metadataId = value["metadataId"] as? String
                matchesClientRecord(binding, args.name) && !metadataId.isNullOrBlank() &&
                    value["newMetadataId"] == metadataId && sameInstant(value["at"], args.at) &&
                    intValue(value["kg"]) == args.kg
            }
            "health.edit" -> {
                val args = command.args as? A.Weight ?: return false
                !binding.recordId.isNullOrBlank() && matchesClientRecord(binding, args.name) &&
                    value["metadataId"] == binding.recordId && sameInstant(value["at"], binding.fields["at"]) &&
                    intValue(value["kg"]) == args.kg && value["othersUnchanged"] == true
            }
            "health.delete" -> {
                val args = command.args as? A.WeightRecord ?: return false
                !binding.recordId.isNullOrBlank() && matchesClientRecord(binding, args.name) &&
                    value["removedMetadataIds"] is List<*> &&
                    (value["removedMetadataIds"] as List<*>).size == 1 &&
                    (value["removedMetadataIds"] as List<*>)[0] == binding.recordId &&
                    value["othersUnchanged"] == true
            }
            "function.execute" -> {
                val args = command.args as? A.RecordFunction ?: return false
                !binding.functionPackage.isNullOrBlank() && binding.functionId == args.functionId &&
                    binding.fields["authorized"] == true && binding.fields["schema"] == "record/v1" &&
                    value["schema"] == "record/v1" && positiveLong(value["recordId"]) &&
                    value["title"] == args.title
            }
            "account.add" -> {
                val args = command.args as? A.Account ?: return false
                binding.accountName == args.name && !binding.accountType.isNullOrBlank() &&
                    binding.fields["authenticatorSignature"] == true &&
                    stringList(value["added"]) == listOf(args.name) && value["othersUnchanged"] == true
            }
            "account.change" -> {
                val args = command.args as? A.RenameAccount ?: return false
                binding.accountName == args.name && !binding.accountType.isNullOrBlank() &&
                    binding.fields["authenticatorSignature"] == true &&
                    stringList(value["removed"]) == listOf(args.name) &&
                    stringList(value["added"]) == listOf(args.newName) && value["othersUnchanged"] == true
            }
            "account.remove" -> {
                val args = command.args as? A.Account ?: return false
                binding.accountName == args.name && !binding.accountType.isNullOrBlank() &&
                    binding.fields["authenticatorSignature"] == true &&
                    stringList(value["removed"]) == listOf(args.name) && value["othersUnchanged"] == true
            }
            else -> false
        }
    }

    private fun partCount(value: Any?): Int? {
        val parts = value as? List<*> ?: return null
        if (parts.isEmpty() || parts.size > 8 || parts.any { it !is String || it.isBlank() }) return null
        val strings = parts.map { it as String }
        val suffixes = strings.map { it.substringAfterLast(':', "") }
        val owners = strings.map { it.substringBeforeLast(':', "") }
        val expected = (1..strings.size).map { it.toString() }.toSet()
        return if (strings.distinct().size == strings.size && owners.distinct().size == 1 &&
            owners[0].isNotBlank() && suffixes.toSet() == expected
        ) strings.size else null
    }

    private fun sameInstant(value: Any?, expected: Any?): Boolean {
        val actual = instantValue(value) ?: return false
        val wanted = instantValue(expected) ?: return false
        return actual == wanted
    }

    private fun instantValue(value: Any?): Instant? = when (value) {
        is Instant -> value
        is ZonedDateTime -> value.toInstant()
        is Long -> Instant.ofEpochMilli(value)
        is Int -> Instant.ofEpochMilli(value.toLong())
        is String -> try {
            ZonedDateTime.parse(value).toInstant()
        } catch (_: RuntimeException) {
            try { Instant.parse(value) } catch (_: RuntimeException) { null }
        }
        else -> null
    }

    private fun longValue(value: Any?): Long? = when (value) {
        is Long -> value
        is Int -> value.toLong()
        else -> null
    }

    private fun intValue(value: Any?): Int? = when (value) {
        is Int -> value
        is Long -> value.takeIf { it in Int.MIN_VALUE..Int.MAX_VALUE }?.toInt()
        else -> null
    }

    private fun positiveLong(value: Any?): Boolean = longValue(value)?.let { it > 0 } == true

    private fun matchesClientRecord(binding: PhoneCommsBinding, name: String?): Boolean =
        name != null && (binding.fields["clientRecordId"] == name || binding.recordId == name)

    private fun longIds(value: Any?, expected: Long): Boolean {
        val ids = value as? List<*> ?: return false
        return ids.size == 1 && longValue(ids[0]) == expected
    }

    private fun stringList(value: Any?): List<String>? {
        val list = value as? List<*> ?: return null
        if (list.any { it !is String }) return null
        @Suppress("UNCHECKED_CAST")
        return list as List<String>
    }

    private data class SmsReceipts(
        val sent: Set<Int>,
        val sendFailed: Set<Int>,
        val delivered: Set<Int>,
        val deliveryFailed: Set<Int>,
        val unsupported: Boolean,
        val duplicates: Boolean,
    ) {
        companion object {
            fun parse(events: List<String>): SmsReceipts {
                val sent = mutableSetOf<Int>()
                val sendFailed = mutableSetOf<Int>()
                val delivered = mutableSetOf<Int>()
                val deliveryFailed = mutableSetOf<Int>()
                var unsupported = false
                var duplicates = false
                val seen = mutableSetOf<String>()
                val receipt = Regex("^(sent|failed|delivered|delivery-failed):([1-8])$")
                for (event in events) {
                    if (!seen.add(event)) {
                        duplicates = true
                        continue
                    }
                    val match = receipt.matchEntire(event)
                    if (match == null) {
                        if (event == "unsupported") unsupported = true
                        // Foreign/malformed callbacks are observations about another message,
                        // not evidence for this one; they never fill a missing local receipt.
                        continue
                    }
                    val part = match.groupValues[2].toInt()
                    when (match.groupValues[1]) {
                        "sent" -> sent += part
                        "failed" -> sendFailed += part
                        "delivered" -> delivered += part
                        "delivery-failed" -> deliveryFailed += part
                    }
                }
                return SmsReceipts(sent, sendFailed, delivered, deliveryFailed, unsupported, duplicates)
            }
        }
    }

    companion object {
        private val COMMUNICATION_PREFIXES = listOf(
            "call", "sms", "smsInbox", "contact", "event", "reminder", "document", "provider",
            "health", "account", "role", "emergency", "phone", "function", "instances",
        )

        private val READ_EVENTS = mapOf(
            "contact.read" to listOf("queryRaw", "queryData", "queryAggregate"),
            "event.read" to listOf("queryEvent"),
            "reminder.read" to listOf("queryReminder"),
            "document.read" to listOf("openInputStream", "listParent"),
            "provider.read" to listOf("queryRow"),
            "health.read" to listOf("OutcomeReceiver.onResult", "queryWeight"),
            "emergency.check" to listOf("isEmergencyNumber"),
            "smsInbox.read" to listOf("query"),
            "phone.sim" to listOf("getSimState"),
            "phone.subscription" to listOf("getActiveSubscriptionInfoList"),
            "phone.number" to listOf("getPhoneNumber"),
            "instances.read" to listOf("query"),
            "function.metadata" to listOf("isAppFunctionEnabled"),
            "account.visible" to listOf("getAccounts"),
        )

        private val WRITE_EVENTS = mapOf(
            "contact.create" to listOf("batchInsert", "queryRaw", "queryData", "queryAggregate"),
            "contact.edit" to listOf("queryRaw", "queryUniqueWritableData", "queryAggregate"),
            "contact.delete" to listOf("queryRaw", "queryAggregate"),
            "event.create" to listOf("queryEvent"),
            "event.edit" to listOf("queryUniqueEvent"),
            "event.delete" to listOf("queryIncludingTombstones"),
            "reminder.create" to listOf("calendarPolicy:ALERT", "queryReminder"),
            "reminder.edit" to listOf("calendarPolicy:ALERT", "queryUniqueReminder"),
            "reminder.delete" to listOf("queryEventReminders"),
            "document.create" to listOf("flags:CREATE", "listParent", "openReturnedUri"),
            "document.edit" to listOf("flags:RENAME", "listParent"),
            "document.delete" to listOf("flags:DELETE", "listParent"),
            "provider.create" to listOf("grant:insert", "queryRow"),
            "provider.edit" to listOf("grant:update", "queryUniqueRow"),
            "provider.delete" to listOf("grant:delete", "queryRows"),
            "health.create" to listOf("OutcomeReceiver.onResult", "queryWeight"),
            "health.edit" to listOf("OutcomeReceiver.onResult", "queryUniqueWeight"),
            "health.delete" to listOf("OutcomeReceiver.onResult", "queryWeights"),
            "function.execute" to listOf("authorized", "OutcomeReceiver.onResult"),
            "account.add" to listOf("signatureMatch", "add:true", "getAccountsByType"),
            "account.change" to listOf("signatureMatch", "renameFuture:success", "getAccountsByType"),
            "account.remove" to listOf("signatureMatch", "remove:true", "getAccountsByType"),
        )

        private val WRITE_SOURCE = WRITE_EVENTS.keys.associateWith { id ->
            if (id == "function.execute") ToolResult.Evidence.CALLBACK else ToolResult.Evidence.READBACK
        }
    }
}

/** Real public-Android implementation. permissionReason guards every SDK- and permission-gated call. */
@SuppressLint("NewApi", "InlinedApi", "MissingPermission")
internal class AndroidPhoneCommsBackend(
    private val context: Context,
) : PhoneCommsBackend {
    private val resolver: ContentResolver = context.contentResolver

    override suspend fun prepare(command: PhoneCommand): PhoneCommsResolution {
        unavailableReason(command.tool.id)?.let { return PhoneCommsResolution.Unavailable(it) }
        permissionReason(command.tool.id)?.let { return PhoneCommsResolution.Unavailable(it) }
        return when (command.tool.id) {
            "emergency.check" -> Resolved(PhoneCommsBinding(number = (command.args as A.Number).number))
            "account.visible" -> resolveAccounts()
            "role.held" -> resolveRole(command.args as A.Dialer)
            "function.metadata" -> Resolved(
                PhoneCommsBinding(
                    functionPackage = context.packageName,
                    functionId = (command.args as A.FunctionMetadata).functionId,
                    fields = mapOf("declared" to true),
                )
            )
            "function.execute" -> resolveFunctionExecute(command.args as A.RecordFunction)
            "instances.read" -> {
                val args = command.args as A.CalendarRange
                Resolved(PhoneCommsBinding(fields = mapOf("start" to args.start, "end" to args.end)))
            }
            "smsInbox.read" -> resolveSmsInbox()
            "phone.sim" -> resolveSim(command.args as A.Sim)
            "phone.subscription" -> resolveSubscriptions()
            "phone.number" -> resolvePhoneNumber(command.args as A.Line)
            "document.read", "document.create", "document.edit", "document.delete" -> resolveDocument(command)
            "contact.read", "contact.create", "contact.edit", "contact.delete" -> resolveContact(command)
            "event.read", "event.create", "event.edit", "event.delete" -> resolveEvent(command)
            "reminder.read", "reminder.create", "reminder.edit", "reminder.delete" -> resolveReminder(command)
            "health.read", "health.create", "health.edit", "health.delete" -> resolveHealth(command)
            "sms.send" -> resolveSms(command.args as A.Sms)
            else -> PhoneCommsResolution.Unavailable("Unsupported communication operation")
        }
    }

    override suspend fun recheck(prepared: PreparedCommsCommand): PhoneCommsResolution =
        prepare(prepared.command)

    override fun current(prepared: PreparedCommsCommand): Boolean {
        val command = prepared.command
        val id = command.tool.id
        if (unavailableReason(id) != null || permissionReason(id) != null) return false
        fun matches(resolution: PhoneCommsResolution): Boolean =
            (resolution as? Resolved)?.binding == prepared.binding
        return when (id) {
            "emergency.check" -> prepared.binding.number == (command.args as A.Number).number
            "account.visible" -> matches(resolveAccounts())
            "role.held" -> matches(resolveRole(command.args as A.Dialer))
            "function.metadata" -> prepared.binding.functionPackage == context.packageName &&
                prepared.binding.functionId == (command.args as A.FunctionMetadata).functionId &&
                prepared.binding.fields["declared"] == true
            "function.execute" -> prepared.binding.functionPackage == context.packageName &&
                prepared.binding.functionId == (command.args as A.RecordFunction).functionId &&
                prepared.binding.fields["authorized"] == true && prepared.binding.fields["schema"] == "record/v1"
            "instances.read" -> {
                val args = command.args as A.CalendarRange
                prepared.binding.fields["start"] == args.start && prepared.binding.fields["end"] == args.end
            }
            "smsInbox.read" -> matches(resolveSmsInbox())
            "phone.sim" -> matches(resolveSim(command.args as A.Sim))
            "phone.subscription" -> matches(resolveSubscriptions())
            "phone.number" -> matches(resolvePhoneNumber(command.args as A.Line))
            "document.read", "document.create", "document.edit", "document.delete" -> matches(resolveDocument(command))
            "contact.read", "contact.create", "contact.edit", "contact.delete" -> matches(resolveContact(command))
            "event.read", "event.create", "event.edit", "event.delete" -> matches(resolveEvent(command))
            "reminder.read", "reminder.create", "reminder.edit", "reminder.delete" -> matches(resolveReminder(command))
            "health.read", "health.delete" -> prepared.binding.recordId != null &&
                prepared.binding.fields["clientRecordId"] == (command.args as A.WeightRecord).name
            "health.create" -> prepared.binding.fields["clientRecordId"] == (command.args as A.CreateWeight).name
            "health.edit" -> {
                val args = command.args as A.Weight
                prepared.binding.recordId != null && prepared.binding.fields["clientRecordId"] == args.name &&
                    prepared.binding.fields["newKg"] == args.kg
            }
            "sms.send" -> matches(smsBinding(command.args as A.Sms))
            else -> false
        }
    }

    override suspend fun dispatch(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val id = prepared.command.tool.id
        unavailableReason(id)?.let { return PhoneCommsDispatchOutcome.Unavailable(it) }
        permissionReason(id)?.let { return PhoneCommsDispatchOutcome.Unavailable(it) }
        return when (id) {
            "emergency.check" -> dispatchEmergency(prepared)
            "account.visible" -> dispatchAccounts(prepared)
            "role.held" -> dispatchRole(prepared)
            "function.metadata" -> dispatchFunctionMetadata(prepared)
            "function.execute" -> dispatchFunctionExecute(prepared)
            "instances.read" -> dispatchInstances(prepared)
            "smsInbox.read" -> dispatchSmsInbox(prepared)
            "phone.sim" -> dispatchSim(prepared)
            "phone.subscription" -> dispatchSubscriptions(prepared)
            "phone.number" -> dispatchPhoneNumber(prepared)
            "document.read", "document.create", "document.edit", "document.delete" -> dispatchDocument(prepared)
            "contact.read", "contact.create", "contact.edit", "contact.delete" -> dispatchContact(prepared)
            "event.read", "event.create", "event.edit", "event.delete" -> dispatchEvent(prepared)
            "reminder.read", "reminder.create", "reminder.edit", "reminder.delete" -> dispatchReminder(prepared)
            "health.read", "health.create", "health.edit", "health.delete" -> dispatchHealth(prepared)
            "sms.send" -> dispatchSms(prepared)
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported communication operation")
        }
    }

    private fun unavailableReason(id: String): String? = when {
        id.startsWith("provider.") -> "No preconfigured provider contract is bound to this command"
        id == "account.add" || id == "account.change" || id == "account.remove" ->
            "Account mutation requires an installed own authenticator signature"
        id == "call.placeCall" && !hasPermission(Manifest.permission.CALL_PHONE) ->
            "CALL_PHONE is not granted"
        id == "call.placeCall" -> "InCallService connection callback requires a declared dialer service"
        else -> null
    }

    private fun permissionReason(id: String): String? = when {
        id.startsWith("contact.") -> missingPermission(Manifest.permission.READ_CONTACTS)
            ?: if (id != "contact.read") missingPermission(Manifest.permission.WRITE_CONTACTS) else null
        id.startsWith("event.") || id.startsWith("reminder.") || id == "instances.read" ->
            missingPermission(Manifest.permission.READ_CALENDAR)
                ?: if (id == "instances.read" || id.endsWith(".read")) null
                else missingPermission(Manifest.permission.WRITE_CALENDAR)
        id == "smsInbox.read" -> missingPermission(Manifest.permission.READ_SMS)
        id == "sms.send" -> missingPermission(Manifest.permission.SEND_SMS)
            ?: if (Build.VERSION.SDK_INT < 31) "Subscription-specific SMS requires API 31"
            else missingPermission(Manifest.permission.READ_PHONE_STATE)
        id == "phone.sim" || id == "phone.subscription" -> missingPermission(Manifest.permission.READ_PHONE_STATE)
        id == "phone.number" -> when {
            Build.VERSION.SDK_INT < 33 -> "Subscription phone numbers require API 33"
            hasAnyPermission(
                Manifest.permission.READ_PHONE_NUMBERS, "android.permission.READ_PRIVILEGED_PHONE_STATE",
            ) -> null
            else -> "READ_PHONE_NUMBERS or READ_PRIVILEGED_PHONE_STATE is required"
        }
        id.startsWith("health.") -> healthPermissionReason(id)
        id == "function.execute" && Build.VERSION.SDK_INT < 37 -> "App function execution requires API 37"
        id.startsWith("function.") && Build.VERSION.SDK_INT < 36 -> "App functions require API 36"
        id.startsWith("function.") && context.getSystemService(AppFunctionManager::class.java) == null ->
            "AppFunctionManager is unavailable"
        else -> null
    }

    private fun healthPermissionReason(id: String): String? = when {
        Build.VERSION.SDK_INT < 34 -> "Health Connect records require API 34"
        context.getSystemService(HealthConnectManager::class.java) == null -> "Health Connect is unavailable"
        !hasPermission(HealthPermissions.READ_WEIGHT) -> "Health Connect read permission is not granted"
        id != "health.read" && !hasPermission(HealthPermissions.WRITE_WEIGHT) ->
            "Health Connect write permission is not granted"
        else -> null
    }

    private fun hasPermission(permission: String): Boolean =
        context.checkSelfPermission(permission) == PackageManager.PERMISSION_GRANTED

    private fun hasAnyPermission(vararg permissions: String): Boolean = permissions.any(::hasPermission)

    private fun missingPermission(permission: String): String? =
        if (hasPermission(permission)) null else "$permission is not granted"

    private fun resolveAccounts(): PhoneCommsResolution {
        val accounts = accountSnapshot() ?: return PhoneCommsResolution.Unavailable("AccountManager is unavailable")
        return Resolved(PhoneCommsBinding(fields = mapOf("accounts" to accounts)))
    }

    private fun dispatchAccounts(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val accounts = accountSnapshot() ?: return PhoneCommsDispatchOutcome.Unavailable("AccountManager is unavailable")
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("getAccounts"),
            mapOf("accounts" to accounts), accounts.joinToString { "${it["name"]} (${it["type"]})" },
        )
    }

    private fun accountSnapshot(): List<Map<String, String>>? {
        val manager = context.getSystemService(AccountManager::class.java) ?: return null
        return try {
            manager.getAccounts().map { mapOf("name" to it.name, "type" to it.type) }
        } catch (_: SecurityException) {
            null
        }
    }

    private fun resolveRole(args: A.Dialer): PhoneCommsResolution {
        val manager = context.getSystemService(RoleManager::class.java)
            ?: return PhoneCommsResolution.Unavailable("RoleManager is unavailable")
        return try {
            val available = manager.isRoleAvailable(args.role)
            val held = if (available) manager.isRoleHeld(args.role) else null
            Resolved(PhoneCommsBinding(fields = mapOf("role" to args.role, "available" to available, "held" to held)))
        } catch (_: SecurityException) {
            PhoneCommsResolution.Unavailable("Role state is not readable")
        }
    }

    private fun dispatchRole(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.Dialer
        val manager = context.getSystemService(RoleManager::class.java)
            ?: return PhoneCommsDispatchOutcome.Unavailable("RoleManager is unavailable")
        return try {
            val available = manager.isRoleAvailable(args.role)
            val held = if (available) manager.isRoleHeld(args.role) else null
            val events = if (available) listOf("isRoleAvailable", "isRoleHeld") else listOf("isRoleAvailable")
            observed(
                prepared, ToolResult.Evidence.READBACK, events,
                mapOf("role" to args.role, "available" to available, "held" to held),
                if (available) held.toString() else "unavailable",
            )
        } catch (_: SecurityException) {
            PhoneCommsDispatchOutcome.Unavailable("Role state is not readable")
        }
    }

    private suspend fun resolveFunctionExecute(args: A.RecordFunction): PhoneCommsResolution {
        val enabled = functionEnabled(args.functionId) ?: return PhoneCommsResolution.Unavailable(
            "Declared app function state is unavailable"
        )
        if (!enabled) return PhoneCommsResolution.Unavailable("Declared app function is not enabled")
        return Resolved(
            PhoneCommsBinding(
                functionPackage = context.packageName,
                functionId = args.functionId,
                fields = mapOf("schema" to "record/v1", "authorized" to true),
            )
        )
    }

    private suspend fun dispatchFunctionMetadata(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.FunctionMetadata
        val manager = context.getSystemService(AppFunctionManager::class.java)
            ?: return PhoneCommsDispatchOutcome.Unavailable("AppFunctionManager is unavailable")
        return when (val result = functionEnabledOutcome(manager, args.functionId)) {
            is AndroidOutcome.Success -> observed(
                prepared, ToolResult.Evidence.CALLBACK, listOf("isAppFunctionEnabled"),
                mapOf(
                    "functionId" to args.functionId, "package" to context.packageName,
                    "enabled" to result.value,
                ), result.value.toString(),
            )
            is AndroidOutcome.Failure -> PhoneCommsDispatchOutcome.Unavailable("App function state callback failed")
            AndroidOutcome.Timeout -> PhoneCommsDispatchOutcome.Unavailable("App function state callback timed out")
        }
    }

    private suspend fun functionEnabled(functionId: String): Boolean? {
        val manager = context.getSystemService(AppFunctionManager::class.java) ?: return null
        return when (val result = functionEnabledOutcome(manager, functionId)) {
            is AndroidOutcome.Success -> result.value
            else -> null
        }
    }

    private suspend fun functionEnabledOutcome(
        manager: AppFunctionManager,
        functionId: String,
    ): AndroidOutcome<Boolean> = awaitOutcome { executor, receiver ->
        manager.isAppFunctionEnabled(context.packageName, functionId, executor, receiver)
    }

    private suspend fun dispatchFunctionExecute(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.RecordFunction
        val manager = context.getSystemService(AppFunctionManager::class.java)
            ?: return PhoneCommsDispatchOutcome.Unavailable("AppFunctionManager is unavailable")
        if (functionEnabled(args.functionId) != true) {
            return PhoneCommsDispatchOutcome.Unavailable("Declared app function is not enabled")
        }
        val parameters = GenericDocument.Builder<GenericDocument.Builder<*>>(
            "record/v1", "record", UUID.randomUUID().toString(),
        ).setPropertyString("title", args.title).build()
        val request = ExecuteAppFunctionRequest.Builder(AppFunctionName(context.packageName, args.functionId))
            .setParameters(parameters)
            .build()
        return when (val result = awaitOutcome<ExecuteAppFunctionResponse, AppFunctionException> { executor, receiver ->
            manager.executeAppFunction(request, executor, CancellationSignal(), receiver)
        }) {
            is AndroidOutcome.Success -> {
                val document = result.value.resultDocument
                observed(
                    prepared, ToolResult.Evidence.CALLBACK, listOf("authorized", "OutcomeReceiver.onResult"),
                    mapOf(
                        "schema" to document.schemaType,
                        "recordId" to if (document.propertyNames.contains("recordId")) {
                            document.getPropertyLong("recordId")
                        } else null,
                        "title" to document.getPropertyString("title"),
                    ),
                )
            }
            is AndroidOutcome.Failure -> PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
            AndroidOutcome.Timeout -> PhoneCommsDispatchOutcome.Unavailable("App function execution callback timed out")
        }
    }

    private fun resolveSmsInbox(): PhoneCommsResolution {
        val row = latestSmsRow() ?: return PhoneCommsResolution.Missing
        if (rowString(row, "body") == null || rowString(row, "address") == null || row["date"] == null) {
            return PhoneCommsResolution.Unavailable("Latest SMS row is incomplete")
        }
        return Resolved(smsBinding(row))
    }

    private fun dispatchSmsInbox(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val row = latestSmsRow() ?: return PhoneCommsDispatchOutcome.Unavailable("Latest SMS row disappeared")
        if (rowString(row, "body") == null || rowString(row, "address") == null || row["date"] == null) {
            return PhoneCommsDispatchOutcome.Unavailable("Latest SMS row is incomplete")
        }
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("query"),
            mapOf("rowCount" to 1, "body" to rowString(row, "body"), "address" to rowString(row, "address"), "date" to row["date"]),
            rowString(row, "body"),
        )
    }

    private fun latestSmsRow(): Map<String, Any?>? = query(
        Telephony.Sms.Inbox.CONTENT_URI,
        arrayOf("_id", "address", "body", "date", "subscription_id"),
        sortOrder = "date DESC",
    ).firstOrNull()

    private fun smsBinding(row: Map<String, Any?>): PhoneCommsBinding = PhoneCommsBinding(
        subscriptionId = rowLong(row, "subscription_id")?.toInt(),
        fields = mapOf(
            "smsId" to rowLong(row, "_id"), "date" to row["date"],
            "address" to rowString(row, "address"), "body" to rowString(row, "body"),
        ),
    )

    private fun resolveSim(args: A.Sim): PhoneCommsResolution {
        val manager = context.getSystemService(TelephonyManager::class.java)
            ?: return PhoneCommsResolution.Unavailable("TelephonyManager is unavailable")
        return try {
            val state = manager.getSimState(args.slot)
            Resolved(
                PhoneCommsBinding(
                    simSlot = args.slot,
                    fields = mapOf("state" to simStateName(state), "simState" to state),
                )
            )
        } catch (_: SecurityException) {
            PhoneCommsResolution.Unavailable("SIM state is not readable")
        }
    }

    private fun dispatchSim(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.Sim
        val manager = context.getSystemService(TelephonyManager::class.java)
            ?: return PhoneCommsDispatchOutcome.Unavailable("TelephonyManager is unavailable")
        return try {
            val state = manager.getSimState(args.slot)
            observed(
                prepared, ToolResult.Evidence.READBACK, listOf("getSimState"),
                mapOf("slot" to args.slot, "state" to simStateName(state)), simStateName(state),
            )
        } catch (_: SecurityException) {
            PhoneCommsDispatchOutcome.Unavailable("SIM state is not readable")
        }
    }

    private fun simStateName(state: Int): String = when (state) {
        TelephonyManager.SIM_STATE_READY -> "READY"
        TelephonyManager.SIM_STATE_PIN_REQUIRED -> "PIN_REQUIRED"
        TelephonyManager.SIM_STATE_PUK_REQUIRED -> "PUK_REQUIRED"
        TelephonyManager.SIM_STATE_NETWORK_LOCKED -> "NETWORK_LOCKED"
        TelephonyManager.SIM_STATE_ABSENT -> "ABSENT"
        else -> "UNKNOWN"
    }

    private fun resolveSubscriptions(): PhoneCommsResolution {
        val subscriptions = subscriptionSnapshot()
            ?: return PhoneCommsResolution.Unavailable("Active subscriptions are not visible")
        return Resolved(PhoneCommsBinding(fields = mapOf("subscriptions" to subscriptions)))
    }

    private fun dispatchSubscriptions(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val subscriptions = subscriptionSnapshot()
            ?: return PhoneCommsDispatchOutcome.Unavailable("Active subscriptions are not visible")
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("getActiveSubscriptionInfoList"),
            mapOf("subscriptions" to subscriptions), subscriptions.joinToString { it["id"].toString() },
        )
    }

    private fun subscriptionSnapshot(): List<Map<String, Any>>? {
        val manager = context.getSystemService(SubscriptionManager::class.java) ?: return null
        return try {
            manager.activeSubscriptionInfoList?.map { info ->
                mapOf<String, Any>("id" to info.subscriptionId, "slot" to info.simSlotIndex)
            }
        } catch (_: SecurityException) {
            null
        }
    }

    private fun resolvePhoneNumber(args: A.Line): PhoneCommsResolution {
        val manager = context.getSystemService(SubscriptionManager::class.java)
            ?: return PhoneCommsResolution.Unavailable("SubscriptionManager is unavailable")
        return try {
            val number = manager.getPhoneNumber(args.subscriptionId)
            if (number.isNullOrBlank()) return PhoneCommsResolution.Unavailable("Carrier phone number is empty")
            Resolved(PhoneCommsBinding(subscriptionId = args.subscriptionId, number = number))
        } catch (_: SecurityException) {
            PhoneCommsResolution.Unavailable("Carrier phone number is not readable")
        }
    }

    private fun dispatchPhoneNumber(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.Line
        val manager = context.getSystemService(SubscriptionManager::class.java)
            ?: return PhoneCommsDispatchOutcome.Unavailable("SubscriptionManager is unavailable")
        return try {
            val number = manager.getPhoneNumber(args.subscriptionId)
            if (number.isNullOrBlank()) return PhoneCommsDispatchOutcome.Unavailable("Carrier phone number is empty")
            observed(
                prepared, ToolResult.Evidence.READBACK, listOf("getPhoneNumber"),
                mapOf("subscriptionId" to args.subscriptionId, "number" to number), number,
            )
        } catch (_: SecurityException) {
            PhoneCommsDispatchOutcome.Unavailable("Carrier phone number is not readable")
        }
    }

    private fun dispatchEmergency(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.Number
        val manager = context.getSystemService(TelephonyManager::class.java)
            ?: return PhoneCommsDispatchOutcome.Unavailable("TelephonyManager is unavailable")
        return try {
            val emergency = manager.isEmergencyNumber(args.number)
            observed(
                prepared, ToolResult.Evidence.READBACK, listOf("isEmergencyNumber"),
                mapOf("number" to args.number, "emergency" to emergency), emergency.toString(),
            )
        } catch (_: SecurityException) {
            PhoneCommsDispatchOutcome.Unavailable("Emergency number check is not readable")
        }
    }

    private fun dispatchInstances(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.CalendarRange
        val rows = readRows(
            CalendarContract.Instances.query(
                resolver,
                arrayOf("_id", "event_id", "title", "begin", "end", "eventTimezone", "allDay"),
                args.start.toInstant().toEpochMilli(), args.end.toInstant().toEpochMilli(),
            )
        )
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("query"),
            mapOf("start" to args.start, "end" to args.end, "instances" to rows),
            rows.joinToString { rowString(it, "title") ?: rowLong(it, "event_id")?.toString().orEmpty() },
        )
    }

    private fun observed(
        prepared: PreparedCommsCommand,
        source: ToolResult.Evidence,
        events: List<String>,
        value: Map<String, Any?>,
        answer: String? = null,
    ) = PhoneCommsDispatchOutcome.Observed(
        prepared.command.tool.id, prepared.binding, source, events, value, answer,
    )

    private fun query(
        uri: Uri,
        projection: Array<String>,
        selection: String? = null,
        selectionArgs: Array<String>? = null,
        sortOrder: String? = null,
    ): List<Map<String, Any?>> = readRows(resolver.query(uri, projection, selection, selectionArgs, sortOrder))

    private fun readRows(cursor: Cursor?): List<Map<String, Any?>> {
        if (cursor == null) return emptyList()
        return cursor.use { current ->
            val rows = mutableListOf<Map<String, Any?>>()
            while (current.moveToNext()) {
                val row = LinkedHashMap<String, Any?>()
                for (index in 0 until current.columnCount) {
                    val value = when (current.getType(index)) {
                        Cursor.FIELD_TYPE_NULL -> null
                        Cursor.FIELD_TYPE_INTEGER -> current.getLong(index)
                        Cursor.FIELD_TYPE_FLOAT -> current.getDouble(index)
                        Cursor.FIELD_TYPE_BLOB -> current.getBlob(index)
                        else -> current.getString(index)
                    }
                    row[current.getColumnName(index)] = value
                }
                rows += row
            }
            rows
        }
    }

    private fun single(rows: List<Map<String, Any?>>): PhoneCommsResolution? = when (rows.size) {
        0 -> PhoneCommsResolution.Missing
        1 -> null
        else -> PhoneCommsResolution.Ambiguous
    }

    private fun rowLong(row: Map<String, Any?>, key: String): Long? = when (val value = row[key]) {
        is Number -> value.toLong()
        is String -> value.toLongOrNull()
        else -> null
    }

    private fun rowString(row: Map<String, Any?>, key: String): String? = row[key] as? String

    private fun rowBoolean(row: Map<String, Any?>, key: String): Boolean? = when (val value = row[key]) {
        is Boolean -> value
        is Number -> value.toLong() != 0L
        is String -> value == "1" || value.equals("true", ignoreCase = true)
        else -> null
    }

    private fun fingerprint(vararg values: Any?): Long = values.fold(1L) { result, value ->
        31L * result + (value?.hashCode() ?: 0)
    }

    private sealed interface AndroidOutcome<out R> {
        data class Success<R>(val value: R) : AndroidOutcome<R>
        data class Failure(val error: Throwable) : AndroidOutcome<Nothing>
        data object Timeout : AndroidOutcome<Nothing>
    }

    private suspend fun <R, E : Throwable> awaitOutcome(
        call: (Executor, OutcomeReceiver<R, E>) -> Unit,
    ): AndroidOutcome<R> = withTimeoutOrNull(5_000) {
        suspendCancellableCoroutine { continuation ->
            var finished = false
            val receiver = object : OutcomeReceiver<R, E> {
                override fun onResult(result: R) {
                    if (finished || !continuation.isActive) return
                    finished = true
                    continuation.resume(AndroidOutcome.Success(result))
                }

                override fun onError(error: E) {
                    if (finished || !continuation.isActive) return
                    finished = true
                    continuation.resume(AndroidOutcome.Failure(error))
                }
            }
            continuation.invokeOnCancellation { finished = true }
            try {
                call(context.mainExecutor, receiver)
            } catch (error: Throwable) {
                if (continuation.isActive) {
                    finished = true
                    continuation.resume(AndroidOutcome.Failure(error))
                }
            }
        }
    } ?: AndroidOutcome.Timeout

    private data class ContactSnapshot(
        val raw: Map<String, Any?>,
        val data: Map<String, Any?>,
        val aggregate: Map<String, Any?>?,
    )

    private fun resolveContact(command: PhoneCommand): PhoneCommsResolution {
        if (command.tool.id == "contact.create") {
            val args = command.args as A.Contact
            if (contactRows(args.displayName).isNotEmpty()) return PhoneCommsResolution.Ambiguous
            return Resolved(
                PhoneCommsBinding(fields = mapOf("displayName" to args.displayName, "contactAccount" to "local"))
            )
        }
        val name = when (val args = command.args) {
            is A.Contact -> args.displayName
            is A.RenameContact -> args.displayName
            else -> return PhoneCommsResolution.Unavailable("Contact selector is missing")
        }
        val rows = contactRows(name)
        single(rows)?.let { return it }
        val data = rows.single()
        val rawId = rowLong(data, "raw_contact_id") ?: return PhoneCommsResolution.Missing
        val dataId = rowLong(data, "_id") ?: return PhoneCommsResolution.Missing
        val aggregateId = rowLong(data, "contact_id")
        val version = rowLong(data, "data_version") ?: fingerprint(data)
        return Resolved(
            PhoneCommsBinding(
                rawContactId = rawId,
                fields = mapOf(
                    "dataId" to dataId, "aggregateId" to aggregateId,
                    "displayName" to name, "version" to version,
                ),
            )
        )
    }

    private fun contactRows(name: String): List<Map<String, Any?>> = query(
        ContactsContract.Data.CONTENT_URI,
        arrayOf("_id", "raw_contact_id", "contact_id", "data_version", "data1"),
        "${ContactsContract.Data.MIMETYPE}=? AND ${ContactsContract.Data.DATA1}=?",
        arrayOf(ContactsContract.CommonDataKinds.StructuredName.CONTENT_ITEM_TYPE, name),
    )

    private fun contactOtherData(rawId: Long, dataId: Long): List<Map<String, Any?>> = query(
        ContactsContract.Data.CONTENT_URI,
        arrayOf("_id", "raw_contact_id", "contact_id", "mimetype", "data1", "data_version"),
        "raw_contact_id=? AND _id<>?", arrayOf(rawId.toString(), dataId.toString()),
    )

    private fun contactSnapshot(rawId: Long): ContactSnapshot? {
        val raw = query(
            ContactsContract.RawContacts.CONTENT_URI,
            arrayOf("_id", "account_name", "account_type", "deleted"),
            "_id=? AND deleted=0", arrayOf(rawId.toString()),
        ).singleOrNull() ?: return null
        val data = query(
            ContactsContract.Data.CONTENT_URI,
            arrayOf("_id", "raw_contact_id", "contact_id", "data_version", "data1", "mimetype"),
            "raw_contact_id=? AND mimetype=?",
            arrayOf(rawId.toString(), ContactsContract.CommonDataKinds.StructuredName.CONTENT_ITEM_TYPE),
        ).singleOrNull() ?: return null
        val aggregateId = rowLong(data, "contact_id")
        val aggregate = aggregateId?.let { id ->
            query(
                ContactsContract.Contacts.CONTENT_URI,
                arrayOf("_id", "display_name"), "_id=?", arrayOf(id.toString()),
            ).singleOrNull()
        }
        return ContactSnapshot(raw, data, aggregate)
    }

    private fun contactMatches(binding: PhoneCommsBinding, snapshot: ContactSnapshot): Boolean {
        val data = snapshot.data
        return rowLong(snapshot.raw, "_id") == binding.rawContactId &&
            rowLong(data, "_id") == binding.fields["dataId"] &&
            rowLong(data, "contact_id") == binding.fields["aggregateId"] &&
            rowString(data, "data1") == binding.fields["displayName"] &&
            (rowLong(data, "data_version") ?: fingerprint(data)) == binding.version
    }

    private fun dispatchContact(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val id = prepared.command.tool.id
        if (id == "contact.create") return createContact(prepared)
        val rawId = prepared.binding.rawContactId ?: return PhoneCommsDispatchOutcome.Unavailable("Contact ID is unresolved")
        val before = contactSnapshot(rawId) ?: return PhoneCommsDispatchOutcome.Unavailable("Contact disappeared")
        if (!contactMatches(prepared.binding, before)) return PhoneCommsDispatchOutcome.Ambiguous
        return when (id) {
            "contact.read" -> {
                val data = before.data
                observed(
                    prepared, ToolResult.Evidence.READBACK,
                    listOf("queryRaw", "queryData", "queryAggregate"),
                    mapOf(
                        "rawContactId" to rawId, "structuredName" to rowString(data, "data1"),
                        "aggregateId" to rowLong(data, "contact_id"),
                    ), rowString(data, "data1"),
                )
            }
            "contact.edit" -> {
                val args = prepared.command.args as A.RenameContact
                val dataId = prepared.binding.fields["dataId"] as? Long
                    ?: return PhoneCommsDispatchOutcome.Unavailable("Contact data ID is unresolved")
                val beforeOthers = contactOtherData(rawId, dataId)
                val values = ContentValues().apply { put(ContactsContract.Data.DATA1, args.newDisplayName) }
                val changed = resolver.update(
                    ContactsContract.Data.CONTENT_URI, values, "_id=?", arrayOf(dataId.toString()),
                )
                if (changed != 1) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val after = contactSnapshot(rawId) ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val afterOthers = contactOtherData(rawId, dataId)
                val aggregateUnchanged = rowLong(after.data, "contact_id") == rowLong(before.data, "contact_id") &&
                    after.aggregate?.let { rowLong(it, "_id") } == before.aggregate?.let { rowLong(it, "_id") }
                observed(
                    prepared, ToolResult.Evidence.READBACK,
                    listOf("queryRaw", "queryUniqueWritableData", "queryAggregate"),
                    mapOf(
                        "rawId" to rawId, "dataId" to dataId,
                        "structuredName" to rowString(after.data, "data1"),
                        "aggregateId" to rowLong(after.data, "contact_id"),
                        "othersUnchanged" to (beforeOthers == afterOthers && aggregateUnchanged),
                    ),
                )
            }
            "contact.delete" -> {
                val aggregateId = rowLong(before.data, "contact_id")
                    ?: return PhoneCommsDispatchOutcome.Unavailable("Contact aggregate is unresolved")
                val beforeOthers = query(
                    ContactsContract.RawContacts.CONTENT_URI,
                    arrayOf("_id", "account_name", "account_type"), "_id<>?", arrayOf(rawId.toString()),
                )
                val changed = resolver.delete(
                    ContactsContract.RawContacts.CONTENT_URI, "_id=?", arrayOf(rawId.toString()),
                )
                if (changed != 1) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val rawAfter = query(
                    ContactsContract.RawContacts.CONTENT_URI, arrayOf("_id"), "_id=?", arrayOf(rawId.toString()),
                )
                val afterOthers = query(
                    ContactsContract.RawContacts.CONTENT_URI,
                    arrayOf("_id", "account_name", "account_type"), "_id<>?", arrayOf(rawId.toString()),
                )
                val aggregateAfter = query(
                    ContactsContract.Contacts.CONTENT_URI, arrayOf("_id", "display_name"),
                    "_id=?", arrayOf(aggregateId.toString()),
                ).singleOrNull()
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("queryRaw", "queryAggregate"),
                    mapOf(
                        "removedRawIds" to listOf(rawId),
                        "othersUnchanged" to (rawAfter.isEmpty() && beforeOthers == afterOthers &&
                            aggregateAfter?.let { rowLong(it, "_id") } == aggregateId),
                    ),
                )
            }
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported contact operation")
        }
    }

    private fun createContact(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.Contact
        if (contactRows(args.displayName).isNotEmpty()) return PhoneCommsDispatchOutcome.Ambiguous
        val operations = arrayListOf(
            ContentProviderOperation.newInsert(ContactsContract.RawContacts.CONTENT_URI).build(),
            ContentProviderOperation.newInsert(ContactsContract.Data.CONTENT_URI)
                .withValueBackReference(ContactsContract.Data.RAW_CONTACT_ID, 0)
                .withValue(ContactsContract.Data.MIMETYPE, ContactsContract.CommonDataKinds.StructuredName.CONTENT_ITEM_TYPE)
                .withValue(ContactsContract.Data.DATA1, args.displayName)
                .build(),
        )
        try {
            resolver.applyBatch(ContactsContract.AUTHORITY, operations)
        } catch (_: Exception) {
            return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
        }
        val rows = contactRows(args.displayName)
        if (rows.size != 1) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val data = rows.single()
        val rawId = rowLong(data, "raw_contact_id") ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val snapshot = contactSnapshot(rawId) ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        if (snapshot.aggregate == null) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        return observed(
            prepared, ToolResult.Evidence.READBACK,
            listOf("batchInsert", "queryRaw", "queryData", "queryAggregate"),
            mapOf(
                "newRawId" to rawId, "linkedDataId" to rowLong(snapshot.data, "_id"),
                "structuredName" to rowString(snapshot.data, "data1"),
                "aggregateId" to rowLong(snapshot.data, "contact_id"),
            ),
        )
    }

    private fun resolveEvent(command: PhoneCommand): PhoneCommsResolution {
        if (command.tool.id == "event.create") {
            val calendars = writableCalendars()
            if (calendars.size != 1) {
                return if (calendars.isEmpty()) PhoneCommsResolution.Missing else PhoneCommsResolution.Ambiguous
            }
            val calendar = calendars.single()
            return Resolved(
                PhoneCommsBinding(
                    calendarId = rowLong(calendar, "_id"),
                    fields = mapOf(
                        "calendarAccount" to rowString(calendar, "account_name"),
                        "calendarType" to rowString(calendar, "account_type"),
                    ),
                )
            )
        }
        val title = when (val args = command.args) {
            is A.Event -> args.title
            is A.RenameEvent -> args.title
            else -> return PhoneCommsResolution.Unavailable("Event selector is missing")
        }
        val rows = eventRows(title = title)
        single(rows)?.let { return it }
        val binding = eventBinding(rows.single()) ?: return PhoneCommsResolution.Missing
        return Resolved(binding)
    }

    private fun writableCalendars(): List<Map<String, Any?>> = query(
        CalendarContract.Calendars.CONTENT_URI,
        arrayOf("_id", "account_name", "account_type", "access_level", "sync_events", "visible"),
    ).filter {
        rowLong(it, "sync_events") == 1L && rowBoolean(it, "visible") == true &&
            rowString(it, "access_level") in setOf("owner", "editor", "contributor")
    }

    private fun eventRows(title: String? = null, eventId: Long? = null): List<Map<String, Any?>> {
        val selection = when {
            eventId != null -> "_id=?"
            title != null -> "title=?"
            else -> null
        }
        val args = when {
            eventId != null -> arrayOf(eventId.toString())
            title != null -> arrayOf(title)
            else -> null
        }
        return query(
            CalendarContract.Events.CONTENT_URI,
            arrayOf("_id", "calendar_id", "title", "dtstart", "dtend", "eventTimezone", "allDay", "deleted"),
            selection, args,
        )
    }

    private fun eventBinding(row: Map<String, Any?>): PhoneCommsBinding? {
        val eventId = rowLong(row, "_id") ?: return null
        val calendarId = rowLong(row, "calendar_id") ?: return null
        val zone = rowString(row, "eventTimezone") ?: return null
        val start = zoned(rowLong(row, "dtstart"), zone) ?: return null
        val end = zoned(rowLong(row, "dtend"), zone) ?: return null
        return PhoneCommsBinding(
            eventId = eventId, calendarId = calendarId,
            fields = mapOf(
                "title" to rowString(row, "title"), "start" to start, "end" to end,
                "zone" to zone, "allDay" to (rowBoolean(row, "allDay") == true),
                "version" to fingerprint(row),
            ),
        )
    }

    private fun zoned(millis: Long?, zone: String): ZonedDateTime? {
        if (millis == null) return null
        return try {
            Instant.ofEpochMilli(millis).atZone(ZoneId.of(zone))
        } catch (_: RuntimeException) {
            null
        }
    }

    private fun eventMatches(binding: PhoneCommsBinding, row: Map<String, Any?>): Boolean =
        eventBinding(row) == binding

    private fun eventValue(row: Map<String, Any?>): Map<String, Any?> {
        val binding = eventBinding(row) ?: return emptyMap()
        return mapOf(
            "eventId" to binding.eventId, "calendarId" to binding.calendarId,
            "title" to binding.fields["title"], "start" to binding.fields["start"],
            "end" to binding.fields["end"], "zone" to binding.fields["zone"],
            "allDay" to binding.fields["allDay"],
        )
    }

    private fun dispatchEvent(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        if (prepared.command.tool.id == "event.create") return createEvent(prepared)
        val eventId = prepared.binding.eventId ?: return PhoneCommsDispatchOutcome.Unavailable("Event ID is unresolved")
        val before = eventRows(eventId = eventId).singleOrNull()
            ?: return PhoneCommsDispatchOutcome.Unavailable("Event disappeared")
        if (!eventMatches(prepared.binding, before)) return PhoneCommsDispatchOutcome.Ambiguous
        return when (prepared.command.tool.id) {
            "event.read" -> observed(
                prepared, ToolResult.Evidence.READBACK, listOf("queryEvent"), eventValue(before),
                rowString(before, "title"),
            )
            "event.edit" -> {
                val args = prepared.command.args as A.RenameEvent
                val values = ContentValues().apply { put(CalendarContract.Events.TITLE, args.newTitle) }
                val changed = resolver.update(
                    CalendarContract.Events.CONTENT_URI, values, "_id=?", arrayOf(eventId.toString()),
                )
                if (changed != 1) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val after = eventRows(eventId = eventId).singleOrNull()
                    ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val afterBinding = eventBinding(after) ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val unchanged = afterBinding.calendarId == beforeBinding(before)?.calendarId &&
                    afterBinding.fields["start"] == beforeBinding(before)?.fields?.get("start") &&
                    afterBinding.fields["end"] == beforeBinding(before)?.fields?.get("end") &&
                    afterBinding.fields["zone"] == beforeBinding(before)?.fields?.get("zone") &&
                    afterBinding.fields["allDay"] == beforeBinding(before)?.fields?.get("allDay")
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("queryUniqueEvent"),
                    mapOf(
                        "id" to eventId, "title" to rowString(after, "title"),
                        "start" to afterBinding.fields["start"], "end" to afterBinding.fields["end"],
                        "zone" to afterBinding.fields["zone"], "allDay" to afterBinding.fields["allDay"],
                        "othersUnchanged" to unchanged,
                    ),
                )
            }
            "event.delete" -> {
                val beforeOthers = eventRows().filter { rowLong(it, "_id") != eventId }
                val changed = resolver.delete(
                    CalendarContract.Events.CONTENT_URI, "_id=?", arrayOf(eventId.toString()),
                )
                if (changed != 1) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val afterOthers = eventRows().filter { rowLong(it, "_id") != eventId }
                val tombstones = eventRows(eventId = eventId)
                    .filter { rowBoolean(it, "deleted") == true }
                    .map { rowLong(it, "_id") }
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("queryIncludingTombstones"),
                    mapOf("tombstones" to tombstones, "othersUnchanged" to (beforeOthers == afterOthers)),
                )
            }
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported event operation")
        }
    }

    private fun beforeBinding(row: Map<String, Any?>): PhoneCommsBinding? = eventBinding(row)

    private fun createEvent(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.CreateEvent
        val calendarId = prepared.binding.calendarId ?: return PhoneCommsDispatchOutcome.Unavailable("Calendar ID is unresolved")
        if (writableCalendars().none { rowLong(it, "_id") == calendarId }) {
            return PhoneCommsDispatchOutcome.Unavailable("Calendar is not writable")
        }
        val values = ContentValues().apply {
            put(CalendarContract.Events.CALENDAR_ID, calendarId)
            put(CalendarContract.Events.TITLE, args.title)
            put(CalendarContract.Events.DTSTART, args.start.toInstant().toEpochMilli())
            put(CalendarContract.Events.DTEND, args.end.toInstant().toEpochMilli())
            put(CalendarContract.Events.EVENT_TIMEZONE, args.start.zone.id)
            put(CalendarContract.Events.ALL_DAY, 0)
        }
        val uri = try {
            resolver.insert(CalendarContract.Events.CONTENT_URI, values)
        } catch (_: Exception) {
            return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
        } ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
        val eventId = uri.lastPathSegment?.toLongOrNull()
            ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val row = eventRows(eventId = eventId).singleOrNull()
            ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val binding = eventBinding(row) ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("queryEvent"),
            mapOf(
                "newId" to eventId, "calendarId" to binding.calendarId, "title" to binding.fields["title"],
                "start" to binding.fields["start"], "end" to binding.fields["end"],
                "zone" to binding.fields["zone"], "allDay" to binding.fields["allDay"],
            ),
        )
    }

    private fun resolveReminder(command: PhoneCommand): PhoneCommsResolution {
        val (eventTitle, newMinutes) = when (val args = command.args) {
            is A.Reminder -> args.eventTitle to null
            is A.ReminderTime -> args.eventTitle to args.minutes
            else -> return PhoneCommsResolution.Unavailable("Reminder selector is missing")
        }
        val events = eventRows(title = eventTitle)
        single(events)?.let { return it }
        val eventId = rowLong(events.single(), "_id") ?: return PhoneCommsResolution.Missing
        val reminders = reminderRows(eventId).filter { reminderMethod(it) == "ALERT" }
        if (command.tool.id == "reminder.create") {
            if (reminders.any { rowLong(it, "minutes") == newMinutes?.toLong() }) {
                return PhoneCommsResolution.Ambiguous
            }
            return Resolved(
                PhoneCommsBinding(
                    eventId = eventId,
                    fields = mapOf("eventTitle" to eventTitle, "minutes" to newMinutes, "method" to "ALERT"),
                )
            )
        }
        single(reminders)?.let { return it }
        val binding = reminderBinding(reminders.single(), eventTitle, newMinutes)
            ?: return PhoneCommsResolution.Missing
        return Resolved(binding)
    }

    private fun reminderRows(eventId: Long): List<Map<String, Any?>> = query(
        CalendarContract.Reminders.CONTENT_URI,
        arrayOf("_id", "event_id", "minutes", "method"), "event_id=?", arrayOf(eventId.toString()),
    )

    private fun reminderMethod(row: Map<String, Any?>): String? = when (rowLong(row, "method")?.toInt()) {
        CalendarContract.Reminders.METHOD_ALERT -> "ALERT"
        else -> rowString(row, "method")
    }

    private fun reminderBinding(
        row: Map<String, Any?>,
        eventTitle: String,
        newMinutes: Int? = null,
    ): PhoneCommsBinding? {
        val reminderId = rowLong(row, "_id") ?: return null
        val eventId = rowLong(row, "event_id") ?: return null
        val minutes = rowLong(row, "minutes")?.toInt() ?: return null
        val fields = mutableMapOf<String, Any?>(
            "eventTitle" to eventTitle, "minutes" to minutes, "method" to "ALERT", "version" to fingerprint(row),
        )
        if (newMinutes != null) fields["newMinutes"] = newMinutes
        return PhoneCommsBinding(eventId = eventId, reminderId = reminderId, fields = fields)
    }

    private fun reminderMatches(binding: PhoneCommsBinding, row: Map<String, Any?>): Boolean {
        val eventTitle = binding.fields["eventTitle"] as? String ?: return false
        val newMinutes = binding.fields["newMinutes"] as? Int
        return reminderBinding(row, eventTitle, newMinutes) == binding
    }

    private fun reminderRow(eventId: Long, reminderId: Long): Map<String, Any?>? =
        reminderRows(eventId).singleOrNull { rowLong(it, "_id") == reminderId }

    private fun dispatchReminder(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        if (prepared.command.tool.id == "reminder.create") return createReminder(prepared)
        val eventId = prepared.binding.eventId ?: return PhoneCommsDispatchOutcome.Unavailable("Event ID is unresolved")
        val reminderId = prepared.binding.reminderId
            ?: return PhoneCommsDispatchOutcome.Unavailable("Reminder ID is unresolved")
        val before = reminderRow(eventId, reminderId)
            ?: return PhoneCommsDispatchOutcome.Unavailable("Reminder disappeared")
        if (!reminderMatches(prepared.binding, before)) return PhoneCommsDispatchOutcome.Ambiguous
        return when (prepared.command.tool.id) {
            "reminder.read" -> observed(
                prepared, ToolResult.Evidence.READBACK, listOf("queryReminder"),
                mapOf(
                    "eventId" to eventId, "reminderId" to reminderId,
                    "minutes" to rowLong(before, "minutes"), "method" to reminderMethod(before),
                ), "${rowLong(before, "minutes")} minutes",
            )
            "reminder.edit" -> {
                val args = prepared.command.args as A.ReminderTime
                val beforeOthers = reminderRows(eventId).filter { rowLong(it, "_id") != reminderId }
                val values = ContentValues().apply { put(CalendarContract.Reminders.MINUTES, args.minutes) }
                val changed = resolver.update(
                    CalendarContract.Reminders.CONTENT_URI, values, "_id=? AND event_id=?",
                    arrayOf(reminderId.toString(), eventId.toString()),
                )
                if (changed != 1) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val after = reminderRow(eventId, reminderId)
                    ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val afterOthers = reminderRows(eventId).filter { rowLong(it, "_id") != reminderId }
                val unchanged = beforeOthers == afterOthers && reminderMethod(after) == "ALERT" &&
                    rowLong(after, "event_id") == eventId
                observed(
                    prepared, ToolResult.Evidence.READBACK,
                    listOf("calendarPolicy:ALERT", "queryUniqueReminder"),
                    mapOf(
                        "id" to reminderId, "eventId" to eventId, "minutes" to rowLong(after, "minutes"),
                        "method" to reminderMethod(after), "othersUnchanged" to unchanged,
                    ),
                )
            }
            "reminder.delete" -> {
                val beforeOthers = reminderRows(eventId).filter { rowLong(it, "_id") != reminderId }
                val changed = resolver.delete(
                    CalendarContract.Reminders.CONTENT_URI, "_id=? AND event_id=?",
                    arrayOf(reminderId.toString(), eventId.toString()),
                )
                if (changed != 1) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val afterOthers = reminderRows(eventId).filter { rowLong(it, "_id") != reminderId }
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("queryEventReminders"),
                    mapOf(
                        "eventId" to eventId, "removedIds" to listOf(reminderId),
                        "othersUnchanged" to (beforeOthers == afterOthers),
                    ),
                )
            }
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported reminder operation")
        }
    }

    private fun createReminder(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.ReminderTime
        val eventId = prepared.binding.eventId ?: return PhoneCommsDispatchOutcome.Unavailable("Event ID is unresolved")
        if (reminderRows(eventId).any {
            reminderMethod(it) == "ALERT" && rowLong(it, "minutes") == args.minutes.toLong()
        }) return PhoneCommsDispatchOutcome.Ambiguous
        val values = ContentValues().apply {
            put(CalendarContract.Reminders.EVENT_ID, eventId)
            put(CalendarContract.Reminders.MINUTES, args.minutes)
            put(CalendarContract.Reminders.METHOD, CalendarContract.Reminders.METHOD_ALERT)
        }
        val uri = try {
            resolver.insert(CalendarContract.Reminders.CONTENT_URI, values)
        } catch (_: Exception) {
            return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
        } ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
        val reminderId = uri.lastPathSegment?.toLongOrNull()
            ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val row = reminderRow(eventId, reminderId)
            ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("calendarPolicy:ALERT", "queryReminder"),
            mapOf(
                "newId" to reminderId, "eventId" to eventId, "minutes" to rowLong(row, "minutes"),
                "method" to reminderMethod(row),
            ),
        )
    }

    private data class DocumentTree(val uri: Uri, val documentId: String)
    private data class FoundDocument(val tree: DocumentTree, val row: Map<String, Any?>, val uri: Uri)

    private fun resolveDocument(command: PhoneCommand): PhoneCommsResolution {
        val name = when (val args = command.args) {
            is A.Document -> args.name
            is A.CreateDocument -> args.name
            is A.RenameDocument -> args.name
            else -> return PhoneCommsResolution.Unavailable("Document selector is missing")
        }
        return try {
            val trees = grantedTrees()
            if (command.tool.id == "document.create") {
                if (trees.size != 1) {
                    return if (trees.isEmpty()) PhoneCommsResolution.Missing else PhoneCommsResolution.Ambiguous
                }
                val tree = trees.single()
                return Resolved(
                    PhoneCommsBinding(
                        documentId = tree.documentId,
                        fields = mapOf(
                            "treeUri" to tree.uri.toString(), "treeDocumentId" to tree.documentId,
                            "name" to name, "mime" to (command.args as A.CreateDocument).mime,
                            "grantValid" to true,
                        ),
                    )
                )
            }
            val found = trees.flatMap { tree ->
                documentChildren(tree)
                    .filter { rowString(it, DocumentsContract.Document.COLUMN_DISPLAY_NAME) == name }
                    .map { row -> FoundDocument(tree, row, documentUri(tree, row)) }
            }
            if (found.size != 1) {
                return if (found.isEmpty()) PhoneCommsResolution.Missing else PhoneCommsResolution.Ambiguous
            }
            Resolved(documentBinding(found.single()))
        } catch (_: SecurityException) {
            PhoneCommsResolution.Unavailable("Document grant is not readable")
        }
    }

    private fun grantedTrees(): List<DocumentTree> = resolver.persistedUriPermissions.mapNotNull { permission ->
        val uri = permission.uri
        if (!DocumentsContract.isTreeUri(uri)) return@mapNotNull null
        DocumentTree(uri, DocumentsContract.getTreeDocumentId(uri))
    }.distinctBy { it.uri.toString() }

    private fun documentChildren(tree: DocumentTree): List<Map<String, Any?>> = query(
        DocumentsContract.buildChildDocumentsUriUsingTree(tree.uri, tree.documentId),
        arrayOf(
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_FLAGS,
            DocumentsContract.Document.COLUMN_LAST_MODIFIED,
        ),
    )

    private fun documentUri(tree: DocumentTree, row: Map<String, Any?>): Uri {
        val id = rowString(row, DocumentsContract.Document.COLUMN_DOCUMENT_ID)
            ?: throw IllegalArgumentException("Document ID is missing")
        return DocumentsContract.buildDocumentUriUsingTree(tree.uri, id)
    }

    private fun documentBinding(found: FoundDocument): PhoneCommsBinding {
        val row = found.row
        return PhoneCommsBinding(
            documentId = found.uri.toString(),
            fields = mapOf(
                "treeUri" to found.tree.uri.toString(), "treeDocumentId" to found.tree.documentId,
                "name" to rowString(row, DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                "mime" to rowString(row, DocumentsContract.Document.COLUMN_MIME_TYPE),
                "flags" to rowLong(row, DocumentsContract.Document.COLUMN_FLAGS),
                "lastModified" to rowLong(row, DocumentsContract.Document.COLUMN_LAST_MODIFIED),
                "grantValid" to true, "version" to fingerprint(row),
            ),
        )
    }

    private fun documentMatches(binding: PhoneCommsBinding, found: FoundDocument): Boolean =
        documentBinding(found) == binding

    private fun findDocument(uri: String): FoundDocument? {
        for (tree in grantedTrees()) {
            for (row in documentChildren(tree)) {
                val candidate = documentUri(tree, row)
                if (candidate.toString() == uri) return FoundDocument(tree, row, candidate)
            }
        }
        return null
    }

    private fun readDocument(uri: Uri): ByteArray? = try {
        resolver.openInputStream(uri)?.use { it.readBytes() }
    } catch (_: Exception) {
        null
    }

    private fun dispatchDocument(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        if (prepared.command.tool.id == "document.create") return createDocument(prepared)
        val oldUri = prepared.binding.documentId
            ?: return PhoneCommsDispatchOutcome.Unavailable("Document URI is unresolved")
        val before = try {
            findDocument(oldUri)
        } catch (_: SecurityException) {
            return PhoneCommsDispatchOutcome.Unavailable("Document grant is not readable")
        } ?: return PhoneCommsDispatchOutcome.Unavailable("Document disappeared")
        if (!documentMatches(prepared.binding, before)) return PhoneCommsDispatchOutcome.Ambiguous
        return when (prepared.command.tool.id) {
            "document.read" -> {
                val bytes = readDocument(before.uri)
                    ?: return PhoneCommsDispatchOutcome.Unavailable("Document cannot be opened")
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("openInputStream", "listParent"),
                    mapOf(
                        "documentId" to oldUri,
                        "name" to rowString(before.row, DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                    ), String(bytes, Charsets.UTF_8),
                )
            }
            "document.edit" -> {
                val args = prepared.command.args as A.RenameDocument
                val oldBytes = readDocument(before.uri)
                val returned = try {
                    DocumentsContract.renameDocument(resolver, before.uri, args.newName)
                } catch (_: Exception) {
                    return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
                } ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
                val after = findDocument(returned.toString())
                    ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val newBytes = readDocument(after.uri)
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("flags:RENAME", "listParent"),
                    mapOf(
                        "oldUri" to oldUri, "returnedUri" to returned.toString(),
                        "listedUri" to after.uri.toString(),
                        "name" to rowString(after.row, DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                        "contentUnchanged" to (oldBytes != null && newBytes != null && oldBytes.contentEquals(newBytes)),
                    ),
                )
            }
            "document.delete" -> {
                val beforeOthers = documentChildren(before.tree).filter {
                    documentUri(before.tree, it).toString() != oldUri
                }
                val deleted = try {
                    DocumentsContract.deleteDocument(resolver, before.uri)
                } catch (_: Exception) {
                    return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
                }
                val afterOthers = documentChildren(before.tree).filter {
                    documentUri(before.tree, it).toString() != oldUri
                }
                val grantValid = resolver.persistedUriPermissions.any { it.uri == before.tree.uri }
                val removed = if (deleted && findDocument(oldUri) == null) listOf(oldUri) else emptyList()
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("flags:DELETE", "listParent"),
                    mapOf(
                        "grantValid" to grantValid, "removedUris" to removed,
                        "othersUnchanged" to (beforeOthers == afterOthers),
                    ),
                )
            }
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported document operation")
        }
    }

    private fun createDocument(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.CreateDocument
        val treeUri = prepared.binding.fields["treeUri"] as? String
            ?: return PhoneCommsDispatchOutcome.Unavailable("Document tree is unresolved")
        val treeDocumentId = prepared.binding.fields["treeDocumentId"] as? String
            ?: return PhoneCommsDispatchOutcome.Unavailable("Document tree is unresolved")
        val tree = DocumentTree(treeUri.toUri(), treeDocumentId)
        if (grantedTrees().none { it.uri == tree.uri && it.documentId == tree.documentId }) {
            return PhoneCommsDispatchOutcome.Unavailable("Document tree grant is not valid")
        }
        val created = try {
            DocumentsContract.createDocument(resolver, tree.uri, args.mime, args.name)
        } catch (_: Exception) {
            return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
        } ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
        val listed = findDocument(created.toString())
            ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val bytes = readDocument(listed.uri) ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("flags:CREATE", "listParent", "openReturnedUri"),
            mapOf(
                "newUri" to created.toString(), "listedUri" to listed.uri.toString(),
                "name" to rowString(listed.row, DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                "mime" to rowString(listed.row, DocumentsContract.Document.COLUMN_MIME_TYPE), "bytes" to bytes.size,
            ),
        )
    }

    private suspend fun readWeightRecords(
        clientRecordId: String? = null,
        metadataId: String? = null,
    ): AndroidOutcome<List<WeightRecord>> {
        val manager = context.getSystemService(HealthConnectManager::class.java)
            ?: return AndroidOutcome.Failure(IllegalStateException("Health Connect is unavailable"))
        val builder = ReadRecordsRequestUsingIds.Builder(WeightRecord::class.java)
        if (clientRecordId != null) builder.addClientRecordId(clientRecordId)
        if (metadataId != null) builder.addId(metadataId)
        val request = builder.build()
        return when (val result = awaitOutcome { executor, receiver ->
            manager.readRecords(request, executor, receiver)
        }) {
            is AndroidOutcome.Success -> AndroidOutcome.Success(result.value.records)
            is AndroidOutcome.Failure -> AndroidOutcome.Failure(result.error)
            AndroidOutcome.Timeout -> AndroidOutcome.Timeout
        }
    }

    private suspend fun insertWeight(record: WeightRecord): AndroidOutcome<InsertRecordsResponse> {
        val manager = context.getSystemService(HealthConnectManager::class.java)
            ?: return AndroidOutcome.Failure(IllegalStateException("Health Connect is unavailable"))
        return awaitOutcome { executor, receiver -> manager.insertRecords(listOf(record), executor, receiver) }
    }

    private suspend fun updateWeight(record: WeightRecord): AndroidOutcome<Void> {
        val manager = context.getSystemService(HealthConnectManager::class.java)
            ?: return AndroidOutcome.Failure(IllegalStateException("Health Connect is unavailable"))
        return awaitOutcome { executor, receiver -> manager.updateRecords(listOf(record), executor, receiver) }
    }

    private suspend fun deleteWeight(metadataId: String): AndroidOutcome<Void> {
        val manager = context.getSystemService(HealthConnectManager::class.java)
            ?: return AndroidOutcome.Failure(IllegalStateException("Health Connect is unavailable"))
        val filter = RecordIdFilter.fromId(WeightRecord::class.java, metadataId)
        return awaitOutcome { executor, receiver -> manager.deleteRecords(listOf(filter), executor, receiver) }
    }

    private fun ownWeights(records: List<WeightRecord>, clientRecordId: String): List<WeightRecord> = records.filter {
        it.metadata.clientRecordId == clientRecordId && it.metadata.dataOrigin.packageName == context.packageName
    }

    private fun weightKg(record: WeightRecord): Int? {
        val kg = record.weight.inGrams / 1000.0
        val rounded = kg.toInt()
        return if (kg == rounded.toDouble()) rounded else null
    }

    private fun healthBinding(record: WeightRecord, clientRecordId: String, newKg: Int? = null): PhoneCommsBinding? {
        val metadataId = record.metadata.id.takeIf { it.isNotBlank() } ?: return null
        val kg = weightKg(record) ?: return null
        val fields = mutableMapOf<String, Any?>(
            "clientRecordId" to clientRecordId, "at" to record.time, "kg" to kg,
            "version" to record.metadata.clientRecordVersion, "lastModified" to record.metadata.lastModifiedTime,
        )
        if (newKg != null) fields["newKg"] = newKg
        return PhoneCommsBinding(recordId = metadataId, fields = fields)
    }

    private fun healthMatches(binding: PhoneCommsBinding, record: WeightRecord): Boolean {
        val clientRecordId = binding.fields["clientRecordId"] as? String ?: return false
        val newKg = binding.fields["newKg"] as? Int
        return healthBinding(record, clientRecordId, newKg) == binding
    }

    private suspend fun resolveHealth(command: PhoneCommand): PhoneCommsResolution {
        val (clientRecordId, newKg) = when (val args = command.args) {
            is A.CreateWeight -> args.name to null
            is A.Weight -> args.name to args.kg
            is A.WeightRecord -> args.name to null
            else -> return PhoneCommsResolution.Unavailable("Health record selector is missing")
        }
        val result = readWeightRecords(clientRecordId = clientRecordId)
        val records = when (result) {
            is AndroidOutcome.Success -> ownWeights(result.value, clientRecordId)
            is AndroidOutcome.Failure -> return PhoneCommsResolution.Unavailable("Health Connect read failed")
            AndroidOutcome.Timeout -> return PhoneCommsResolution.Unavailable("Health Connect read timed out")
        }
        if (command.tool.id == "health.create") {
            if (records.isNotEmpty()) return PhoneCommsResolution.Ambiguous
            val args = command.args as A.CreateWeight
            return Resolved(
                PhoneCommsBinding(
                    fields = mapOf("clientRecordId" to clientRecordId, "at" to args.at, "kg" to args.kg),
                )
            )
        }
        if (records.size != 1) {
            return if (records.isEmpty()) PhoneCommsResolution.Missing else PhoneCommsResolution.Ambiguous
        }
        val binding = healthBinding(records.single(), clientRecordId, newKg)
            ?: return PhoneCommsResolution.Missing
        return Resolved(binding)
    }

    private suspend fun dispatchHealth(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        if (prepared.command.tool.id == "health.create") return createHealth(prepared)
        val metadataId = prepared.binding.recordId
            ?: return PhoneCommsDispatchOutcome.Unavailable("Health metadata ID is unresolved")
        val clientRecordId = prepared.binding.fields["clientRecordId"] as? String
            ?: return PhoneCommsDispatchOutcome.Unavailable("Health client record ID is unresolved")
        val beforeResult = readWeightRecords(metadataId = metadataId)
        val beforeRecords = when (beforeResult) {
            is AndroidOutcome.Success -> ownWeights(beforeResult.value, clientRecordId)
            is AndroidOutcome.Failure -> return PhoneCommsDispatchOutcome.Unavailable("Health Connect read failed")
            AndroidOutcome.Timeout -> return PhoneCommsDispatchOutcome.Unavailable("Health Connect read timed out")
        }
        if (beforeRecords.size != 1) return PhoneCommsDispatchOutcome.Unavailable("Health record disappeared")
        val before = beforeRecords.single()
        if (!healthMatches(prepared.binding, before)) return PhoneCommsDispatchOutcome.Ambiguous
        return when (prepared.command.tool.id) {
            "health.read" -> {
                val kg = weightKg(before) ?: return PhoneCommsDispatchOutcome.Unavailable("Weight is not integral")
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("OutcomeReceiver.onResult", "queryWeight"),
                    mapOf("metadataId" to metadataId, "at" to before.time, "kg" to kg), "$kg kg",
                )
            }
            "health.edit" -> {
                val args = prepared.command.args as A.Weight
                val metadata = Metadata.Builder()
                    .setId(metadataId)
                    .setClientRecordId(clientRecordId)
                    .setClientRecordVersion(before.metadata.clientRecordVersion + 1)
                    .setDataOrigin(DataOrigin.Builder().setPackageName(context.packageName).build())
                    .setRecordingMethod(Metadata.RECORDING_METHOD_MANUAL_ENTRY)
                    .setLastModifiedTime(Instant.now())
                    .build()
                val record = WeightRecord.Builder(metadata, before.time, Mass.fromGrams(args.kg * 1000.0))
                    .setZoneOffset(before.zoneOffset)
                    .build()
                when (val result = updateWeight(record)) {
                    is AndroidOutcome.Success -> Unit
                    is AndroidOutcome.Failure -> return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
                    AndroidOutcome.Timeout -> return PhoneCommsDispatchOutcome.Unavailable("Health update timed out")
                }
                val afterResult = readWeightRecords(metadataId = metadataId)
                val afterRecords = when (afterResult) {
                    is AndroidOutcome.Success -> ownWeights(afterResult.value, clientRecordId)
                    else -> return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                }
                if (afterRecords.size != 1) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                val after = afterRecords.single()
                val kg = weightKg(after) ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("OutcomeReceiver.onResult", "queryUniqueWeight"),
                    mapOf(
                        "metadataId" to metadataId, "at" to after.time, "kg" to kg,
                        "othersUnchanged" to (before.time == after.time &&
                            before.metadata.clientRecordId == after.metadata.clientRecordId &&
                            before.metadata.dataOrigin.packageName == after.metadata.dataOrigin.packageName),
                    ),
                )
            }
            "health.delete" -> {
                val beforeResult = readWeightRecords(clientRecordId = clientRecordId)
                val beforeRecords = when (beforeResult) {
                    is AndroidOutcome.Success -> ownWeights(beforeResult.value, clientRecordId)
                    is AndroidOutcome.Failure -> return PhoneCommsDispatchOutcome.Unavailable("Health Connect read failed")
                    AndroidOutcome.Timeout -> return PhoneCommsDispatchOutcome.Unavailable("Health Connect read timed out")
                }
                val beforeOthers = beforeRecords.filter { it.metadata.id != metadataId }
                when (val result = deleteWeight(metadataId)) {
                    is AndroidOutcome.Success -> Unit
                    is AndroidOutcome.Failure -> return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
                    AndroidOutcome.Timeout -> return PhoneCommsDispatchOutcome.Unavailable("Health delete timed out")
                }
                val afterResult = readWeightRecords(clientRecordId = clientRecordId)
                val afterRecords = when (afterResult) {
                    is AndroidOutcome.Success -> ownWeights(afterResult.value, clientRecordId)
                    else -> return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
                }
                val afterOthers = afterRecords.filter { it.metadata.id != metadataId }
                val removed = if (afterRecords.none { it.metadata.id == metadataId }) listOf(metadataId) else emptyList()
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("OutcomeReceiver.onResult", "queryWeights"),
                    mapOf(
                        "removedMetadataIds" to removed,
                        "othersUnchanged" to (beforeOthers == afterOthers),
                    ),
                )
            }
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported health operation")
        }
    }

    private suspend fun createHealth(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.CreateWeight
        val existingResult = readWeightRecords(clientRecordId = args.name)
        val existing = when (existingResult) {
            is AndroidOutcome.Success -> ownWeights(existingResult.value, args.name)
            is AndroidOutcome.Failure -> return PhoneCommsDispatchOutcome.Unavailable("Health Connect read failed")
            AndroidOutcome.Timeout -> return PhoneCommsDispatchOutcome.Unavailable("Health Connect read timed out")
        }
        if (existing.isNotEmpty()) return PhoneCommsDispatchOutcome.Ambiguous
        val metadata = Metadata.Builder()
            .setClientRecordId(args.name)
            .setClientRecordVersion(1)
            .setDataOrigin(DataOrigin.Builder().setPackageName(context.packageName).build())
            .setRecordingMethod(Metadata.RECORDING_METHOD_MANUAL_ENTRY)
            .build()
        val record = WeightRecord.Builder(metadata, args.at.toInstant(), Mass.fromGrams(args.kg * 1000.0)).build()
        val inserted = when (val result = insertWeight(record)) {
            is AndroidOutcome.Success -> result.value.records.singleOrNull() as? WeightRecord
            is AndroidOutcome.Failure -> return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
            AndroidOutcome.Timeout -> return PhoneCommsDispatchOutcome.Unavailable("Health insert timed out")
        } ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val insertedId = inserted.metadata.id.takeIf { it.isNotBlank() }
            ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val afterResult = readWeightRecords(metadataId = insertedId)
        val afterRecords = when (afterResult) {
            is AndroidOutcome.Success -> ownWeights(afterResult.value, args.name)
            else -> return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        }
        if (afterRecords.size != 1) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val after = afterRecords.single()
        val afterId = after.metadata.id.takeIf { it.isNotBlank() }
            ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        if (afterId != insertedId) return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        val kg = weightKg(after) ?: return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.VERIFY)
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("OutcomeReceiver.onResult", "queryWeight"),
            mapOf(
                "newMetadataId" to insertedId, "metadataId" to afterId, "at" to after.time, "kg" to kg,
            ),
        )
    }

    private fun resolveSms(args: A.Sms): PhoneCommsResolution = smsBinding(args)

    private fun smsBinding(args: A.Sms): PhoneCommsResolution {
        val subscription = try {
            context.getSystemService(SubscriptionManager::class.java)?.getActiveSubscriptionInfo(args.subscriptionId)
        } catch (_: SecurityException) {
            return PhoneCommsResolution.Unavailable("Active SIM subscription is not readable")
        } ?: return PhoneCommsResolution.Missing
        val telephony = context.getSystemService(TelephonyManager::class.java)
            ?: return PhoneCommsResolution.Unavailable("TelephonyManager is unavailable")
        val emergency = try {
            telephony.isEmergencyNumber(args.number)
        } catch (_: SecurityException) {
            return PhoneCommsResolution.Unavailable("Destination emergency classification is unavailable")
        }
        if (emergency) return PhoneCommsResolution.Unavailable("Emergency numbers cannot be sent as ordinary SMS")
        return Resolved(
            PhoneCommsBinding(
                subscriptionId = args.subscriptionId, number = args.number, body = args.text,
                fields = mapOf(
                    "simActive" to true, "emergency" to false, "simSlot" to subscription.simSlotIndex,
                    "version" to fingerprint(args.subscriptionId, subscription.simSlotIndex, args.number, args.text),
                ),
            )
        )
    }

    private suspend fun dispatchSms(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.Sms
        when (val current = smsBinding(args)) {
            is Resolved -> if (current.binding != prepared.binding) return PhoneCommsDispatchOutcome.Ambiguous
            PhoneCommsResolution.Ambiguous -> return PhoneCommsDispatchOutcome.Ambiguous
            PhoneCommsResolution.Missing -> return PhoneCommsDispatchOutcome.Unavailable("SIM subscription disappeared")
            is PhoneCommsResolution.Unavailable -> return PhoneCommsDispatchOutcome.Unavailable(current.reason)
        }
        val defaultManager = context.getSystemService(SmsManager::class.java)
            ?: return PhoneCommsDispatchOutcome.Unavailable("SmsManager is unavailable")
        val parts = try {
            defaultManager.divideMessage(args.text)
        } catch (_: Exception) {
            return PhoneCommsDispatchOutcome.Unavailable("SMS body cannot be divided")
        }
        if (parts.isEmpty() || parts.size > 8) return PhoneCommsDispatchOutcome.Unavailable("Unsupported SMS part count")
        val manager = try {
            defaultManager.createForSubscriptionId(args.subscriptionId)
        } catch (_: Exception) {
            return PhoneCommsDispatchOutcome.Unavailable("Subscription SMS manager is unavailable")
        }
        val messageId = UUID.randomUUID().toString()
        val action = "${context.packageName}.SMS_RECEIPT"
        val expectedParts = parts.indices.map { it + 1 }.toSet()
        val receipts = ConcurrentLinkedQueue<String>()
        val complete = CompletableDeferred<Unit>()
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(receiverContext: Context?, intent: Intent?) {
                if (intent?.action != action || intent.getStringExtra("message") != messageId) return
                val part = intent.getIntExtra("part", -1)
                if (part !in expectedParts) return
                val event = when (intent.getStringExtra("kind")) {
                    "sent" -> if (resultCode == Activity.RESULT_OK) "sent:$part" else "failed:$part"
                    "delivery" -> if (resultCode == Activity.RESULT_OK) "delivered:$part" else "delivery-failed:$part"
                    else -> return
                }
                receipts += event
                if (receiptsComplete(receipts.toList(), expectedParts)) complete.complete(Unit)
            }
        }
        val filter = IntentFilter(action)
        var receiptIntents: List<Pair<PendingIntent, PendingIntent>> = emptyList()
        try {
            registerSmsReceiptReceiver(context, receiver, filter)
            receiptIntents = parts.indices.map { index ->
                val part = index + 1
                val requestCode = messageId.hashCode() * 31 + part
                val sent = PendingIntent.getBroadcast(
                    context, requestCode, receiptIntent(action, messageId, part, "sent"),
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_ONE_SHOT,
                )
                val delivery = PendingIntent.getBroadcast(
                    context, requestCode + 100_000, receiptIntent(action, messageId, part, "delivery"),
                    PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_ONE_SHOT,
                )
                sent to delivery
            }
            var sendFailed = false
            try {
                for ((index, text) in parts.withIndex()) {
                    val (sent, delivery) = receiptIntents[index]
                    manager.sendTextMessage(args.number, null, text, sent, delivery)
                }
            } catch (_: Exception) {
                sendFailed = true
            }
            if (!sendFailed) withTimeoutOrNull(10_000) { complete.await() }
        } catch (_: Exception) {
            return PhoneCommsDispatchOutcome.Unavailable("SMS receipt receiver could not be registered")
        } finally {
            try {
                context.unregisterReceiver(receiver)
            } catch (_: Exception) {
                // The receiver may already have been unregistered by the system.
            }
        }
        val partIntents = receiptIntents.indices.map { index -> "m$messageId:${index + 1}" }
        return observed(
            prepared, ToolResult.Evidence.CALLBACK, receipts.toList(),
            mapOf(
                "number" to args.number, "subscriptionId" to args.subscriptionId,
                "text" to args.text, "partIntents" to partIntents,
            ),
        )
    }

    private fun receiptIntent(action: String, messageId: String, part: Int, kind: String): Intent = Intent(action)
        .setPackage(context.packageName)
        .putExtra("message", messageId)
        .putExtra("part", part)
        .putExtra("kind", kind)

    private fun receiptsComplete(events: List<String>, parts: Set<Int>): Boolean {
        val sent = parts.all { part -> events.contains("sent:$part") || events.contains("failed:$part") }
        val delivery = events.contains("unsupported") || parts.all { part ->
            events.contains("delivered:$part") || events.contains("delivery-failed:$part")
        }
        return sent && delivery
    }






}
internal fun registerSmsReceiptReceiver(
    context: Context,
    receiver: BroadcastReceiver,
    filter: IntentFilter,
) {
    ContextCompat.registerReceiver(
        context, receiver, filter, Manifest.permission.BROADCAST_SMS, null,
        ContextCompat.RECEIVER_NOT_EXPORTED,
    )
}

private fun freezeFields(fields: Map<String, Any?>): Map<String, Any?> {
    val copy = LinkedHashMap<String, Any?>(fields.size)
    for ((key, value) in fields) copy[key] = freezeValue(value)
    return Collections.unmodifiableMap(copy)
}

private fun freezeValue(value: Any?): Any? = when (value) {
    is Map<*, *> -> {
        val copy = LinkedHashMap<Any?, Any?>()
        for ((key, item) in value) copy[key] = freezeValue(item)
        Collections.unmodifiableMap(copy)
    }
    is List<*> -> Collections.unmodifiableList(value.map(::freezeValue))
    else -> value
}
