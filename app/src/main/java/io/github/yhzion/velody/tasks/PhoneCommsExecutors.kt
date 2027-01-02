package io.github.yhzion.velody.tasks

import androidx.annotation.RequiresApi
import androidx.annotation.RequiresPermission
import androidx.core.app.PendingIntentCompat
import androidx.core.content.ContextCompat
import android.Manifest
import android.accounts.AccountManager
import android.app.Activity
import android.app.PendingIntent
import android.app.appfunctions.AppFunctionException
import android.app.appfunctions.AppFunctionManager
import android.app.appfunctions.ExecuteAppFunctionRequest
import android.app.appfunctions.ExecuteAppFunctionResponse
import android.app.appsearch.GenericDocument
import android.app.role.RoleManager
import android.content.BroadcastReceiver
import android.content.ContentProviderOperation
import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.database.Cursor
import android.database.SQLException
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
import android.os.Bundle
import android.os.CancellationSignal
import android.os.OutcomeReceiver
import android.provider.CalendarContract
import android.provider.CalendarContract.Calendars
import android.provider.CalendarContract.Events
import android.provider.CalendarContract.Reminders
import android.provider.ContactsContract
import android.provider.ContactsContract.Contacts
import android.provider.ContactsContract.Data
import android.provider.ContactsContract.RawContacts
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import android.provider.Telephony
import android.telecom.PhoneAccount
import android.telecom.PhoneAccountHandle
import android.telecom.TelecomManager
import android.telephony.PhoneNumberUtils
import android.telephony.SmsManager
import android.telephony.SmsMessage
import android.telephony.SubscriptionManager
import android.telephony.TelephonyManager
import io.github.yhzion.velody.tasks.PhoneArgs as A
import io.github.yhzion.velody.tasks.PhoneCommsResolution.Resolved
import java.io.IOException
import java.time.Instant
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Collections
import java.util.UUID
import java.util.WeakHashMap
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.Executor
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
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
    val phoneAccount: PhoneAccountHandle? = null,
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
    data class Unverified(val stage: ToolResult.Stage) : PhoneCommsDispatchOutcome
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

    suspend fun prepare(command: PhoneCommand, rejected: (ToolResult) -> Unit = {}): PreparedCommsCommand? {
        val failure = when (val resolution = resolve(command)) {
            is PhoneCommsResolution.Resolved -> return PreparedCommsCommand(command, resolution.binding).also { issued[it] = true }
            PhoneCommsResolution.Missing -> ToolResult.Unavailable("Target not found")
            PhoneCommsResolution.Ambiguous -> ToolResult.Ambiguous
            is PhoneCommsResolution.Unavailable -> ToolResult.Unavailable(resolution.reason)
        }
        rejected(failure)
        return null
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
                currentCoroutineContext().ensureActive()
                when (val outcome = backend.dispatch(prepared)) {
                    is PhoneCommsDispatchOutcome.Observed -> verify(prepared, outcome)
                    is PhoneCommsDispatchOutcome.Failed -> ToolResult.Failed(outcome.stage)
                    is PhoneCommsDispatchOutcome.Unverified -> ToolResult.Unverified(outcome.stage)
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
        var failure: ToolResult = ToolResult.Ambiguous
        val token = prepare(command) { failure = it } ?: return failure
        return dispatch(token)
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
        if (receipts.duplicates || receipts.sent.any { it in receipts.sendFailed } ||
            receipts.delivered.any { it in receipts.deliveryFailed } ||
            (receipts.sent + receipts.sendFailed + receipts.delivered + receipts.deliveryFailed).any { it !in expectedParts }
        ) return ToolResult.Unverified(ToolResult.Stage.SEND)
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
                    value["zone"] == binding.fields["zone"] && value["allDay"] is Boolean &&
                    value["allDay"] == binding.fields["allDay"]
            }
            "reminder.read" -> {
                longValue(value["eventId"]) == binding.eventId && binding.eventId != null &&
                    longValue(value["reminderId"]) == binding.reminderId && binding.reminderId != null &&
                    value["method"] == "ALERT" && intValue(value["minutes"]) != null &&
                    intValue(value["minutes"]) == intValue(binding.fields["minutes"])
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
                    value["body"] is String && value["address"] is String && value["date"] != null &&
                    value["body"] == binding.fields["body"] && value["address"] == binding.fields["address"] &&
                    value["date"] == binding.fields["date"]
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
                binding.eventId != null && (longIds(value["tombstones"], binding.eventId) ||
                    longIds(value["removedIds"], binding.eventId)) &&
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

/** Null, incomplete or loading cursors are never evidence of an empty collection. */
private class IncompleteQuery : RuntimeException()

private inline fun <T> providerResult(onFailure: () -> T, operation: () -> T): T = try {
    operation()
} catch (cancelled: CancellationException) {
    throw cancelled
} catch (_: IncompleteQuery) {
    onFailure()
} catch (_: SecurityException) {
    onFailure()
} catch (_: SQLException) {
    onFailure()
} catch (_: IllegalArgumentException) {
    onFailure()
} catch (_: IllegalStateException) {
    onFailure()
} catch (_: UnsupportedOperationException) {
    onFailure()
} catch (_: IOException) {
    onFailure()
}

private const val MAX_DOCUMENT_BYTES = 64 * 1024

internal class AndroidPhoneCommsBackend(
    private val context: Context,
) : PhoneCommsBackend {
    private val resolver: ContentResolver = context.contentResolver

    override suspend fun prepare(command: PhoneCommand): PhoneCommsResolution = providerResult<PhoneCommsResolution>(
        { PhoneCommsResolution.Unavailable("Provider data is unavailable") },
    ) {
        currentCoroutineContext().ensureActive()
        unavailableReason(command.tool.id)?.let { return@providerResult PhoneCommsResolution.Unavailable(it) }
        permissionReason(command.tool.id)?.let { return@providerResult PhoneCommsResolution.Unavailable(it) }
        when (command.tool.id) {
            "emergency.check" -> Resolved(PhoneCommsBinding(number = (command.args as A.Number).number))
            "call.placeCall" -> callBinding(command.args as A.Number)
            "account.visible" -> resolveAccounts()
            "role.held" -> resolveRole(command.args as A.Dialer)
            "function.metadata" -> Resolved(
                PhoneCommsBinding(
                    functionPackage = context.packageName,
                    functionId = (command.args as A.FunctionMetadata).functionId,
                    fields = mapOf("declared" to true),
                )
            )
            "function.execute" -> if (Build.VERSION.SDK_INT >= 36) resolveFunctionExecute(command.args as A.RecordFunction)
                else PhoneCommsResolution.Unavailable("App functions require API 36")
            "instances.read" -> {
                val args = command.args as A.CalendarRange
                Resolved(PhoneCommsBinding(fields = mapOf("start" to args.start, "end" to args.end)))
            }
            "smsInbox.read" -> resolveSmsInbox()
            "phone.sim" -> resolveSim(command.args as A.Sim)
            "phone.subscription" -> resolveSubscriptions()
            "phone.number" -> if (Build.VERSION.SDK_INT >= 33) resolvePhoneNumber(command.args as A.Line)
                else PhoneCommsResolution.Unavailable("Subscription phone numbers require API 33")
            "document.read", "document.create", "document.edit", "document.delete" -> resolveDocument(command)
            "contact.read", "contact.create", "contact.edit", "contact.delete" -> resolveContact(command)
            "event.read", "event.create", "event.edit", "event.delete" -> resolveEvent(command)
            "reminder.read", "reminder.create", "reminder.edit", "reminder.delete" -> resolveReminder(command)
            "health.read", "health.create", "health.edit", "health.delete" ->
                if (Build.VERSION.SDK_INT >= 34) resolveHealth(command)
                else PhoneCommsResolution.Unavailable("Health Connect records require API 34")
            "sms.send" -> resolveSms(command.args as A.Sms)
            else -> PhoneCommsResolution.Unavailable("Unsupported communication operation")
        }
    }

    override suspend fun recheck(prepared: PreparedCommsCommand): PhoneCommsResolution =
        prepare(prepared.command)

    override fun current(prepared: PreparedCommsCommand): Boolean = providerResult({ false }) {
        val command = prepared.command
        val id = command.tool.id
        if (unavailableReason(id) != null || permissionReason(id) != null) return@providerResult false
        fun matches(resolution: PhoneCommsResolution): Boolean =
            (resolution as? Resolved)?.binding == prepared.binding
        when (id) {
            "emergency.check" -> prepared.binding.number == (command.args as A.Number).number
            "call.placeCall" -> matches(callBinding(command.args as A.Number))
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
            "phone.number" -> Build.VERSION.SDK_INT >= 33 && matches(resolvePhoneNumber(command.args as A.Line))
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

    override suspend fun dispatch(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome = providerResult<PhoneCommsDispatchOutcome>(
        { PhoneCommsDispatchOutcome.Unverified(if (prepared.command.tool.mode == PhoneTool.Mode.R) ToolResult.Stage.READ else ToolResult.Stage.VERIFY) },
    ) {
        currentCoroutineContext().ensureActive()
        val id = prepared.command.tool.id
        unavailableReason(id)?.let { return@providerResult PhoneCommsDispatchOutcome.Unavailable(it) }
        permissionReason(id)?.let { return@providerResult PhoneCommsDispatchOutcome.Unavailable(it) }
        when (id) {
            "emergency.check" -> dispatchEmergency(prepared)
            "call.placeCall" -> dispatchCall(prepared)
            "account.visible" -> dispatchAccounts(prepared)
            "role.held" -> dispatchRole(prepared)
            "function.metadata" -> if (Build.VERSION.SDK_INT >= 36) dispatchFunctionMetadata(prepared)
                else PhoneCommsDispatchOutcome.Unavailable("App functions require API 36")
            "function.execute" -> if (Build.VERSION.SDK_INT >= 36) dispatchFunctionExecute(prepared)
                else PhoneCommsDispatchOutcome.Unavailable("App functions require API 36")
            "instances.read" -> dispatchInstances(prepared)
            "smsInbox.read" -> dispatchSmsInbox(prepared)
            "phone.sim" -> dispatchSim(prepared)
            "phone.subscription" -> dispatchSubscriptions(prepared)
            "phone.number" -> if (Build.VERSION.SDK_INT >= 33) dispatchPhoneNumber(prepared)
                else PhoneCommsDispatchOutcome.Unavailable("Subscription phone numbers require API 33")
            "document.read", "document.create", "document.edit", "document.delete" -> dispatchDocument(prepared)
            "contact.read", "contact.create", "contact.edit", "contact.delete" -> dispatchContact(prepared)
            "event.read", "event.create", "event.edit", "event.delete" -> dispatchEvent(prepared)
            "reminder.read", "reminder.create", "reminder.edit", "reminder.delete" -> dispatchReminder(prepared)
            "health.read", "health.create", "health.edit", "health.delete" ->
                if (Build.VERSION.SDK_INT >= 34) dispatchHealth(prepared)
                else PhoneCommsDispatchOutcome.Unavailable("Health Connect records require API 34")
            "sms.send" -> dispatchSms(prepared)
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported communication operation")
        }
    }

    private fun unavailableReason(id: String): String? = when {
        id.startsWith("provider.") -> "No preconfigured provider contract is bound to this command"
        id == "account.add" || id == "account.change" || id == "account.remove" ->
            "Account mutation requires an installed own authenticator signature"
        else -> null
    }

    private fun permissionReason(id: String): String? = when {
        id == "call.placeCall" -> missingPermission(Manifest.permission.CALL_PHONE)
            ?: missingPermission(Manifest.permission.READ_PHONE_STATE)
        id.startsWith("contact.") -> missingPermission(Manifest.permission.READ_CONTACTS)
            ?: if (id != "contact.read") missingPermission(Manifest.permission.WRITE_CONTACTS) else null
        id.startsWith("event.") || id.startsWith("reminder.") || id == "instances.read" ->
            missingPermission(Manifest.permission.READ_CALENDAR)
                ?: if (id == "instances.read" || id.endsWith(".read")) null
                else missingPermission(Manifest.permission.WRITE_CALENDAR)
        id == "smsInbox.read" -> missingPermission(Manifest.permission.READ_SMS)
        id == "sms.send" -> missingPermission(Manifest.permission.SEND_SMS)
            ?: missingPermission(Manifest.permission.READ_PHONE_STATE)
        id == "phone.sim" || id == "phone.subscription" -> missingPermission(Manifest.permission.READ_PHONE_STATE)
        id == "phone.number" -> when {
            Build.VERSION.SDK_INT < 33 -> "Subscription phone numbers require API 33"
            hasAnyPermission(
                Manifest.permission.READ_PHONE_NUMBERS, "android.permission.READ_PRIVILEGED_PHONE_STATE",
            ) -> null
            else -> "READ_PHONE_NUMBERS or READ_PRIVILEGED_PHONE_STATE is required"
        }
        id.startsWith("health.") -> healthPermissionReason(id)
        id.startsWith("function.") && Build.VERSION.SDK_INT < 36 -> "App functions require API 36"
        id.startsWith("function.") && Build.VERSION.SDK_INT >= 36 && context.getSystemService(AppFunctionManager::class.java) == null ->
            "AppFunctionManager is unavailable"
        id == "function.execute" && Build.VERSION.SDK_INT >= 36 -> missingPermission(Manifest.permission.EXECUTE_APP_FUNCTIONS)
        else -> null
    }

    private fun healthPermissionReason(id: String): String? {
        if (Build.VERSION.SDK_INT < 34) return "Health Connect records require API 34"
        return when {
            context.getSystemService(HealthConnectManager::class.java) == null -> "Health Connect is unavailable"
            !hasPermission(HealthPermissions.READ_WEIGHT) -> "Health Connect read permission is not granted"
            id != "health.read" && !hasPermission(HealthPermissions.WRITE_WEIGHT) ->
                "Health Connect write permission is not granted"
            else -> null
        }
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

    @RequiresApi(36)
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

    @RequiresApi(36)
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

    @RequiresApi(36)
    private suspend fun functionEnabled(functionId: String): Boolean? {
        val manager = context.getSystemService(AppFunctionManager::class.java) ?: return null
        return when (val result = functionEnabledOutcome(manager, functionId)) {
            is AndroidOutcome.Success -> result.value
            else -> null
        }
    }

    @RequiresApi(36)
    private suspend fun functionEnabledOutcome(
        manager: AppFunctionManager,
        functionId: String,
    ): AndroidOutcome<Boolean> = awaitOutcome { executor, receiver ->
        manager.isAppFunctionEnabled(functionId, executor, receiver)
    }

    @RequiresApi(36)
    private suspend fun dispatchFunctionExecute(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.RecordFunction
        val manager = context.getSystemService(AppFunctionManager::class.java)
            ?: return PhoneCommsDispatchOutcome.Unavailable("AppFunctionManager is unavailable")
        if (functionEnabled(args.functionId) != true) {
            return PhoneCommsDispatchOutcome.Unavailable("Declared app function is not enabled")
        }
        val parameters = GenericDocument.Builder<GenericDocument.Builder<*>>(
            "record", UUID.randomUUID().toString(), "record/v1",
        ).setPropertyString("title", args.title).build()
        val request = ExecuteAppFunctionRequest.Builder(context.packageName, args.functionId)
            .setParameters(parameters)
            .build()
        if (context.checkSelfPermission(Manifest.permission.EXECUTE_APP_FUNCTIONS) != PackageManager.PERMISSION_GRANTED) {
            return PhoneCommsDispatchOutcome.Unavailable("App function execution is not authorized")
        }
        val signal = CancellationSignal()
        return when (val result = awaitOutcome<ExecuteAppFunctionResponse, AppFunctionException>(signal) { executor, receiver ->
            manager.executeAppFunction(request, executor, signal, receiver)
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
        val binding = smsBinding(row) ?: return PhoneCommsResolution.Unavailable("Latest SMS row is incomplete")
        return Resolved(binding)
    }

    private fun dispatchSmsInbox(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val row = latestSmsRow() ?: return PhoneCommsDispatchOutcome.Unavailable("Latest SMS row disappeared")
        if (smsBinding(row) != prepared.binding) return PhoneCommsDispatchOutcome.Ambiguous
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("query"),
            mapOf("rowCount" to 1, "body" to rowString(row, "body"), "address" to rowString(row, "address"), "date" to row["date"]),
            rowString(row, "body"),
        )
    }

    private fun latestSmsRow(): Map<String, Any?>? {
        val projection = arrayOf(
            Telephony.Sms._ID, Telephony.Sms.ADDRESS, Telephony.Sms.BODY, Telephony.Sms.DATE, Telephony.Sms.SUBSCRIPTION_ID,
        )
        val options = Bundle().apply {
            putString(ContentResolver.QUERY_ARG_SQL_SORT_ORDER, "${Telephony.Sms.DATE} DESC, ${Telephony.Sms._ID} DESC")
            putInt(ContentResolver.QUERY_ARG_LIMIT, A.LatestSms.limit)
        }
        // Providers may ignore QUERY_ARG_LIMIT. Never visit or materialize the rest of the inbox.
        return readRows(resolver.query(Telephony.Sms.Inbox.CONTENT_URI, projection, options, null), projection, 1).singleOrNull()
    }

    private fun smsBinding(row: Map<String, Any?>): PhoneCommsBinding? {
        val id = rowLong(row, Telephony.Sms._ID) ?: return null
        val date = rowLong(row, Telephony.Sms.DATE) ?: return null
        val address = rowString(row, Telephony.Sms.ADDRESS) ?: return null
        val body = rowString(row, Telephony.Sms.BODY) ?: return null
        return PhoneCommsBinding(
            subscriptionId = rowInt(row, Telephony.Sms.SUBSCRIPTION_ID),
            fields = mapOf("smsId" to id, "date" to date, "address" to address, "body" to body),
        )
    }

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

    @RequiresPermission(value = Manifest.permission.READ_PHONE_STATE, conditional = true)
    private fun subscriptionSnapshot(): List<Map<String, Any>>? {
        val manager = context.getSystemService(SubscriptionManager::class.java) ?: return null
        if (context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) != PackageManager.PERMISSION_GRANTED) return null
        return try {
            manager.activeSubscriptionInfoList?.map { info ->
                mapOf<String, Any>("id" to info.subscriptionId, "slot" to info.simSlotIndex)
            }
        } catch (_: SecurityException) {
            null
        }
    }

    @RequiresApi(33)
    @RequiresPermission(anyOf = [Manifest.permission.READ_PHONE_NUMBERS, "android.permission.READ_PRIVILEGED_PHONE_STATE"], conditional = true)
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

    @RequiresApi(33)
    @RequiresPermission(anyOf = [Manifest.permission.READ_PHONE_NUMBERS, "android.permission.READ_PRIVILEGED_PHONE_STATE"], conditional = true)
    private fun dispatchPhoneNumber(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.Line
        val manager = context.getSystemService(SubscriptionManager::class.java)
            ?: return PhoneCommsDispatchOutcome.Unavailable("SubscriptionManager is unavailable")
        return try {
            val number = manager.getPhoneNumber(args.subscriptionId)
            if (number.isNullOrBlank()) return PhoneCommsDispatchOutcome.Unavailable("Carrier phone number is empty")
            if (number != prepared.binding.number) return PhoneCommsDispatchOutcome.Ambiguous
            observed(
                prepared, ToolResult.Evidence.READBACK, listOf("getPhoneNumber"),
                mapOf("subscriptionId" to args.subscriptionId, "number" to number), number,
            )
        } catch (_: SecurityException) {
            PhoneCommsDispatchOutcome.Unavailable("Carrier phone number is not readable")
        }
    }

    @RequiresPermission(value = Manifest.permission.READ_PHONE_STATE, conditional = true)
    private fun callBinding(args: A.Number): PhoneCommsResolution {
        if (context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) != PackageManager.PERMISSION_GRANTED) {
            return PhoneCommsResolution.Unavailable("Active phone account is not readable")
        }
        if (!PhoneCommandParser.ordinaryNumber(args.number)) {
            return PhoneCommsResolution.Unavailable("Short and service codes are not ordinary calls")
        }
        val telecom = context.getSystemService(TelecomManager::class.java) ?: return PhoneCommsResolution.Missing
        val phone = context.getSystemService(TelephonyManager::class.java) ?: return PhoneCommsResolution.Missing
        if (telecom.isInCall || phone.isEmergencyNumber(args.number)) {
            return PhoneCommsResolution.Unavailable("An existing call or emergency destination prevents dialing")
        }
        val accounts = telecom.callCapablePhoneAccounts
        val handle = telecom.getDefaultOutgoingPhoneAccount(PhoneAccount.SCHEME_TEL)
            ?: accounts.singleOrNull() ?: return PhoneCommsResolution.Ambiguous
        if (handle.userHandle != android.os.Process.myUserHandle() || handle !in accounts) return PhoneCommsResolution.Missing
        val account = telecom.getPhoneAccount(handle) ?: return PhoneCommsResolution.Missing
        if (account.accountHandle != handle || !account.isEnabled || !account.supportsUriScheme(PhoneAccount.SCHEME_TEL) ||
            !account.hasCapabilities(PhoneAccount.CAPABILITY_SIM_SUBSCRIPTION or PhoneAccount.CAPABILITY_CALL_PROVIDER)
        ) return PhoneCommsResolution.Unavailable("The outgoing account is not an enabled SIM call provider")
        val id = phone.getSubscriptionId(handle)
        if (!SubscriptionManager.isUsableSubscriptionId(id)) return PhoneCommsResolution.Missing
        val subscription = context.getSystemService(SubscriptionManager::class.java)?.getActiveSubscriptionInfo(id)
            ?: return PhoneCommsResolution.Missing
        if (subscription.subscriptionId != id || subscription.simSlotIndex < 0) return PhoneCommsResolution.Missing
        return Resolved(PhoneCommsBinding(phoneAccount = handle, subscriptionId = id,
            simSlot = subscription.simSlotIndex, number = args.number))
    }

    @RequiresPermission(value = Manifest.permission.CALL_PHONE, conditional = true)
    private suspend fun dispatchCall(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val telecom = context.getSystemService(TelecomManager::class.java) ?: return PhoneCommsDispatchOutcome.Ambiguous
        val args = prepared.command.args as A.Number
        val handle = prepared.binding.phoneAccount ?: return PhoneCommsDispatchOutcome.Ambiguous
        val address = Uri.fromParts(PhoneAccount.SCHEME_TEL, args.number, null)
        val extras = Bundle().apply { putParcelable(TelecomManager.EXTRA_PHONE_ACCOUNT_HANDLE, handle) }
        if ((callBinding(args) as? Resolved)?.binding != prepared.binding) return PhoneCommsDispatchOutcome.Ambiguous
        if (context.checkSelfPermission(Manifest.permission.CALL_PHONE) != PackageManager.PERMISSION_GRANTED) {
            return PhoneCommsDispatchOutcome.Unavailable("CALL_PHONE is not granted")
        }
        currentCoroutineContext().ensureActive()
        telecom.placeCall(address, extras)
        // A successful submission is not an ACTIVE callback from the dialer's InCallService.
        return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.CONNECTION)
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
        val projection = arrayOf(Events._ID, CalendarContract.Instances.EVENT_ID, Events.CALENDAR_ID,
            Events.TITLE, CalendarContract.Instances.BEGIN, CalendarContract.Instances.END, Events.EVENT_TIMEZONE, Events.ALL_DAY)
        val rows = readRows(
            CalendarContract.Instances.query(
                resolver, projection,
                args.start.toInstant().toEpochMilli(), args.end.toInstant().toEpochMilli(),
            ), projection,
        )
        if (rows.isNotEmpty()) {
            val readable = calendars().filter { accessible(it, Calendars.CAL_ACCESS_READ) }.mapNotNull { it[Calendars._ID] }.toSet()
            if (rows.any { it[Events.CALENDAR_ID] !in readable }) return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.READ)
        }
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
    ): List<Map<String, Any?>> = readRows(resolver.query(uri, projection, selection, selectionArgs, sortOrder), projection)

    private fun readRows(cursor: Cursor?, projection: Array<String>, limit: Int = Int.MAX_VALUE): List<Map<String, Any?>> {
        if (cursor == null) throw IncompleteQuery()
        return cursor.use { current ->
            val extras = current.extras ?: throw IncompleteQuery()
            if (extras.getBoolean(DocumentsContract.EXTRA_LOADING) || extras.getString(DocumentsContract.EXTRA_ERROR) != null) {
                throw IncompleteQuery()
            }
            val indices = IntArray(projection.size) { current.getColumnIndexOrThrow(projection[it]) }
            val rows = mutableListOf<Map<String, Any?>>()
            while (rows.size < limit && current.moveToNext()) {
                val row = LinkedHashMap<String, Any?>()
                for (column in projection.indices) {
                    val index = indices[column]
                    val value = when (current.getType(index)) {
                        Cursor.FIELD_TYPE_NULL -> null
                        Cursor.FIELD_TYPE_INTEGER -> current.getLong(index)
                        Cursor.FIELD_TYPE_FLOAT -> current.getDouble(index)
                        Cursor.FIELD_TYPE_BLOB -> throw IncompleteQuery()
                        else -> current.getString(index)
                    }
                    row[projection[column]] = value
                }
                rows += row
            }
            if (rows.size < limit && (rows.size != current.count ||
                    extras.getInt(ContentResolver.EXTRA_TOTAL_COUNT, -1) > rows.size)
            ) throw IncompleteQuery()
            rows
        }
    }

    private fun single(rows: List<Map<String, Any?>>): PhoneCommsResolution? = when (rows.size) {
        0 -> PhoneCommsResolution.Missing
        1 -> null
        else -> PhoneCommsResolution.Ambiguous
    }

    private fun rowLong(row: Map<String, Any?>, key: String): Long? = row[key] as? Long

    private fun rowInt(row: Map<String, Any?>, key: String): Int? =
        rowLong(row, key)?.takeIf { it in Int.MIN_VALUE..Int.MAX_VALUE }?.toInt()

    private fun rowString(row: Map<String, Any?>, key: String): String? = row[key] as? String

    private fun rowBoolean(row: Map<String, Any?>, key: String): Boolean? = when (rowLong(row, key)) {
        0L -> false
        1L -> true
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

    @RequiresApi(31)
    private suspend fun <R, E : Throwable> awaitOutcome(
        signal: CancellationSignal? = null,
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
            continuation.invokeOnCancellation {
                finished = true
                signal?.cancel()
            }
            try {
                continuation.context.ensureActive()
                call(context.mainExecutor, receiver)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: RuntimeException) {
                if (!finished && continuation.isActive) {
                    finished = true
                    continuation.resume(AndroidOutcome.Failure(error))
                }
            }
        }
    } ?: AndroidOutcome.Timeout

    private fun insertedId(uri: Uri?, collection: Uri): Long? {
        val id = uri?.lastPathSegment?.toLongOrNull() ?: return null
        return id.takeIf { it > 0 && uri == ContentUris.withAppendedId(collection, it) }
    }

    private val nameMime = ContactsContract.CommonDataKinds.StructuredName.CONTENT_ITEM_TYPE
    private val nameColumns = arrayOf(
        Data._ID, Data.RAW_CONTACT_ID, Data.CONTACT_ID, Data.DATA_VERSION, Data.DATA1, Data.MIMETYPE, Data.IS_READ_ONLY,
    )

    private fun nameRows(name: String) = query(
        Data.CONTENT_URI, nameColumns, "mimetype=? AND data1=?", arrayOf(nameMime, name),
    )

    private fun aggregateRows(column: String, value: String) = query(
        Contacts.CONTENT_URI, arrayOf(Contacts._ID, Contacts.DISPLAY_NAME_PRIMARY), "$column=?", arrayOf(value),
    )

    private fun nameTaken(name: String): Boolean = nameRows(name).isNotEmpty() ||
        aggregateRows(Contacts.DISPLAY_NAME_PRIMARY, name).isNotEmpty()

    private fun resolveContact(command: PhoneCommand): PhoneCommsResolution {
        val name = when (val args = command.args) {
            is A.Contact -> args.displayName
            is A.RenameContact -> args.displayName
            else -> return PhoneCommsResolution.Unavailable("Contact selector is missing")
        }
        if (command.tool.id == "contact.create") {
            // On newer providers a null account can be redirected to the user's cloud default.
            if (Build.VERSION.SDK_INT >= 36) {
                val default = RawContacts.DefaultAccount.getDefaultAccountForNewContacts(resolver)
                if (default.state != RawContacts.DefaultAccount.DefaultAccountAndState.DEFAULT_ACCOUNT_STATE_LOCAL) {
                    return PhoneCommsResolution.Unavailable("No local contact default is selected")
                }
            }
            if (nameTaken(name)) return PhoneCommsResolution.Ambiguous
            return Resolved(PhoneCommsBinding(fields = mapOf("displayName" to name, "contactAccount" to "local")))
        }
        if (command.args is A.RenameContact && nameTaken(command.args.newDisplayName)) return PhoneCommsResolution.Ambiguous
        return resolveName(name, command.tool.mode == PhoneTool.Mode.W)
    }

    private fun resolveName(name: String, writing: Boolean): PhoneCommsResolution {
        val named = nameRows(name)
        single(named)?.let { return it }
        val data = named.single()
        val rawId = rowLong(data, Data.RAW_CONTACT_ID) ?: throw IncompleteQuery()
        val dataId = rowLong(data, Data._ID) ?: throw IncompleteQuery()
        val aggregateId = rowLong(data, Data.CONTACT_ID) ?: throw IncompleteQuery()
        val version = rowLong(data, Data.DATA_VERSION) ?: throw IncompleteQuery()
        if (data[Data.DATA1] != name || data[Data.MIMETYPE] != nameMime ||
            query(Data.CONTENT_URI, nameColumns, "raw_contact_id=? AND mimetype=?", arrayOf(rawId.toString(), nameMime))
                .singleOrNull() != data
        ) return PhoneCommsResolution.Ambiguous
        val raw = query(
            RawContacts.CONTENT_URI,
            arrayOf(RawContacts._ID, RawContacts.CONTACT_ID, RawContacts.ACCOUNT_NAME, RawContacts.ACCOUNT_TYPE,
                RawContacts.VERSION, RawContacts.DELETED, RawContacts.RAW_CONTACT_IS_READ_ONLY),
            "_id=?", arrayOf(rawId.toString()),
        ).singleOrNull() ?: return PhoneCommsResolution.Missing
        if (raw[RawContacts._ID] != rawId || raw[RawContacts.CONTACT_ID] != aggregateId ||
            rowBoolean(raw, RawContacts.DELETED) != false
        ) return PhoneCommsResolution.Ambiguous
        if (writing && (rowBoolean(raw, RawContacts.RAW_CONTACT_IS_READ_ONLY) != false ||
                rowBoolean(data, Data.IS_READ_ONLY) != false)
        ) return PhoneCommsResolution.Unavailable("Contact is read-only")
        val aggregate = aggregateRows(Contacts.DISPLAY_NAME_PRIMARY, name).singleOrNull()
        if (aggregate == null || aggregate[Contacts._ID] != aggregateId || aggregate[Contacts.DISPLAY_NAME_PRIMARY] != name) {
            return PhoneCommsResolution.Ambiguous
        }
        return Resolved(PhoneCommsBinding(
            rawContactId = rawId, version = version,
            accountName = rowString(raw, RawContacts.ACCOUNT_NAME), accountType = rowString(raw, RawContacts.ACCOUNT_TYPE),
            fields = mapOf(
                "dataId" to dataId, "aggregateId" to aggregateId, "displayName" to data[Data.DATA1],
                "rawVersion" to (rowLong(raw, RawContacts.VERSION) ?: throw IncompleteQuery()),
            ),
        ))
    }

    private fun otherData(rawId: Long, dataId: Long) = query(
        Data.CONTENT_URI, arrayOf(Data._ID, Data.RAW_CONTACT_ID, Data.CONTACT_ID, Data.MIMETYPE, Data.DATA_VERSION),
        "raw_contact_id=? AND _id<>?", arrayOf(rawId.toString(), dataId.toString()), Data._ID,
    )

    private fun otherRawContacts(rawId: Long) = query(
        RawContacts.CONTENT_URI, arrayOf(RawContacts._ID, RawContacts.CONTACT_ID, RawContacts.VERSION),
        "_id<>? AND deleted=0", arrayOf(rawId.toString()), RawContacts._ID,
    )

    private suspend fun dispatchContact(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val command = prepared.command
        if (command.tool.id == "contact.create") return createContact(prepared)
        val binding = prepared.binding
        val rawId = binding.rawContactId ?: return PhoneCommsDispatchOutcome.Ambiguous
        val dataId = binding.fields["dataId"] as? Long ?: return PhoneCommsDispatchOutcome.Ambiguous
        val aggregateId = binding.fields["aggregateId"] as? Long ?: return PhoneCommsDispatchOutcome.Ambiguous
        val others = if (command.tool.mode == PhoneTool.Mode.W) otherRawContacts(rawId) else emptyList()
        val beforeData = if (command.tool.id == "contact.edit") otherData(rawId, dataId) else emptyList()
        val live = (resolveContact(command) as? Resolved)?.binding ?: return PhoneCommsDispatchOutcome.Ambiguous
        if (live != binding) return PhoneCommsDispatchOutcome.Ambiguous
        return when (command.tool.id) {
            "contact.read" -> observed(
                prepared, ToolResult.Evidence.READBACK, listOf("queryRaw", "queryData", "queryAggregate"),
                mapOf("rawContactId" to live.rawContactId, "structuredName" to live.fields["displayName"],
                    "aggregateId" to live.fields["aggregateId"]), live.fields["displayName"] as? String,
            )
            "contact.edit" -> {
                val args = command.args as A.RenameContact
                val values = ContentValues().apply { put(Data.DATA1, args.newDisplayName) }
                currentCoroutineContext().ensureActive()
                val changed = resolver.update(
                    Data.CONTENT_URI, values, "_id=? AND raw_contact_id=? AND data_version=? AND mimetype=? AND data1=?",
                    arrayOf(dataId.toString(), rawId.toString(), binding.version.toString(), nameMime, args.displayName),
                )
                if (changed != 1) return PhoneCommsDispatchOutcome.Ambiguous
                val after = (resolveName(args.newDisplayName, writing = true) as? Resolved)?.binding
                    ?: return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
                val unchanged = after.fields["dataId"] == dataId && after.accountName == live.accountName &&
                    after.accountType == live.accountType && beforeData == otherData(rawId, dataId) &&
                    others == otherRawContacts(rawId) && !nameTaken(args.displayName)
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("queryRaw", "queryUniqueWritableData", "queryAggregate"),
                    mapOf("rawId" to after.rawContactId, "dataId" to after.fields["dataId"],
                        "structuredName" to after.fields["displayName"], "aggregateId" to after.fields["aggregateId"],
                        "othersUnchanged" to unchanged),
                )
            }
            "contact.delete" -> {
                currentCoroutineContext().ensureActive()
                val changed = resolver.delete(
                    RawContacts.CONTENT_URI, "_id=? AND contact_id=? AND version=? AND deleted=0",
                    arrayOf(rawId.toString(), aggregateId.toString(), binding.fields["rawVersion"].toString()),
                )
                if (changed != 1) return PhoneCommsDispatchOutcome.Ambiguous
                val remaining = query(RawContacts.CONTENT_URI, arrayOf(RawContacts._ID, RawContacts.DELETED),
                    "_id=?", arrayOf(rawId.toString()))
                val removed = remaining.isEmpty() || remaining.singleOrNull()?.let {
                    it[RawContacts._ID] == rawId && rowBoolean(it, RawContacts.DELETED) == true
                } == true
                val after = otherRawContacts(rawId)
                val aggregate = aggregateRows(Contacts._ID, aggregateId.toString())
                // Deleting the last constituent removes the aggregate. A linked sibling must retain it.
                val aggregateCorrect = if (others.any { it[RawContacts.CONTACT_ID] == aggregateId }) {
                    aggregate.singleOrNull()?.get(Contacts._ID) == aggregateId
                } else aggregate.isEmpty()
                observed(
                    prepared, ToolResult.Evidence.READBACK, listOf("queryRaw", "queryAggregate"),
                    mapOf("removedRawIds" to if (removed) listOf(rawId) else emptyList(),
                        "othersUnchanged" to (others == after && aggregateCorrect)),
                )
            }
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported contact operation")
        }
    }

    private suspend fun createContact(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val args = prepared.command.args as A.Contact
        if ((resolveContact(prepared.command) as? Resolved)?.binding != prepared.binding) return PhoneCommsDispatchOutcome.Ambiguous
        val operations = arrayListOf(
            ContentProviderOperation.newInsert(RawContacts.CONTENT_URI)
                .withValue(RawContacts.ACCOUNT_NAME, null).withValue(RawContacts.ACCOUNT_TYPE, null).build(),
            ContentProviderOperation.newInsert(Data.CONTENT_URI)
                .withValueBackReference(Data.RAW_CONTACT_ID, 0)
                .withValue(Data.MIMETYPE, nameMime).withValue(Data.DATA1, args.displayName).build(),
        )
        currentCoroutineContext().ensureActive()
        val results = try {
            resolver.applyBatch(ContactsContract.AUTHORITY, operations)
        } catch (_: android.content.OperationApplicationException) {
            return PhoneCommsDispatchOutcome.Failed(ToolResult.Stage.DISPATCH)
        } catch (_: android.os.RemoteException) {
            return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.DISPATCH)
        }
        val rawId = insertedId(results.getOrNull(0)?.uri, RawContacts.CONTENT_URI)
        val dataId = insertedId(results.getOrNull(1)?.uri, Data.CONTENT_URI)
        val after = (resolveName(args.displayName, writing = false) as? Resolved)?.binding
        if (rawId == null || dataId == null || after == null || after.rawContactId != rawId || after.fields["dataId"] != dataId ||
            after.accountName != null || after.accountType != null
        ) return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
        return observed(
            prepared, ToolResult.Evidence.READBACK, listOf("batchInsert", "queryRaw", "queryData", "queryAggregate"),
            mapOf("newRawId" to rawId, "linkedDataId" to dataId, "structuredName" to after.fields["displayName"],
                "aggregateId" to after.fields["aggregateId"]),
        )
    }

    private fun calendars(reminderPolicy: Boolean = false): List<Map<String, Any?>> {
        val columns = arrayOf(Calendars._ID, Calendars.ACCOUNT_NAME, Calendars.ACCOUNT_TYPE,
            Calendars.CALENDAR_ACCESS_LEVEL, Calendars.SYNC_EVENTS, Calendars.VISIBLE)
        return query(Calendars.CONTENT_URI, if (reminderPolicy) {
            columns + arrayOf(Calendars.ALLOWED_REMINDERS, Calendars.MAX_REMINDERS)
        } else columns)
    }

    private fun accessible(calendar: Map<String, Any?>, minimum: Int): Boolean {
        val access = rowInt(calendar, Calendars.CALENDAR_ACCESS_LEVEL) ?: return false
        if (access < minimum || rowBoolean(calendar, Calendars.VISIBLE) != true ||
            rowBoolean(calendar, Calendars.SYNC_EVENTS) != true
        ) return false
        return when (access) {
            Calendars.CAL_ACCESS_READ, Calendars.CAL_ACCESS_RESPOND, Calendars.CAL_ACCESS_OVERRIDE,
            Calendars.CAL_ACCESS_CONTRIBUTOR, Calendars.CAL_ACCESS_EDITOR, Calendars.CAL_ACCESS_OWNER,
            Calendars.CAL_ACCESS_ROOT -> true
            else -> false
        }
    }

    private fun eventRows(column: String? = null, value: String? = null) = query(
        Events.CONTENT_URI,
        arrayOf(Events._ID, Events.CALENDAR_ID, Events.TITLE, Events.DTSTART, Events.DTEND,
            Events.EVENT_TIMEZONE, Events.ALL_DAY, Events.DELETED),
        column?.let { "$it=?" }, value?.let { arrayOf(it) }, Events._ID,
    )

    private fun activeEvents(title: String) = eventRows(Events.TITLE, title).filter {
        if (it[Events.TITLE] != title) throw IncompleteQuery()
        !(rowBoolean(it, Events.DELETED) ?: throw IncompleteQuery())
    }

    private fun eventBinding(row: Map<String, Any?>): PhoneCommsBinding? {
        val eventId = rowLong(row, Events._ID) ?: return null
        val calendarId = rowLong(row, Events.CALENDAR_ID) ?: return null
        val zone = rowString(row, Events.EVENT_TIMEZONE) ?: return null
        val start = zoned(rowLong(row, Events.DTSTART), zone) ?: return null
        val end = zoned(rowLong(row, Events.DTEND), zone) ?: return null
        val allDay = rowBoolean(row, Events.ALL_DAY) ?: return null
        if (rowBoolean(row, Events.DELETED) != false || !end.isAfter(start)) return null
        return PhoneCommsBinding(
            eventId = eventId, calendarId = calendarId, version = fingerprint(row),
            fields = mapOf("title" to rowString(row, Events.TITLE), "start" to start, "end" to end,
                "zone" to zone, "allDay" to allDay),
        )
    }

    private fun zoned(millis: Long?, zone: String): ZonedDateTime? {
        if (millis == null) return null
        return try {
            Instant.ofEpochMilli(millis).atZone(ZoneId.of(zone))
        } catch (_: java.time.DateTimeException) {
            null
        }
    }

    private fun resolveEvent(command: PhoneCommand): PhoneCommsResolution {
        if (command.args is A.CreateEvent) {
            val args = command.args
            if (!args.end.isAfter(args.start) || args.start.zone != args.end.zone) return PhoneCommsResolution.Ambiguous
            val writable = calendars().filter { accessible(it, Calendars.CAL_ACCESS_CONTRIBUTOR) }
            single(writable)?.let { return it }
            if (activeEvents(args.title).isNotEmpty()) return PhoneCommsResolution.Ambiguous
            val calendar = writable.single()
            return Resolved(PhoneCommsBinding(calendarId = rowLong(calendar, Calendars._ID) ?: throw IncompleteQuery(),
                fields = mapOf("calendar" to calendar)))
        }
        val title = when (val args = command.args) {
            is A.Event -> args.title
            is A.RenameEvent -> {
                if (activeEvents(args.newTitle).isNotEmpty()) return PhoneCommsResolution.Ambiguous
                args.title
            }
            else -> return PhoneCommsResolution.Unavailable("Event selector is missing")
        }
        val rows = activeEvents(title)
        single(rows)?.let { return it }
        val binding = eventBinding(rows.single()) ?: return PhoneCommsResolution.Missing
        val calendar = calendars().singleOrNull { it[Calendars._ID] == binding.calendarId }
            ?: return PhoneCommsResolution.Missing
        val minimum = if (command.tool.mode == PhoneTool.Mode.W) Calendars.CAL_ACCESS_EDITOR else Calendars.CAL_ACCESS_READ
        if (!accessible(calendar, minimum)) return PhoneCommsResolution.Unavailable("Calendar access is insufficient")
        return Resolved(binding.copy(fields = binding.fields + ("calendar" to calendar)))
    }

    private suspend fun dispatchEvent(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val command = prepared.command
        val before = prepared.binding
        val calendarId = before.calendarId ?: return PhoneCommsDispatchOutcome.Ambiguous
        val others = if (command.tool.mode == PhoneTool.Mode.W && before.eventId != null) {
            eventRows().filter { it[Events._ID] != before.eventId }
        } else emptyList()
        val live = (resolveEvent(command) as? Resolved)?.binding ?: return PhoneCommsDispatchOutcome.Ambiguous
        if (live != before) return PhoneCommsDispatchOutcome.Ambiguous
        if (command.args is A.CreateEvent) {
            val args = command.args
            val values = ContentValues().apply {
                put(Events.CALENDAR_ID, calendarId)
                put(Events.TITLE, args.title)
                put(Events.DTSTART, args.start.toInstant().toEpochMilli())
                put(Events.DTEND, args.end.toInstant().toEpochMilli())
                put(Events.EVENT_TIMEZONE, args.start.zone.id)
                put(Events.ALL_DAY, 0)
            }
            currentCoroutineContext().ensureActive()
            val uri = resolver.insert(Events.CONTENT_URI, values)
            val id = insertedId(uri, Events.CONTENT_URI) ?: return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.DISPATCH)
            val after = activeEvents(args.title).singleOrNull()?.let(::eventBinding)
            if (after == null || after.eventId != id) return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
            return observed(prepared, ToolResult.Evidence.READBACK, listOf("queryEvent"),
                after.fields + mapOf("newId" to after.eventId, "calendarId" to after.calendarId))
        }
        val eventId = live.eventId ?: return PhoneCommsDispatchOutcome.Ambiguous
        val title = live.fields["title"] as String
        val selection = "_id=? AND calendar_id=? AND title=? AND dtstart=? AND dtend=? AND eventTimezone=? AND allDay=? AND deleted=0"
        val where = arrayOf(eventId.toString(), calendarId.toString(), title,
            (live.fields["start"] as ZonedDateTime).toInstant().toEpochMilli().toString(),
            (live.fields["end"] as ZonedDateTime).toInstant().toEpochMilli().toString(), live.fields["zone"] as String,
            if (live.fields["allDay"] == true) "1" else "0")
        return when (command.tool.id) {
            "event.read" -> observed(prepared, ToolResult.Evidence.READBACK, listOf("queryEvent"),
                live.fields + mapOf("eventId" to eventId, "calendarId" to calendarId), title)
            "event.edit" -> {
                val args = command.args as A.RenameEvent
                val values = ContentValues().apply { put(Events.TITLE, args.newTitle) }
                currentCoroutineContext().ensureActive()
                if (resolver.update(Events.CONTENT_URI, values, selection, where) != 1) return PhoneCommsDispatchOutcome.Ambiguous
                val after = activeEvents(args.newTitle).singleOrNull()?.let(::eventBinding)
                    ?: return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
                val unchanged = after.calendarId == calendarId && activeEvents(title).isEmpty() &&
                    eventRows().filter { it[Events._ID] != eventId } == others
                observed(prepared, ToolResult.Evidence.READBACK, listOf("queryUniqueEvent"),
                    after.fields + mapOf("id" to after.eventId, "othersUnchanged" to unchanged))
            }
            "event.delete" -> {
                currentCoroutineContext().ensureActive()
                if (resolver.delete(Events.CONTENT_URI, selection, where) != 1) return PhoneCommsDispatchOutcome.Ambiguous
                val after = eventRows()
                val target = after.filter { it[Events._ID] == eventId }
                val tombstone = target.singleOrNull()?.takeIf {
                    it[Events.CALENDAR_ID] == calendarId && rowBoolean(it, Events.DELETED) == true
                }
                observed(prepared, ToolResult.Evidence.READBACK, listOf("queryIncludingTombstones"), mapOf(
                    "removedIds" to if (target.isEmpty()) listOf(eventId) else emptyList(),
                    "tombstones" to listOfNotNull(tombstone?.get(Events._ID)),
                    "othersUnchanged" to (others == after.filter { it[Events._ID] != eventId }),
                ))
            }
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported event operation")
        }
    }

    private fun reminderRows(eventId: Long) = query(
        Reminders.CONTENT_URI, arrayOf(Reminders._ID, Reminders.EVENT_ID, Reminders.MINUTES, Reminders.METHOD),
        "event_id=?", arrayOf(eventId.toString()), Reminders._ID,
    ).also { rows ->
        if (rows.any { it[Reminders.EVENT_ID] != eventId || rowLong(it, Reminders._ID) == null ||
                rowInt(it, Reminders.METHOD) == null || rowInt(it, Reminders.MINUTES) == null }
        ) throw IncompleteQuery()
    }

    private fun resolveReminder(command: PhoneCommand): PhoneCommsResolution {
        val title = when (val args = command.args) {
            is A.Reminder -> args.eventTitle
            is A.ReminderTime -> args.eventTitle
            else -> return PhoneCommsResolution.Unavailable("Reminder selector is missing")
        }
        val events = activeEvents(title)
        single(events)?.let { return it }
        val event = events.single()
        val eventId = rowLong(event, Events._ID) ?: throw IncompleteQuery()
        val calendarId = rowLong(event, Events.CALENDAR_ID) ?: throw IncompleteQuery()
        val writing = command.tool.mode == PhoneTool.Mode.W
        val calendar = calendars(reminderPolicy = writing).singleOrNull { it[Calendars._ID] == calendarId }
            ?: return PhoneCommsResolution.Missing
        val minimum = if (writing) Calendars.CAL_ACCESS_CONTRIBUTOR else Calendars.CAL_ACCESS_READ
        if (!accessible(calendar, minimum)) return PhoneCommsResolution.Unavailable("Calendar access is insufficient")
        val rows = reminderRows(eventId)
        val alerts = rows.filter { rowInt(it, Reminders.METHOD) == Reminders.METHOD_ALERT }
        val creating = command.tool.id == "reminder.create"
        if (!creating) single(alerts)?.let { return it }
        if (command.args is A.ReminderTime) {
            val allowed = rowString(calendar, Calendars.ALLOWED_REMINDERS)?.split(',')
            if (allowed?.any { it.trim().toIntOrNull() == Reminders.METHOD_ALERT } != true ||
                (creating && rows.size >= (rowInt(calendar, Calendars.MAX_REMINDERS) ?: 0))
            ) return PhoneCommsResolution.Unavailable("Calendar does not allow this alert")
            if (alerts.any { rowInt(it, Reminders.MINUTES) == command.args.minutes }) return PhoneCommsResolution.Ambiguous
        }
        val alert = if (creating) null else alerts.single()
        return Resolved(PhoneCommsBinding(
            calendarId = calendarId, eventId = eventId, reminderId = alert?.let { rowLong(it, Reminders._ID) },
            version = fingerprint(event, rows), fields = mapOf("event" to event, "calendar" to calendar,
                "minutes" to alert?.let { rowInt(it, Reminders.MINUTES) }, "reminders" to rows),
        ))
    }

    private suspend fun dispatchReminder(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val command = prepared.command
        val live = (resolveReminder(command) as? Resolved)?.binding ?: return PhoneCommsDispatchOutcome.Ambiguous
        if (live != prepared.binding) return PhoneCommsDispatchOutcome.Ambiguous
        val eventId = live.eventId ?: return PhoneCommsDispatchOutcome.Ambiguous
        val rows = live.fields["reminders"] as List<*>
        val creating = command.tool.id == "reminder.create"
        val id: Long
        if (creating) {
            val values = ContentValues().apply {
                put(Reminders.EVENT_ID, eventId)
                put(Reminders.MINUTES, (command.args as A.ReminderTime).minutes)
                put(Reminders.METHOD, Reminders.METHOD_ALERT)
            }
            currentCoroutineContext().ensureActive()
            val uri = resolver.insert(Reminders.CONTENT_URI, values)
            id = insertedId(uri, Reminders.CONTENT_URI) ?: return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.DISPATCH)
        } else {
            id = live.reminderId ?: return PhoneCommsDispatchOutcome.Ambiguous
            val minutes = live.fields["minutes"] as Int
            if (command.tool.id == "reminder.read") return observed(
                prepared, ToolResult.Evidence.READBACK, listOf("queryReminder"),
                mapOf("eventId" to eventId, "reminderId" to id, "minutes" to minutes, "method" to "ALERT"), "$minutes minutes",
            )
            val selection = "_id=? AND event_id=? AND method=? AND minutes=?"
            val where = arrayOf(id.toString(), eventId.toString(), Reminders.METHOD_ALERT.toString(), minutes.toString())
            val changed = when (command.tool.id) {
                "reminder.edit" -> {
                    val values = ContentValues().apply { put(Reminders.MINUTES, (command.args as A.ReminderTime).minutes) }
                    currentCoroutineContext().ensureActive()
                    resolver.update(Reminders.CONTENT_URI, values, selection, where)
                }
                "reminder.delete" -> {
                    currentCoroutineContext().ensureActive()
                    resolver.delete(Reminders.CONTENT_URI, selection, where)
                }
                else -> return PhoneCommsDispatchOutcome.Unavailable("Unsupported reminder operation")
            }
            if (changed != 1) return PhoneCommsDispatchOutcome.Ambiguous
        }
        val after = reminderRows(eventId)
        val others = if (creating) rows else rows.filter { (it as Map<*, *>)[Reminders._ID] != id }
        val unchanged = after.filter { it[Reminders._ID] != id } == others &&
            activeEvents((live.fields["event"] as Map<*, *>)[Events.TITLE] as String).singleOrNull() == live.fields["event"]
        if (command.tool.id == "reminder.delete") {
            val removed = after.none { it[Reminders._ID] == id } && query(
                Reminders.CONTENT_URI, arrayOf(Reminders._ID), "_id=?", arrayOf(id.toString()),
            ).isEmpty()
            return observed(prepared, ToolResult.Evidence.READBACK, listOf("queryEventReminders"),
                mapOf("eventId" to eventId, "removedIds" to if (removed) listOf(id) else emptyList(), "othersUnchanged" to unchanged))
        }
        val target = after.singleOrNull { it[Reminders._ID] == id }
            ?: return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
        if (!unchanged || rowInt(target, Reminders.METHOD) != Reminders.METHOD_ALERT) {
            return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
        }
        return observed(prepared, ToolResult.Evidence.READBACK,
            listOf("calendarPolicy:ALERT", if (creating) "queryReminder" else "queryUniqueReminder"),
            mapOf((if (creating) "newId" else "id") to target[Reminders._ID], "eventId" to target[Reminders.EVENT_ID],
                "minutes" to target[Reminders.MINUTES], "method" to "ALERT", "othersUnchanged" to unchanged))
    }

    private data class DocumentTree(val uri: Uri, val documentId: String, val writable: Boolean) {
        val parent: Uri get() = DocumentsContract.buildDocumentUriUsingTree(uri, documentId)
    }

    private fun grantedTrees(): List<DocumentTree> = resolver.persistedUriPermissions.mapNotNull { permission ->
        val uri = permission.uri
        if (!permission.isReadPermission || !DocumentsContract.isTreeUri(uri)) return@mapNotNull null
        DocumentTree(uri, DocumentsContract.getTreeDocumentId(uri), permission.isWritePermission)
    }.distinctBy { it.uri }

    private fun documentChildren(tree: DocumentTree): Map<Uri, Map<String, Any?>> {
        val rows = query(
            DocumentsContract.buildChildDocumentsUriUsingTree(tree.uri, tree.documentId),
            arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME, Document.COLUMN_MIME_TYPE,
                Document.COLUMN_FLAGS, Document.COLUMN_LAST_MODIFIED, Document.COLUMN_SIZE),
        )
        val children = LinkedHashMap<Uri, Map<String, Any?>>()
        for (row in rows) {
            val id = rowString(row, Document.COLUMN_DOCUMENT_ID) ?: throw IncompleteQuery()
            if (id.isBlank() || id == tree.documentId || rowString(row, Document.COLUMN_DISPLAY_NAME) == null ||
                row[Document.COLUMN_SIZE] != null && rowLong(row, Document.COLUMN_SIZE) == null
            ) throw IncompleteQuery()
            val uri = DocumentsContract.buildDocumentUriUsingTree(tree.uri, id)
            if (children.put(uri, row) != null) throw IncompleteQuery()
        }
        return children
    }

    private fun creatable(tree: DocumentTree): Boolean {
        if (!tree.writable) return false
        val parent = query(tree.parent, arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_MIME_TYPE,
            Document.COLUMN_FLAGS)).singleOrNull() ?: return false
        val flags = rowInt(parent, Document.COLUMN_FLAGS) ?: return false
        return parent[Document.COLUMN_DOCUMENT_ID] == tree.documentId && parent[Document.COLUMN_MIME_TYPE] == Document.MIME_TYPE_DIR &&
            flags and Document.FLAG_DIR_SUPPORTS_CREATE != 0
    }

    private fun resolveDocument(command: PhoneCommand): PhoneCommsResolution {
        val name = when (val args = command.args) {
            is A.Document -> args.name
            is A.CreateDocument -> args.name
            is A.RenameDocument -> args.name
            else -> return PhoneCommsResolution.Unavailable("Document selector is missing")
        }
        val trees = grantedTrees()
        if (trees.isEmpty()) return PhoneCommsResolution.Missing
        if (command.args is A.CreateDocument) {
            val tree = trees.singleOrNull() ?: return PhoneCommsResolution.Ambiguous
            if (!creatable(tree)) return PhoneCommsResolution.Unavailable("Document tree is not writable")
            if (documentChildren(tree).values.any { it[Document.COLUMN_DISPLAY_NAME] == name }) return PhoneCommsResolution.Ambiguous
            return Resolved(PhoneCommsBinding(documentId = tree.parent.toString(), fields = mapOf("tree" to tree, "name" to name)))
        }
        var found: PhoneCommsBinding? = null
        for (tree in trees) {
            for ((uri, row) in documentChildren(tree)) {
                if (command.args is A.RenameDocument && row[Document.COLUMN_DISPLAY_NAME] == command.args.newName) {
                    return PhoneCommsResolution.Ambiguous
                }
                if (row[Document.COLUMN_DISPLAY_NAME] != name) continue
                if (found != null) return PhoneCommsResolution.Ambiguous
                val mime = rowString(row, Document.COLUMN_MIME_TYPE) ?: throw IncompleteQuery()
                val flags = rowInt(row, Document.COLUMN_FLAGS) ?: throw IncompleteQuery()
                val required = when (command.tool.id) {
                    "document.edit" -> Document.FLAG_SUPPORTS_RENAME
                    "document.delete" -> Document.FLAG_SUPPORTS_DELETE
                    else -> 0
                }
                if (mime == Document.MIME_TYPE_DIR || flags and (Document.FLAG_VIRTUAL_DOCUMENT or Document.FLAG_PARTIAL) != 0 ||
                    (required != 0 && (!tree.writable || flags and required == 0))
                ) return PhoneCommsResolution.Unavailable("Document operation is not supported")
                found = PhoneCommsBinding(documentId = uri.toString(), version = fingerprint(row),
                    fields = mapOf("tree" to tree, "row" to row))
            }
        }
        return found?.let(::Resolved) ?: PhoneCommsResolution.Missing
    }

    private suspend fun readDocument(uri: Uri, row: Map<String, Any?>, limit: Int = MAX_DOCUMENT_BYTES): ByteArray? {
        val size = rowLong(row, Document.COLUMN_SIZE)
        if (size != null && size !in 0L..limit.toLong()) return null
        currentCoroutineContext().ensureActive()
        return resolver.openInputStream(uri)?.use { stream ->
            // Neither available() nor provider metadata is a trustworthy allocation bound.
            val buffer = ByteArray(size?.toInt() ?: limit)
            var length = 0
            while (length < buffer.size) {
                currentCoroutineContext().ensureActive()
                val count = stream.read(buffer, length, buffer.size - length)
                if (count == -1) break
                if (count <= 0) return null
                length += count
            }
            if (length == buffer.size && stream.read() != -1) return null
            if (size != null && size != length.toLong()) return null
            if (length == buffer.size) buffer else buffer.copyOf(length)
        }
    }

    private suspend fun dispatchDocument(prepared: PreparedCommsCommand): PhoneCommsDispatchOutcome {
        val command = prepared.command
        val binding = prepared.binding
        val tree = binding.fields["tree"] as? DocumentTree ?: return PhoneCommsDispatchOutcome.Ambiguous
        if (tree !in grantedTrees()) return PhoneCommsDispatchOutcome.Unavailable("Document grant is no longer valid")
        val children = documentChildren(tree)
        val target = children.entries.singleOrNull { it.key.toString() == binding.documentId }
        if (command.args !is A.CreateDocument && (target == null || target.value != binding.fields["row"])) {
            return PhoneCommsDispatchOutcome.Ambiguous
        }
        val oldBytes = if (command.args is A.RenameDocument && target != null) {
            readDocument(target.key, target.value) ?: return PhoneCommsDispatchOutcome.Unavailable("Cannot verify original document")
        } else null
        if ((resolveDocument(command) as? Resolved)?.binding != binding) return PhoneCommsDispatchOutcome.Ambiguous
        if (command.args is A.CreateDocument) {
            val args = command.args
            currentCoroutineContext().ensureActive()
            val created = DocumentsContract.createDocument(resolver, tree.parent, args.mime, args.name)
                ?: return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.DISPATCH)
            val after = documentChildren(tree)
            val listed = after.entries.singleOrNull { it.key == created }
            if (listed == null || listed.value[Document.COLUMN_DISPLAY_NAME] != args.name ||
                listed.value[Document.COLUMN_MIME_TYPE] != args.mime || created in children ||
                after - created != children || tree !in grantedTrees()
            ) {
                return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
            }
            val bytes = readDocument(created, listed.value, 0) ?: return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
            return observed(prepared, ToolResult.Evidence.READBACK, listOf("flags:CREATE", "listParent", "openReturnedUri"),
                mapOf("newUri" to created.toString(), "listedUri" to listed.key.toString(),
                    "name" to listed.value[Document.COLUMN_DISPLAY_NAME], "mime" to listed.value[Document.COLUMN_MIME_TYPE],
                    "bytes" to bytes.size))
        }
        if (target == null) return PhoneCommsDispatchOutcome.Ambiguous
        val uri = target.key
        return when (command.tool.id) {
            "document.read" -> {
                val bytes = readDocument(uri, target.value) ?: return PhoneCommsDispatchOutcome.Unavailable("Cannot read bounded document")
                observed(prepared, ToolResult.Evidence.READBACK, listOf("openInputStream", "listParent"),
                    mapOf("documentId" to uri.toString(), "name" to target.value[Document.COLUMN_DISPLAY_NAME]),
                    String(bytes, Charsets.UTF_8))
            }
            "document.edit" -> {
                val args = command.args as A.RenameDocument
                if (oldBytes == null) return PhoneCommsDispatchOutcome.Unavailable("Cannot verify original document")
                currentCoroutineContext().ensureActive()
                val returned = DocumentsContract.renameDocument(resolver, uri, args.newName)
                    ?: return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.DISPATCH)
                val after = documentChildren(tree)
                val listed = after.entries.singleOrNull { it.key == returned }
                    ?: return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
                if (tree !in grantedTrees() || after - returned != children - uri ||
                    listed.value[Document.COLUMN_DISPLAY_NAME] != args.newName ||
                    listed.value[Document.COLUMN_MIME_TYPE] != target.value[Document.COLUMN_MIME_TYPE]
                ) return PhoneCommsDispatchOutcome.Unverified(ToolResult.Stage.VERIFY)
                val newBytes = readDocument(returned, listed.value)
                observed(prepared, ToolResult.Evidence.READBACK, listOf("flags:RENAME", "listParent"),
                    mapOf("oldUri" to uri.toString(), "returnedUri" to returned.toString(), "listedUri" to listed.key.toString(),
                        "name" to listed.value[Document.COLUMN_DISPLAY_NAME], "contentUnchanged" to oldBytes.contentEquals(newBytes)))
            }
            "document.delete" -> {
                currentCoroutineContext().ensureActive()
                val deleted = DocumentsContract.deleteDocument(resolver, uri)
                val after = documentChildren(tree)
                observed(prepared, ToolResult.Evidence.READBACK, listOf("flags:DELETE", "listParent"),
                    mapOf("grantValid" to (tree in grantedTrees()),
                        "removedUris" to if (deleted && uri !in after) listOf(uri.toString()) else emptyList(),
                        "othersUnchanged" to (children - uri == after)))
            }
            else -> PhoneCommsDispatchOutcome.Unavailable("Unsupported document operation")
        }
    }

    @RequiresApi(34)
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

    @RequiresApi(34)
    private suspend fun insertWeight(record: WeightRecord): AndroidOutcome<InsertRecordsResponse> {
        val manager = context.getSystemService(HealthConnectManager::class.java)
            ?: return AndroidOutcome.Failure(IllegalStateException("Health Connect is unavailable"))
        return awaitOutcome { executor, receiver -> manager.insertRecords(listOf(record), executor, receiver) }
    }

    @RequiresApi(34)
    private suspend fun updateWeight(record: WeightRecord): AndroidOutcome<Void> {
        val manager = context.getSystemService(HealthConnectManager::class.java)
            ?: return AndroidOutcome.Failure(IllegalStateException("Health Connect is unavailable"))
        return awaitOutcome { executor, receiver -> manager.updateRecords(listOf(record), executor, receiver) }
    }

    @RequiresApi(34)
    private suspend fun deleteWeight(metadataId: String): AndroidOutcome<Void> {
        val manager = context.getSystemService(HealthConnectManager::class.java)
            ?: return AndroidOutcome.Failure(IllegalStateException("Health Connect is unavailable"))
        val filter = RecordIdFilter.fromId(WeightRecord::class.java, metadataId)
        return awaitOutcome { executor, receiver -> manager.deleteRecords(listOf(filter), executor, receiver) }
    }

    @RequiresApi(34)
    private fun ownWeights(records: List<WeightRecord>, clientRecordId: String): List<WeightRecord> = records.filter {
        it.metadata.clientRecordId == clientRecordId && it.metadata.dataOrigin.packageName == context.packageName
    }

    @RequiresApi(34)
    private fun weightKg(record: WeightRecord): Int? {
        val kg = record.weight.inGrams / 1000.0
        val rounded = kg.toInt()
        return if (kg == rounded.toDouble()) rounded else null
    }

    @RequiresApi(34)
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

    @RequiresApi(34)
    private fun healthMatches(binding: PhoneCommsBinding, record: WeightRecord): Boolean {
        val clientRecordId = binding.fields["clientRecordId"] as? String ?: return false
        val newKg = binding.fields["newKg"] as? Int
        return healthBinding(record, clientRecordId, newKg) == binding
    }

    @RequiresApi(34)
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

    @RequiresApi(34)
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
                        "metadataId" to after.metadata.id, "at" to after.time, "kg" to kg,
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
                if (beforeRecords.singleOrNull()?.let { healthMatches(prepared.binding, it) } != true) {
                    return PhoneCommsDispatchOutcome.Ambiguous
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

    @RequiresApi(34)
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

    @RequiresPermission(value = Manifest.permission.READ_PHONE_STATE, conditional = true)
    private fun smsBinding(args: A.Sms): PhoneCommsResolution {
        if (!SubscriptionManager.isUsableSubscriptionId(args.subscriptionId)) return PhoneCommsResolution.Missing
        if (context.checkSelfPermission(Manifest.permission.READ_PHONE_STATE) != PackageManager.PERMISSION_GRANTED) {
            return PhoneCommsResolution.Unavailable("Active SIM subscription is not readable")
        }
        val subscription = try {
            context.getSystemService(SubscriptionManager::class.java)?.getActiveSubscriptionInfo(args.subscriptionId)
        } catch (_: SecurityException) {
            return PhoneCommsResolution.Unavailable("Active SIM subscription is not readable")
        } ?: return PhoneCommsResolution.Missing
        if (subscription.subscriptionId != args.subscriptionId || subscription.simSlotIndex < 0) return PhoneCommsResolution.Missing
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
        val subId = prepared.binding.subscriptionId ?: return PhoneCommsDispatchOutcome.Ambiguous
        @Suppress("DEPRECATION") // Subscription-specific factory for Android 11.
        val manager = if (Build.VERSION.SDK_INT >= 31) {
            context.getSystemService(SmsManager::class.java)?.createForSubscriptionId(subId)
        } else SmsManager.getSmsManagerForSubscriptionId(subId)
        if (manager == null || manager.subscriptionId != subId) {
            return PhoneCommsDispatchOutcome.Unavailable("Subscription SMS manager is unavailable")
        }
        val parts = manager.divideMessage(args.text)
        if (parts.size !in 1..8 || parts.any { it.isEmpty() } || parts.joinToString("") != args.text) {
            return PhoneCommsDispatchOutcome.Unavailable("SMS body cannot be sent unchanged")
        }
        val messageId = UUID.randomUUID().toString()
        val actions = mutableMapOf<String, Pair<Int, Boolean>>()
        val filter = IntentFilter()
        val sent = ArrayList<PendingIntent>(parts.size)
        val delivery = ArrayList<PendingIntent>(parts.size)
        val receipts = ConcurrentLinkedQueue<String>()
        val complete = CompletableDeferred<Unit>()
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(receiverContext: Context?, intent: Intent?) {
                if (intent == null || intent.`package` != context.packageName) return
                val (part, isDelivery) = actions[intent.action] ?: return
                if (intent.getIntExtra(SubscriptionManager.EXTRA_SUBSCRIPTION_INDEX, subId) != subId ||
                    intent.getIntExtra("subscription", subId) != subId
                ) return
                val event = when {
                    isDelivery -> {
                        if (resultCode != Activity.RESULT_OK) return
                        deliveryReport(intent, args.number) ?: return
                    }
                    resultCode == Activity.RESULT_OK -> "sent"
                    resultCode in SmsManager.RESULT_ERROR_GENERIC_FAILURE..SmsManager.RESULT_NO_DEFAULT_SMS_APP ||
                        resultCode in SmsManager.RESULT_RIL_RADIO_NOT_AVAILABLE..SmsManager.RESULT_RIL_SIM_ABSENT ||
                        Build.VERSION.SDK_INT >= 31 && resultCode in SmsManager.RESULT_RIL_SIMULTANEOUS_SMS_AND_CALL_NOT_ALLOWED..SmsManager.RESULT_RIL_BLOCKED_DUE_TO_CALL ||
                        Build.VERSION.SDK_INT >= 33 && resultCode == SmsManager.RESULT_RIL_GENERIC_ERROR ||
                        Build.VERSION.SDK_INT >= 34 && (resultCode == SmsManager.RESULT_USER_NOT_ALLOWED ||
                            resultCode in SmsManager.RESULT_RIL_INVALID_RESPONSE..SmsManager.RESULT_RIL_ABORTED) -> "failed"
                    else -> return
                }
                receipts += "$event:$part"
                if (event == "failed" || (1..parts.size).all { "sent:$it" in receipts } &&
                    (receipts.any { it.startsWith("delivery-failed:") } || (1..parts.size).all { "delivered:$it" in receipts })
                ) complete.complete(Unit)
            }
        }
        fun receipt(part: Int, isDelivery: Boolean): PendingIntent {
            // Filter identity (not replaceable extras or a truncated hash) binds message, part and kind.
            val action = "${context.packageName}.SMS_RECEIPT.$messageId.$part.${if (isDelivery) "delivery" else "sent"}"
            actions[action] = part to isDelivery
            filter.addAction(action)
            val intent = Intent(action).setPackage(context.packageName).addFlags(Intent.FLAG_RECEIVER_REGISTERED_ONLY)
            // Only delivery needs telephony's fill-in PDU and format. Before S, mutable is the default.
            return checkNotNull(PendingIntentCompat.getBroadcast(context, part, intent, PendingIntent.FLAG_ONE_SHOT, isDelivery))
        }
        var registered = false
        try {
            for (part in 1..parts.size) {
                sent.add(receipt(part, false))
                delivery.add(receipt(part, true))
            }
            registerSmsReceiptReceiver(context, receiver, filter)
            registered = true
            if ((smsBinding(args) as? Resolved)?.binding != prepared.binding) return PhoneCommsDispatchOutcome.Ambiguous
            currentCoroutineContext().ensureActive()
            if (parts.size == 1) {
                manager.sendTextMessage(args.number, null, parts.single(), sent.single(), delivery.single())
            } else {
                manager.sendMultipartTextMessage(args.number, null, parts, sent, delivery)
            }
            withTimeoutOrNull(10_000) { complete.await() }
        } finally {
            try {
                if (registered) context.unregisterReceiver(receiver)
            } finally {
                sent.forEach { it.cancel() }
                delivery.forEach { it.cancel() }
            }
        }
        return observed(prepared, ToolResult.Evidence.CALLBACK, receipts.toList(), mapOf(
            "number" to args.number, "subscriptionId" to subId, "text" to args.text,
            "partIntents" to (1..parts.size).map { "$messageId:$it" },
        ))
    }

    // 3GPP TS 23.040 SMS-STATUS-REPORT. A successful PendingIntent invocation can carry a
    // pending or negative TP-ST. CDMA has a different status layout and is not proof here.
    private fun deliveryReport(intent: Intent, destination: String): String? {
        val format = intent.getStringExtra("format") ?: return null
        if (format != SmsMessage.FORMAT_3GPP) return null
        val pdu = intent.getByteArrayExtra("pdu") ?: return null
        if (pdu.size !in 20..256) return null
        val smscLength = pdu[0].toInt() and 0xff
        if (smscLength == 1 || smscLength > 12) return null
        val tpdu = 1 + smscLength
        // TP-MTI must be STATUS-REPORT and TP-SRQ must refer to SMS-SUBMIT, not a command.
        if (pdu[tpdu].toInt() and 0xf3 != 0x02) return null
        // SmsMessage.getRecipientAddress is public only since API 36. Match the exact numeric
        // TP-RA (including TON, digit count and padding), never the service centre or a suffix.
        val address = PhoneNumberUtils.numberToCalledPartyBCD(destination, PhoneNumberUtils.BCD_EXTENDED_TYPE_CALLED_PARTY)
            ?: return null
        val addressStart = tpdu + 3
        val statusIndex = addressStart + address.size + 14 // TP-SCTS and TP-DT are seven octets each.
        if (statusIndex != pdu.lastIndex || pdu[tpdu + 2].toInt() != destination.removePrefix("+").length ||
            address.indices.any { pdu[addressStart + it] != address[it] }
        ) return null
        // No optional user data. Both timestamps in a basic report must be valid swapped BCD.
        if (!validReportTime(pdu, statusIndex - 14) || !validReportTime(pdu, statusIndex - 7)) return null
        val report = SmsMessage.createFromPdu(pdu, format) ?: return null
        if (!report.isStatusReportMessage || report.status != (pdu[statusIndex].toInt() and 0xff)) return null
        return when (report.status) {
            Telephony.Sms.STATUS_COMPLETE -> "delivered"
            in 0x40..0x48, in 0x60..0x65 -> "delivery-failed"
            else -> null // Forwarded without confirmation, pending, reserved or unknown.
        }
    }

    private fun validReportTime(pdu: ByteArray, offset: Int): Boolean {
        fun field(i: Int): Int {
            val octet = pdu[offset + i].toInt() and 0xff
            val tens = octet and (if (i == 6) 7 else 15) // Time-zone bit 3 represents the sign.
            val units = octet shr 4
            return if (tens <= 9 && units <= 9) 10 * tens + units else -1
        }
        val year = field(0)
        if (year < 0 || field(6) !in 0..56) return false
        return try {
            LocalDateTime.of(if (year >= 90) 1900 + year else 2000 + year, field(1), field(2), field(3), field(4), field(5))
            true
        } catch (_: java.time.DateTimeException) {
            false
        }
    }
}

internal fun registerSmsReceiptReceiver(
    context: Context,
    receiver: BroadcastReceiver,
    filter: IntentFilter,
) {
    // PendingIntent broadcasts run as their creator. A dynamic receiver's requiredPermission
    // is checked with owningUid=-1, not the same-UID component exemption. Use AndroidX's
    // existing signature restriction on API 30–32 and the platform private flag thereafter.
    ContextCompat.registerReceiver(context, receiver, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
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
