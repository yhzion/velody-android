package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.tasks.PhoneArgs as A
import io.github.yhzion.velody.tasks.PhoneTool.Grant.*
import io.github.yhzion.velody.tasks.PhoneTool.Hardware as H
import io.github.yhzion.velody.tasks.PhoneTool.Mode.*
import java.util.Collections
import kotlin.reflect.KClass

// Public API names describe contracts, never reflection or wire dispatch keys. A read
// needs the selected value itself; an effect needs the specified observation, not a setter.
internal object PhoneToolCatalog {
    private fun read(
        id: String, api: String, args: KClass<out A> = A.None::class,
        grant: PhoneTool.Grant? = null, hardware: H? = null, sdk: Int = 30,
    ) = PhoneTool(id, R, args, api.substringBeforeLast('.'), api, "Current value from $api for the unique target", sdk, grant, hardware)

    private fun write(
        id: String, api: String, proof: String, args: KClass<out A> = A.None::class,
        grant: PhoneTool.Grant? = null, hardware: H? = null, sdk: Int = 30,
    ) = PhoneTool(id, W, args, api.substringBeforeLast('.'), api, proof, sdk, grant, hardware)

    private fun exclude(id: String, api: String, reason: String, sdk: Int = 30) =
        PhoneTool(id, X, A.None::class, api, null, "No dispatch", sdk, reason = reason)

    private const val SYSTEM = "android.provider.Settings.System"
    private const val NETWORK = "android.net.ConnectivityManager"
    private const val AUDIO = "android.media.AudioManager"
    private const val NOTIFY = "android.app.NotificationManager"
    private const val ALARM = "android.app.AlarmManager"
    private const val CLOCK = "android.provider.AlarmClock"
    private const val WINDOW = "android.view.Window"
    private const val MEDIA = "android.media.session.MediaController"
    private const val RESOLVER = "android.content.ContentResolver"
    private const val DOCUMENTS = "android.provider.DocumentsContract"
    private const val HEALTH = "android.health.connect.HealthConnectManager"
    private const val WALL = "android.app.WallpaperManager"
    private const val PHONE = "android.telephony.TelephonyManager"
    private const val FUNCTION = "android.app.appfunctions.AppFunctionManager"
    private const val ACCOUNT = "android.accounts.AccountManager"
    private const val INTENT = "android.content.Intent"

