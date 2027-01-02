package io.github.yhzion.velody.tasks

import java.time.ZonedDateTime

// Selectors are not resolved identities. In particular never infer provider row IDs, a
// calendar ID, a session token, a URI or a phone account from an example or list position.
// Bind exactly one live target before review and check that binding again at dispatch.
internal sealed class PhoneArgs {
    final override fun toString() = "PhoneArgs(redacted)"

    object None : PhoneArgs()
    enum class Key { SCREEN_OFF_TIMEOUT, SCREEN_BRIGHTNESS, ACCESSIBILITY_ENABLED, AIRPLANE_MODE_ON }
    data class Setting(val key: Key) : PhoneArgs()
    data class Put(val key: Key, val value: Int) : PhoneArgs()
    data class Network(val requestId: Int, val timeoutMs: Int) : PhoneArgs() { val transport = "WIFI" }
    data class Request(val requestId: Int) : PhoneArgs()
    data class Line(val subscriptionId: Int) : PhoneArgs()
    object Music : PhoneArgs() { const val stream = "MUSIC" }
    data class Volume(val value: Int) : PhoneArgs() { val stream = Music.stream }
    data class Mute(val value: Boolean) : PhoneArgs() { val stream = Music.stream }
    enum class RingMode { VIBRATE, NORMAL, SILENT }
    data class Ringer(val value: RingMode) : PhoneArgs()
    object Priority : PhoneArgs() { const val filter = "PRIORITY" }
    data class Torch(val enabled: Boolean) : PhoneArgs()
    object TransientFocus : PhoneArgs() { const val gain = "GAIN_TRANSIENT" }
    data class Vibration(val milliseconds: Int) : PhoneArgs()
    enum class Kind { ALARM, TIMER }
    data class Schedules(val kind: Kind) : PhoneArgs()
    // A null ID means allocate a fresh identity, never replace an existing schedule.
    data class Alarm(val id: Int?, val at: ZonedDateTime) : PhoneArgs()
    data class Timer(val id: Int?, val durationSeconds: Int) : PhoneArgs()
    data class ScheduleId(val id: Int) : PhoneArgs()
    data class Brightness(val fraction: Float) : PhoneArgs()
    object KeepScreenOn : PhoneArgs() { const val flag = "KEEP_SCREEN_ON" }
    data class Wake(val timeoutMs: Int) : PhoneArgs()
    data class Seek(val positionMs: Int) : PhoneArgs()
    data class FileName(val name: String) : PhoneArgs()
    data class FileText(val name: String, val text: String) : PhoneArgs()
    data class Image(val name: String) : PhoneArgs() { val collection = "Images" }
    data class CreateImage(val name: String) : PhoneArgs() { val source = "앱 예시 이미지" }
    data class RenameImage(val name: String, val newName: String) : PhoneArgs() { val collection = "Images" }
    data class Contact(val displayName: String) : PhoneArgs()
    data class RenameContact(val displayName: String, val newDisplayName: String) : PhoneArgs()
    data class Event(val title: String) : PhoneArgs()
    data class CreateEvent(val title: String, val start: ZonedDateTime, val end: ZonedDateTime) : PhoneArgs()
    data class RenameEvent(val title: String, val newTitle: String) : PhoneArgs()
    data class Reminder(val eventTitle: String) : PhoneArgs()
    data class ReminderTime(val eventTitle: String, val minutes: Int) : PhoneArgs() { val method = "ALERT" }
    data class Document(val name: String) : PhoneArgs()
    data class CreateDocument(val name: String) : PhoneArgs() { val mime = "text/plain" }
    data class RenameDocument(val name: String, val newName: String) : PhoneArgs()
    data class Item(val title: String) : PhoneArgs()
    data class RenameItem(val title: String, val newTitle: String) : PhoneArgs()
    data class WeightRecord(val name: String) : PhoneArgs()
    data class Weight(val name: String, val kg: Int) : PhoneArgs()
    data class CreateWeight(val name: String, val at: ZonedDateTime, val kg: Int) : PhoneArgs()
    data class Post(val id: Int, val text: String) : PhoneArgs() { val channel = Channel.channelId }
    data class NotificationId(val id: Int) : PhoneArgs()
    object Channel : PhoneArgs() { const val channelId = "practice" }
    object CreateChannel : PhoneArgs() {
        const val channelId = Channel.channelId
        const val name = "연습"
        const val importance = "DEFAULT"
    }
    data class RenameChannel(val name: String) : PhoneArgs() { val channelId = Channel.channelId }
    object Wallpaper : PhoneArgs() { const val which = "SYSTEM" }
    data class WallpaperImage(val image: String) : PhoneArgs() { val which = Wallpaper.which }
    object LightSensor : PhoneArgs() { const val sensor = "LIGHT" }
    object Location : PhoneArgs() { const val maxAgeSeconds = 30 }
    object LivingLight : PhoneArgs() { const val id = "living-light" }
    data class SwitchLight(val enabled: Boolean) : PhoneArgs() { val id = LivingLight.id }
    data class Widget(val widgetId: Int, val text: String) : PhoneArgs()
    data class Number(val number: String) : PhoneArgs()
    object LatestSms : PhoneArgs() { const val limit = 1 }
    data class Sim(val slot: Int) : PhoneArgs()
    data class Sms(val subscriptionId: Int, val number: String, val text: String) : PhoneArgs()
    data class CalendarRange(val start: ZonedDateTime, val end: ZonedDateTime) : PhoneArgs()
    object FunctionMetadata : PhoneArgs() { const val functionId = "practice" }
    data class RecordFunction(val title: String) : PhoneArgs() { val functionId = "record" }
    data class Account(val name: String) : PhoneArgs()
    data class RenameAccount(val name: String, val newName: String) : PhoneArgs()
    object Dialer : PhoneArgs() { const val role = "android.app.role.DIALER" }
}

// Local only. Never serialize an action, pass it through the gateway, or log the proposal.
internal class PhoneCommand(
    val tool: PhoneTool,
    val args: PhoneArgs,
    val target: String,
    val proposal: String? = null,
) {
    init {
        require(tool.argumentType == args::class && target.isNotBlank())
        require(if (tool.mode == PhoneTool.Mode.W) !proposal.isNullOrBlank() else proposal == null)
    }
}
