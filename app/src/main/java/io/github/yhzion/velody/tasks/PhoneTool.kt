package io.github.yhzion.velody.tasks

import kotlin.reflect.KClass

internal class PhoneTool(
    val id: String,
    val mode: Mode,
    val argumentType: KClass<out PhoneArgs>,
    val api: String,
    val executor: String?,
    val evidence: String,
    val sdk: Int = 30,
    val grant: Grant? = null,
    val hardware: Hardware? = null,
    val role: String? = null,
    val reason: String? = null,
) {
    enum class Mode { R, W, X }

    // A grant is a complete predicate, not necessarily a runtime permission string.
    // The live checker must evaluate the whole predicate against the selected target.
    enum class Grant {
        WRITE_SETTINGS, NETWORK_STATE, CHANGE_NETWORK_AND_READ, CHANGE_NETWORK, WIFI_STATE,
        BLUETOOTH, BLUETOOTH_CONNECT, NFC, PHONE_STATE_AND_COARSE_LOCATION,
        POLICY_IF_CROSSING_DND, NOTIFICATION_POLICY_ACCESS, CAMERA, VIBRATE, EXACT_ALARMS,
        WAKE_LOCK, ENABLED_NOTIFICATION_LISTENER, READ_CONTACTS, READ_WRITE_CONTACTS,
        READ_CALENDAR, READ_WRITE_CALENDAR, READ_URI, READ_WRITE_TREE, READ_PROVIDER,
        READ_WRITE_PROVIDER, READ_WEIGHT, READ_WRITE_WEIGHT, POST_NOTIFICATIONS, SET_WALLPAPER,
        COARSE_LOCATION, CONTROL_BACKEND, RESTRICTED_READ_SMS, PHONE_STATE_OR_CARRIER,
        PHONE_NUMBERS_OR_CARRIER, CALL_PHONE, RESTRICTED_SEND_SMS, EXECUTE_APP_FUNCTIONS,
        VISIBLE_ACCOUNTS_OR_AUTHENTICATOR, AUTHENTICATOR_SIGNATURE,
    }

    enum class Hardware {
        WIFI, BLUETOOTH, NFC, TELEPHONY, REAR_FLASH, VIBRATOR, LIGHT_SENSOR, LOCATION_PROVIDER,
        CALLING, MESSAGING, SUBSCRIPTION,
    }

    fun requiredGrant(sdk: Int): Grant? = when (grant) {
        Grant.EXACT_ALARMS -> if (sdk >= 31) grant else null
        Grant.POST_NOTIFICATIONS -> if (sdk >= 33) grant else null
        Grant.BLUETOOTH_CONNECT -> if (sdk >= 31) grant else Grant.BLUETOOTH
        else -> grant
    }

    // These are necessary gates, not proof of a unique target, approval or completion.
    fun availability(
        sdk: Int,
        hasGrant: (Grant) -> Boolean,
        hasRole: (String) -> Boolean,
        hasHardware: (Hardware) -> Boolean,
    ): ToolAvailability = when {
        mode == Mode.X -> ToolAvailability.EXCLUDED
        sdk < this.sdk -> ToolAvailability.SDK
        hardware != null && !hasHardware(hardware) -> ToolAvailability.HARDWARE
        role != null && !hasRole(role) -> ToolAvailability.ROLE
        requiredGrant(sdk)?.let(hasGrant) == false -> ToolAvailability.GRANT
        else -> ToolAvailability.AVAILABLE
    }
}

internal enum class ToolAvailability { AVAILABLE, EXCLUDED, SDK, GRANT, ROLE, HARDWARE }