    val all: List<PhoneTool> = Collections.unmodifiableList(listOf(
        read("system.get", "$SYSTEM.getInt", A.Setting::class),
        write("system.put", "$SYSTEM.putInt", "putInt true and timeout readback", A.Put::class, WRITE_SETTINGS),
        read("brightness.read", "$SYSTEM.getInt", A.Setting::class),
        write("brightness.write", "$SYSTEM.putInt", "putInt true and brightness readback", A.Put::class, WRITE_SETTINGS),
        read("secure.get", "android.provider.Settings.Secure.getInt", A.Setting::class),
        read("global.get", "android.provider.Settings.Global.getInt", A.Setting::class),
        read("network.active", "$NETWORK.getActiveNetwork", grant = NETWORK_STATE),
        read("network.links", "$NETWORK.getLinkProperties", grant = NETWORK_STATE),
        read("network.capabilities", "$NETWORK.getNetworkCapabilities", grant = NETWORK_STATE),
        write("network.request", "$NETWORK.requestNetwork", "Matching onAvailable, transport and lease", A.Network::class, CHANGE_NETWORK_AND_READ, H.WIFI),
        write("network.release", "$NETWORK.unregisterNetworkCallback", "Registration and lease removed", A.Request::class, CHANGE_NETWORK),
        read("wifi.state", "android.net.wifi.WifiManager.getWifiState", grant = WIFI_STATE, hardware = H.WIFI),
        read("bluetooth.state", "android.bluetooth.BluetoothAdapter.getState", grant = BLUETOOTH_CONNECT, hardware = H.BLUETOOTH),
        read("bluetooth.bonds", "android.bluetooth.BluetoothAdapter.getBondedDevices", grant = BLUETOOTH_CONNECT, hardware = H.BLUETOOTH),
        read("nfc.enabled", "android.nfc.NfcAdapter.isEnabled", grant = NFC, hardware = H.NFC),
        read("cellular.service", "$PHONE.getServiceState", A.Line::class, PHONE_STATE_AND_COARSE_LOCATION, H.TELEPHONY),

        read("volume.get", "$AUDIO.getStreamVolume", A.Music::class),
        write("volume.set", "$AUDIO.setStreamVolume", "Fresh stream volume", A.Volume::class, POLICY_IF_CROSSING_DND),
        read("mute.get", "$AUDIO.isStreamMute", A.Music::class),
        write("mute.set", "$AUDIO.adjustStreamVolume", "Fresh stream mute state", A.Mute::class, POLICY_IF_CROSSING_DND),
        read("ringer.get", "$AUDIO.getRingerMode"),
        write("ringer.set", "$AUDIO.setRingerMode", "Fresh ringer mode", A.Ringer::class, POLICY_IF_CROSSING_DND),
        read("dnd.get", "$NOTIFY.getCurrentInterruptionFilter"),
        write("dnd.set", "$NOTIFY.setInterruptionFilter", "Attributed filter with policy access", A.Priority::class, NOTIFICATION_POLICY_ACCESS),
        read("torch.get", "android.hardware.camera2.CameraManager.registerTorchCallback", hardware = H.REAR_FLASH),
        write("torch.set", "android.hardware.camera2.CameraManager.setTorchMode", "Same camera TorchCallback", A.Torch::class, CAMERA, H.REAR_FLASH),
        write("focus.obtain", "$AUDIO.requestAudioFocus", "Focus gain callback for request", A.TransientFocus::class),
        write("focus.release", "$AUDIO.abandonAudioFocusRequest", "Granted and retained request removed"),
        read("vibrator.state", "android.os.Vibrator.hasVibrator"),
        write("vibrator.vibrate", "android.os.Vibrator.vibrate", "Matching start and end observations", A.Vibration::class, VIBRATE, H.VIBRATOR),
        write("vibrator.cancel", "android.os.Vibrator.cancel", "Own active vibration ended", grant = VIBRATE, hardware = H.VIBRATOR),
        read("alarm.next", "$ALARM.getNextAlarmClock"),
        read("alarm.list", "android.database.sqlite.SQLiteDatabase.query", A.Schedules::class),
        write("alarm.create", "$ALARM.setAlarmClock", "New ledger revision and matching firing", A.Alarm::class, EXACT_ALARMS),
        write("alarm.change", "$ALARM.setAlarmClock", "Replaced ledger revision and matching firing", A.Alarm::class, EXACT_ALARMS),
        write("alarm.cancel", "$ALARM.cancel", "Matching intent cancelled and ledger tombstone", A.ScheduleId::class),
        read("timer.list", "android.database.sqlite.SQLiteDatabase.query", A.Schedules::class),
        write("timer.create", "$ALARM.setExactAndAllowWhileIdle", "New revision and elapsed firing", A.Timer::class, EXACT_ALARMS),
        write("timer.change", "$ALARM.setExactAndAllowWhileIdle", "Replaced revision and elapsed firing", A.Timer::class, EXACT_ALARMS),
        write("timer.cancel", "$ALARM.cancel", "Matching intent cancelled and ledger tombstone", A.ScheduleId::class),

        read("display.list", "android.hardware.display.DisplayManager.getDisplays"),
        read("window.metrics", "android.view.WindowManager.getCurrentWindowMetrics"),
        read("window.brightness", "$WINDOW.getAttributes"),
        write("window.brightnessSet", "$WINDOW.setAttributes", "Attached window brightness", A.Brightness::class),
        write("flags.set", "$WINDOW.addFlags", "Visible window flag set", A.KeepScreenOn::class),
        write("flags.clear", "$WINDOW.clearFlags", "Visible window flag cleared", A.KeepScreenOn::class),
        write("wake.acquire", "android.os.PowerManager.WakeLock.acquire", "Bounded own lock held", A.Wake::class, WAKE_LOCK),
        write("wake.release", "android.os.PowerManager.WakeLock.release", "Own lock not held", grant = WAKE_LOCK),
        read("media.sessions", "android.media.session.MediaSessionManager.getActiveSessions", grant = ENABLED_NOTIFICATION_LISTENER),
        read("media.state", "$MEDIA.getPlaybackState", grant = ENABLED_NOTIFICATION_LISTENER),
        write("media.play", "$MEDIA.TransportControls.play", "Same session playing callback", grant = ENABLED_NOTIFICATION_LISTENER),
        write("media.pause", "$MEDIA.TransportControls.pause", "Same session paused callback", grant = ENABLED_NOTIFICATION_LISTENER),
        write("media.skip", "$MEDIA.TransportControls.skipToNext", "Same session next item metadata", grant = ENABLED_NOTIFICATION_LISTENER),
        write("media.seek", "$MEDIA.TransportControls.seekTo", "Same session position callback adjusted for elapsed time", A.Seek::class, ENABLED_NOTIFICATION_LISTENER),

        read("file.read", "android.content.Context.openFileInput", A.FileName::class),
        write("file.create", "android.content.Context.openFileOutput", "Exclusive new file and exact bytes", A.FileText::class),
        write("file.edit", "android.content.Context.openFileOutput", "Existing file and exact bytes", A.FileText::class),
        write("file.delete", "android.content.Context.deleteFile", "Only bound file absent", A.FileName::class),
        read("mediaStore.read", "$RESOLVER.query", A.Image::class),
        write("mediaStore.create", "$RESOLVER.insert", "Published owned image and matching bytes", A.CreateImage::class),
        write("mediaStore.edit", "$RESOLVER.update", "Only owned image name changed", A.RenameImage::class),
        write("mediaStore.delete", "$RESOLVER.delete", "Only owned image absent", A.Image::class),
        read("contact.read", "$RESOLVER.query", A.Contact::class, READ_CONTACTS),
        write("contact.create", "$RESOLVER.applyBatch", "Raw contact, linked name and aggregate", A.Contact::class, READ_WRITE_CONTACTS),
        write("contact.edit", "$RESOLVER.update", "Only bound writable name changed; verify aggregate", A.RenameContact::class, READ_WRITE_CONTACTS),
        write("contact.delete", "$RESOLVER.delete", "Only bound raw contact removed; verify aggregate", A.Contact::class, READ_WRITE_CONTACTS),
        read("event.read", "$RESOLVER.query", A.Event::class, READ_CALENDAR),
        write("event.create", "$RESOLVER.insert", "New calendar row, title, UTC times, zone and all-day flag", A.CreateEvent::class, READ_WRITE_CALENDAR),
        write("event.edit", "$RESOLVER.update", "Only bound event title changed", A.RenameEvent::class, READ_WRITE_CALENDAR),
        write("event.delete", "$RESOLVER.delete", "Only bound event removed or tombstoned", A.Event::class, READ_WRITE_CALENDAR),
        read("reminder.read", "$RESOLVER.query", A.Reminder::class, READ_CALENDAR),
        write("reminder.create", "$RESOLVER.insert", "Allowed new alert, event and minutes", A.ReminderTime::class, READ_WRITE_CALENDAR),
        write("reminder.edit", "$RESOLVER.update", "Only bound alert minutes changed", A.ReminderTime::class, READ_WRITE_CALENDAR),
        write("reminder.delete", "$RESOLVER.delete", "Only bound alert removed from event", A.Reminder::class, READ_WRITE_CALENDAR),
        read("document.read", "$RESOLVER.openInputStream", A.Document::class, READ_URI),
        write("document.create", "$DOCUMENTS.createDocument", "New empty text document listed and opened", A.CreateDocument::class, READ_WRITE_TREE),
        write("document.edit", "$DOCUMENTS.renameDocument", "Returned URI listed with new name and same contents", A.RenameDocument::class, READ_WRITE_TREE),
        write("document.delete", "$DOCUMENTS.deleteDocument", "Grant still valid; only bound child removed", A.Document::class, READ_WRITE_TREE),
        read("provider.read", "$RESOLVER.query", A.Item::class, READ_PROVIDER),
        write("provider.create", "$RESOLVER.insert", "New row and title in allowed authority", A.Item::class, READ_WRITE_PROVIDER),
        write("provider.edit", "$RESOLVER.update", "Only bound row title changed", A.RenameItem::class, READ_WRITE_PROVIDER),
        write("provider.delete", "$RESOLVER.delete", "Authorized query shows only bound row removed", A.Item::class, READ_WRITE_PROVIDER),
        read("health.read", "$HEALTH.readRecords", A.WeightRecord::class, READ_WEIGHT, sdk = 34),
        write("health.create", "$HEALTH.insertRecords", "New own weight metadata, time and kg", A.CreateWeight::class, READ_WRITE_WEIGHT, sdk = 34),
        write("health.edit", "$HEALTH.updateRecords", "Only bound own weight changed", A.Weight::class, READ_WRITE_WEIGHT, sdk = 34),
        write("health.delete", "$HEALTH.deleteRecords", "Only bound own weight absent", A.WeightRecord::class, READ_WRITE_WEIGHT, sdk = 34),

        read("notification.read", "$NOTIFY.getActiveNotifications"),
        write("notification.post", "$NOTIFY.notify", "Active id, channel, importance and text", A.Post::class, POST_NOTIFICATIONS),
        write("notification.cancel", "$NOTIFY.cancel", "Prior own non-service notification absent", A.NotificationId::class),
        read("listener.read", "android.service.notification.NotificationListenerService.getActiveNotifications", grant = ENABLED_NOTIFICATION_LISTENER),
        read("channel.read", "$NOTIFY.getNotificationChannel", A.Channel::class),
        write("channel.create", "$NOTIFY.createNotificationChannel", "New channel id and name", A.CreateChannel::class),
        write("channel.change", "$NOTIFY.createNotificationChannel", "Same channel with new name", A.RenameChannel::class),
        write("channel.delete", "$NOTIFY.deleteNotificationChannel", "Prior channel absent", A.Channel::class),
        read("wallpaper.get", "$WALL.getWallpaperId"),
        write("wallpaper.set", "$WALL.setBitmap", "Returned and current system wallpaper ids match", A.WallpaperImage::class, SET_WALLPAPER),
        write("wallpaper.clear", "$WALL.clear", "System wallpaper id changed", A.Wallpaper::class, SET_WALLPAPER),
        read("sensor.event", "android.hardware.SensorManager.registerListener", A.LightSensor::class, hardware = H.LIGHT_SENSOR),
        read("location.fresh", "android.location.LocationManager.getCurrentLocation", A.Location::class, COARSE_LOCATION, H.LOCATION_PROVIDER),
        read("accessibility.get", "android.view.accessibility.AccessibilityManager.isEnabled"),
        read("control.get", "android.service.controls.ControlsProviderService.createPublisherFor", A.LivingLight::class, CONTROL_BACKEND),
        write("control.set", "android.service.controls.ControlsProviderService.performControlAction", "Own backend applied and published matching state", A.SwitchLight::class, CONTROL_BACKEND),
        write("widget.update", "android.appwidget.AppWidgetManager.updateAppWidget", "Bound widget and submitted text, not rendering", A.Widget::class),

        read("emergency.check", "$PHONE.isEmergencyNumber", A.Number::class, hardware = H.CALLING),
        read("smsInbox.read", "$RESOLVER.query", A.LatestSms::class, RESTRICTED_READ_SMS, H.MESSAGING),
        read("phone.sim", "$PHONE.getSimState", A.Sim::class, hardware = H.SUBSCRIPTION),
        read("phone.subscription", "android.telephony.SubscriptionManager.getActiveSubscriptionInfoList", grant = PHONE_STATE_OR_CARRIER, hardware = H.SUBSCRIPTION),
        read("phone.number", "android.telephony.SubscriptionManager.getPhoneNumber", A.Line::class, PHONE_NUMBERS_OR_CARRIER, H.SUBSCRIPTION, 33),
        write("call.placeCall", "android.telecom.TelecomManager.placeCall", "CALL_PHONE and READ_PHONE_STATE; matching active SIM, non-emergency number and connected callback", A.Number::class, CALL_PHONE, H.CALLING),
        write("sms.send", "android.telephony.SmsManager.sendTextMessage", "SEND_SMS and READ_PHONE_STATE; separate matching sent and delivery callbacks per part and SIM", A.Sms::class, RESTRICTED_SEND_SMS, H.MESSAGING),
        read("instances.read", "android.provider.CalendarContract.Instances.query", A.CalendarRange::class, READ_CALENDAR),
        read("function.metadata", "$FUNCTION.isAppFunctionEnabled", A.FunctionMetadata::class, sdk = 36),
        write("function.execute", "$FUNCTION.executeAppFunction", "Authorized schema, matching record id and title callback", A.RecordFunction::class, EXECUTE_APP_FUNCTIONS, sdk = 36),
        read("account.visible", "$ACCOUNT.getAccounts", grant = VISIBLE_ACCOUNTS_OR_AUTHENTICATOR),
        write("account.add", "$ACCOUNT.addAccountExplicitly", "Only requested own account added", A.Account::class, AUTHENTICATOR_SIGNATURE),
        write("account.change", "$ACCOUNT.renameAccount", "Only requested own account renamed", A.RenameAccount::class, AUTHENTICATOR_SIGNATURE),
        write("account.remove", "$ACCOUNT.removeAccountExplicitly", "Only requested own account removed", A.Account::class, AUTHENTICATOR_SIGNATURE),
        read("role.held", "android.app.role.RoleManager.isRoleHeld", A.Dialer::class),

        exclude("secure.write", "android.provider.Settings.Secure", "보안 설정 쓰기는 일반 앱에 허용되지 않아요."),
        exclude("global.write", "android.provider.Settings.Global", "일반 앱은 전역 설정을 읽을 수만 있어요."),
        exclude("wifi.toggle", "android.net.wifi.WifiManager", "일반 앱은 와이파이를 직접 켜거나 끌 수 없어요."),
        exclude("cellular.toggle", PHONE, "모바일 데이터 변경에는 통신사 또는 시스템 권한이 필요해요.", 31),
        exclude("bluetooth.toggle", "android.bluetooth.BluetoothAdapter", "블루투스 변경에는 시스템 권한이나 사용자 확인 화면이 필요해요."),
        exclude("nfc.toggle", "android.nfc.NfcAdapter", "NFC 변경에는 보안 설정 쓰기 권한이 필요해요.", 36),
        exclude("hotspot.toggle", "android.net.TetheringManager", "인터넷 공유에는 시스템 테더링 권한이 필요해요.", 36),
        exclude("function.foreign", FUNCTION, "다른 앱이 공개하고 허용한 기능만 실행할 수 있어요.", 36),
        exclude("policy.grant", NOTIFY, "방해 금지 제어 권한은 설정에서 직접 허용해야 해요."),
        exclude("clock.list", CLOCK, "기본 시계 앱의 전체 알람은 시계 화면에서만 확인할 수 있어요."),
        exclude("clock.edit", CLOCK, "기본 시계 앱의 기존 알람을 지정해 수정하고 확인할 수 없어요."),
        exclude("projection.capture", "android.media.projection.MediaProjectionManager", "화면 녹화에는 사용자 동의 화면이 필요해요."),
        exclude("document.pick", INTENT, "문서는 선택 화면에서 직접 골라야 해요."),
        exclude("document.pickerCreate", INTENT, "저장 위치는 선택 화면에서 직접 정해야 해요."),
        exclude("wallpaper.preview", WALL, "배경화면 미리보기는 별도 확인 화면이 필요해요."),
        exclude("contact.pick", INTENT, "연락처는 선택 화면에서 직접 골라야 해요."),
        exclude("sms.compose", INTENT, "문자 작성 창에서는 직접 전송해야 해요."),
        exclude("role.grant", "android.app.role.RoleManager", "기본 앱 역할은 사용자가 직접 허용해야 해요."),
        exclude("call.dial", INTENT, "번호 입력 창에서는 직접 전화를 걸어야 해요."),
        exclude("accessibility.click", "android.view.accessibility.AccessibilityNodeInfo", "다른 앱의 버튼을 대신 누를 수 없어요."),
        exclude("screenshot.take", "android.accessibilityservice.AccessibilityService", "다른 앱 화면을 직접 캡처할 수 없어요."),
        exclude("screen.split", "android.accessibilityservice.AccessibilityService", "다른 앱을 분할 화면으로 직접 전환할 수 없어요."),
        exclude("app.browse", INTENT, "다른 앱의 내부 화면을 대신 탐색할 수 없어요."),
        exclude("smsProvider.write", "android.provider.Telephony.Sms", "문자 기록은 기본 문자 앱이나 시스템만 수정할 수 있어요."),
        exclude("instances.write", "android.provider.CalendarContract.Instances", "반복 일정의 인스턴스 목록은 읽기 전용이에요."),
        exclude("clock.datedAlarm", CLOCK, "기본 시계 앱에 특정 날짜의 일회성 알람을 지정할 수 없어요."),
        exclude("note.dump", INTENT, "다른 앱의 비공개 메모를 읽을 권한이 없어요."),
    ))

    private val byId = all.associateBy { it.id }.also { check(it.size == all.size) }
    operator fun get(id: String): PhoneTool? = byId[id]
}
