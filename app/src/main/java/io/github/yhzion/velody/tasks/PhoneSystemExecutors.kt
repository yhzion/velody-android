package io.github.yhzion.velody.tasks

import android.Manifest.permission as Permission
import android.app.Activity
import android.app.AlarmManager
import android.app.NotificationManager
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothManager
import android.content.ComponentName
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.database.sqlite.SQLiteDatabase
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.hardware.display.DisplayManager
import android.location.Location
import android.location.LocationManager
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.Uri
import android.net.wifi.WifiManager
import android.nfc.NfcManager
import android.os.Build
import android.os.CancellationSignal
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.provider.Settings
import android.service.controls.Control
import android.service.controls.ControlsProviderService
import android.service.controls.DeviceTypes
import android.service.controls.actions.BooleanAction
import android.service.controls.actions.ControlAction
import android.service.controls.templates.ToggleTemplate
import android.telephony.ServiceState
import android.telephony.SubscriptionManager
import android.telephony.TelephonyManager
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
import android.view.accessibility.AccessibilityManager
import android.widget.FrameLayout
import android.widget.RemoteViews
import android.widget.TextView
import io.github.yhzion.velody.tasks.PhoneArgs as A
import io.github.yhzion.velody.tasks.PhoneTool.Grant as G
import io.github.yhzion.velody.tasks.PhoneTool.Hardware as H
import io.github.yhzion.velody.tasks.ToolResult.Answer
import io.github.yhzion.velody.tasks.ToolResult.Evidence
import io.github.yhzion.velody.tasks.ToolResult.Stage
import io.github.yhzion.velody.tasks.ToolResult.Unavailable
import java.time.Instant
import java.time.ZoneId
import java.util.Collections
import java.util.concurrent.Flow
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

private fun missing() = Unavailable("현재 대상이나 상태를 확인할 수 없어요.")
private fun uncertain() = ToolResult.Unverified(Stage.VERIFY)
private fun observed(matches: Boolean, evidence: Evidence = Evidence.READBACK): ToolResult =
    if (matches) ToolResult.Verified(evidence) else uncertain()
private fun Boolean.state() = if (this) "켜짐" else "꺼짐"
private fun localTime(ms: Long) = Instant.ofEpochMilli(ms).atZone(ZoneId.systemDefault()).toString()

internal class PreparedSystemCommand internal constructor(val command: PhoneCommand)

// One instance per controller. The caller owns approval; never manufacture a command from a
// service name or a parcel. Retained handles and their callbacks are confined to the main looper.
internal class PhoneSystemExecutors(
    private val context: Context,
    private val activity: () -> Activity? = { context as? Activity },
    private val controls: () -> ControlsProviderService? = { null },
) : PhoneToolExecutor {
    companion object {
        val supportedIds: Set<String> = Collections.unmodifiableSet(setOf(
            "system.get", "system.put", "brightness.read", "brightness.write", "secure.get", "global.get",
            "network.active", "network.links", "network.capabilities", "network.request", "network.release",
            "wifi.state", "bluetooth.state", "bluetooth.bonds", "nfc.enabled", "cellular.service",
            "volume.get", "volume.set", "mute.get", "mute.set", "ringer.get", "ringer.set", "dnd.get", "dnd.set",
            "torch.get", "torch.set", "focus.obtain", "focus.release", "vibrator.state", "vibrator.vibrate", "vibrator.cancel",
            "alarm.next", "alarm.list", "alarm.create", "alarm.change", "alarm.cancel",
            "timer.list", "timer.create", "timer.change", "timer.cancel", "display.list", "window.metrics",
            "window.brightness", "window.brightnessSet", "flags.set", "flags.clear", "wake.acquire", "wake.release",
            "sensor.event", "location.fresh", "accessibility.get", "control.get", "control.set", "widget.update",
        ))
        private const val WAIT_MS = 3_000L
    }

    private val handler by lazy { Handler(Looper.getMainLooper()) }
    private inline fun <reified T : Any> service(): T = context.getSystemService(T::class.java)
        ?: throw UnsupportedOperationException()
    private fun allowed(name: String) = context.checkSelfPermission(name) == PackageManager.PERMISSION_GRANTED
    private fun foreground() = activity()?.takeIf {
        it.packageName == context.packageName && !it.isFinishing && !it.isDestroyed && it.hasWindowFocus() &&
            it.window.decorView.run { isAttachedToWindow && isShown && windowVisibility == View.VISIBLE }
    }

    private fun grant(g: G, a: A): Boolean = when (g) {
        G.WRITE_SETTINGS -> Settings.System.canWrite(context)
        G.NETWORK_STATE -> allowed(Permission.ACCESS_NETWORK_STATE)
        G.CHANGE_NETWORK_AND_READ -> allowed(Permission.CHANGE_NETWORK_STATE) && allowed(Permission.ACCESS_NETWORK_STATE)
        G.CHANGE_NETWORK -> allowed(Permission.CHANGE_NETWORK_STATE)
        G.WIFI_STATE -> allowed(Permission.ACCESS_WIFI_STATE)
        G.BLUETOOTH -> allowed(Permission.BLUETOOTH)
        G.BLUETOOTH_CONNECT -> Build.VERSION.SDK_INT >= 31 && allowed(Permission.BLUETOOTH_CONNECT)
        G.NFC -> allowed(Permission.NFC)
        G.PHONE_STATE_AND_COARSE_LOCATION -> allowed(Permission.READ_PHONE_STATE) && allowed(Permission.ACCESS_COARSE_LOCATION)
        G.NOTIFICATION_POLICY_ACCESS -> service<NotificationManager>().isNotificationPolicyAccessGranted
        G.POLICY_IF_CROSSING_DND -> {
            val crossing = a is A.Ringer && ((service<AudioManager>().ringerMode == AudioManager.RINGER_MODE_SILENT) !=
                (a.value == A.RingMode.SILENT))
            allowed(Permission.MODIFY_AUDIO_SETTINGS) && (!crossing || service<NotificationManager>().isNotificationPolicyAccessGranted)
        }
        G.CAMERA -> allowed(Permission.CAMERA)
        G.VIBRATE -> allowed(Permission.VIBRATE)
        G.EXACT_ALARMS -> Build.VERSION.SDK_INT < 31 || service<AlarmManager>().canScheduleExactAlarms()
        G.WAKE_LOCK -> allowed(Permission.WAKE_LOCK)
        G.COARSE_LOCATION -> allowed(Permission.ACCESS_COARSE_LOCATION)
        G.CONTROL_BACKEND -> ownControls() != null
        else -> false
    }

    private fun hardware(h: H): Boolean = when (h) {
        H.WIFI -> context.packageManager.hasSystemFeature(PackageManager.FEATURE_WIFI)
        H.BLUETOOTH -> context.packageManager.hasSystemFeature(PackageManager.FEATURE_BLUETOOTH)
        H.NFC -> context.packageManager.hasSystemFeature(PackageManager.FEATURE_NFC)
        H.TELEPHONY -> context.packageManager.hasSystemFeature(PackageManager.FEATURE_TELEPHONY)
        H.REAR_FLASH -> rearFlashes().isNotEmpty()
        H.VIBRATOR -> vibrator().hasVibrator()
        H.LIGHT_SENSOR -> service<SensorManager>().getDefaultSensor(Sensor.TYPE_LIGHT) != null
        H.LOCATION_PROVIDER -> provider() != null
        else -> false
    }

    // Identity keys prevent token substitution. Abandoned reviews need not retain handles.
    private val issued = Collections.synchronizedMap(java.util.WeakHashMap<PreparedSystemCommand, Any>())

    fun hasScheduleReceiver() = SystemSchedules(context).declared()

    suspend fun prepare(command: PhoneCommand): PreparedSystemCommand? {
        val binding = withContext(dispatcher(command)) { snapshot(command) } ?: return null
        return PreparedSystemCommand(command).also { issued[it] = binding }
    }

    fun current(prepared: PreparedSystemCommand): Boolean {
        val expected = issued[prepared] ?: return false
        if (snapshot(prepared.command) != expected) {
            issued.remove(prepared)
            return false
        }
        return issued.containsKey(prepared)
    }

    suspend fun dispatch(prepared: PreparedSystemCommand): ToolResult {
        val expected = issued.remove(prepared) ?: return ToolResult.Ambiguous
        return runCommand(prepared.command, expected)
    }

    private fun dispatcher(c: PhoneCommand) = when (c.tool.id.substringBefore('.')) {
        "system", "secure", "global", "brightness", "alarm", "timer", "cellular", "bluetooth" -> Dispatchers.IO
        else -> Dispatchers.Main.immediate
    }

    private fun snapshot(c: PhoneCommand): Any? {
        val tool = c.tool
        if (tool.mode == PhoneTool.Mode.X || tool.id !in supportedIds || PhoneToolCatalog[tool.id] !== tool) return null
        return try {
            if (tool.availability(Build.VERSION.SDK_INT, { grant(it, c.args) }, { false }, ::hardware) != ToolAvailability.AVAILABLE) {
                return null
            }
            binding(c)
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
    }

    // Fixed selectors live in the immutable command. Pin the mutable part separately:
    // old value/route, window token, provider, ledger revision or the retained handle.
    private fun binding(c: PhoneCommand): Any? {
        val id = c.tool.id
        val a = c.args
        return when (id) {
            "system.put", "brightness.write" -> {
                a as A.Put
                val name = if (id == "system.put") {
                    if (a.key != A.Key.SCREEN_OFF_TIMEOUT || c.target != "화면 자동 꺼짐 시간" ||
                        a.value !in 1000..86_400_000 || a.value % 1000 != 0) return null
                    Settings.System.SCREEN_OFF_TIMEOUT
                } else {
                    if (a.key != A.Key.SCREEN_BRIGHTNESS || c.target != "시스템 화면 밝기" || a.value !in 1..255) return null
                    Settings.System.SCREEN_BRIGHTNESS
                }
                name to Settings.System.getString(context.contentResolver, name)
            }
            "network.active", "network.links", "network.capabilities" -> service<ConnectivityManager>().activeNetwork
            "network.request" -> {
                a as A.Network
                if (a.requestId <= 0 || leases.containsKey(a.requestId) || a.timeoutMs !in 1..300_000 ||
                    c.target != networkTarget(a.requestId)) return null
                service<ConnectivityManager>()
            }
            "network.release" -> {
                a as A.Request
                leases[a.requestId]?.takeIf { it.end > SystemClock.elapsedRealtime() && c.target == networkTarget(a.requestId) }
            }
            "bluetooth.state", "bluetooth.bonds" -> service<BluetoothManager>().adapter
            "nfc.enabled" -> service<NfcManager>().defaultAdapter
            "cellular.service" -> (a as A.Line).subscriptionId.takeIf { it > 0 && c.target == "${it}번 회선의 이동통신 서비스 상태" }
            "volume.get", "mute.get" -> outputs(service<AudioManager>())
            "volume.set", "mute.set", "ringer.set" -> {
                val audio = service<AudioManager>()
                if (audio.isVolumeFixed) return null
                if (a is A.Ringer) {
                    if (c.target != "벨소리 모드" || a.value == A.RingMode.VIBRATE && !vibrator().hasVibrator()) return null
                    return audio.ringerMode
                }
                val stream = AudioManager.STREAM_MUSIC
                if (a is A.Volume && (c.target != "미디어 음량" || a.value !in audio.getStreamMinVolume(stream)..audio.getStreamMaxVolume(stream))) return null
                if (a is A.Mute && c.target != "미디어 음소거") return null
                Triple(outputs(audio), audio.getStreamVolume(stream), audio.isStreamMute(stream))
            }
            "dnd.set" -> service<NotificationManager>().currentInterruptionFilter.takeIf { c.target == "이 앱의 방해 금지 모드" }
            "torch.get", "torch.set" -> rearFlashes().singleOrNull()?.takeIf { id == "torch.get" || c.target == "후면 손전등" }
            "focus.obtain", "focus.release" -> {
                if (c.target != "이 앱의 안내 음성용 오디오 포커스") return null
                if (id == "focus.release") retainedFocus else if (retainedFocus != null) null
                else if (Build.VERSION.SDK_INT >= 35) foreground() else service<AudioManager>()
            }
            "vibrator.vibrate" -> foreground()?.takeIf { c.target == "휴대전화 진동" &&
                (a as A.Vibration).milliseconds in 1..10_000 && vibrationEnd <= SystemClock.elapsedRealtime() }
            "vibrator.cancel" -> vibrationEnd.takeIf { c.target == "이 앱의 진동" && it > SystemClock.elapsedRealtime() }
            "window.metrics", "window.brightness", "window.brightnessSet", "flags.set", "flags.clear" -> {
                val window = foreground()?.window ?: return null
                val token = window.decorView.windowToken ?: return null
                if (a is A.Brightness) {
                    if (c.target != "현재 앱 창 밝기" || a.fraction !in 0f..1f) return null
                    Triple(window, token, window.attributes.screenBrightness)
                } else {
                    if (a is A.KeepScreenOn && c.target != "현재 앱 창의 화면 켜짐 유지") return null
                    Triple(window, token, window.attributes.flags and FLAG_KEEP_SCREEN_ON)
                }
            }
            "wake.acquire", "wake.release" -> {
                if (c.target != "이 앱의 CPU 절전 방지") return null
                val active = lock?.takeIf { it.isHeld }
                if (a is A.Wake) {
                    if (a.timeoutMs !in 1..300_000 || active != null) return null
                    service<PowerManager>()
                } else active
            }
            "sensor.event" -> foreground()?.let { it to service<SensorManager>().getDefaultSensor(Sensor.TYPE_LIGHT) }
            "location.fresh" -> foreground()?.let { it to provider() }
            "control.get", "control.set" -> ownControls()?.takeIf { id == "control.get" || c.target == "이 앱이 제공하는 거실 조명" }
            "widget.update" -> {
                a as A.Widget
                if (a.widgetId <= 0 || a.text.isBlank() || a.text.length > 160 || c.target != "이 앱의 ${a.widgetId}번 위젯") return null
                boundWidget(AppWidgetManager.getInstance(context), a.widgetId)
            }
            "alarm.create", "alarm.change", "alarm.cancel", "timer.create", "timer.change", "timer.cancel" ->
                SystemSchedules(context).snapshot(c)
            else -> if (c.tool.mode == PhoneTool.Mode.R) c else null
        }
    }

    // Convenience for direct reads and already-approved commands only.
    override suspend fun execute(command: PhoneCommand): ToolResult = runCommand(command, null)

    private suspend fun runCommand(command: PhoneCommand, expected: Any?): ToolResult {
        val tool = command.tool
        if (tool.mode == PhoneTool.Mode.X || tool.id !in supportedIds || PhoneToolCatalog[tool.id] !== tool) {
            return Unavailable(tool.reason ?: "이 시스템 작업은 지원하지 않아요.")
        }
        return withContext(dispatcher(command)) {
            try {
                val availability = tool.availability(Build.VERSION.SDK_INT, { grant(it, command.args) }, { false }, ::hardware)
                when (availability) {
                    ToolAvailability.AVAILABLE -> {
                        if (expected != null && binding(command) != expected) return@withContext ToolResult.Ambiguous
                        currentCoroutineContext().ensureActive()
                        dispatch(command, expected)
                    }
                    ToolAvailability.HARDWARE -> Unavailable("사용할 수 있는 장치나 센서가 없어요.")
                    ToolAvailability.SDK -> Unavailable("이 안드로이드 버전에서는 지원하지 않아요.")
                    ToolAvailability.GRANT -> Unavailable(when (tool.grant) {
                        G.CONTROL_BACKEND -> "권한이 있는 이 앱의 조명 제공 서비스가 없어요."
                        G.EXACT_ALARMS -> "정확한 알람 예약 권한이 필요해요."
                        G.WRITE_SETTINGS -> "시스템 설정 변경 권한이 필요해요."
                        else -> "이 작업에 필요한 권한이 없어요."
                    })
                    else -> missing()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: SecurityException) {
                Unavailable("권한이나 기기 정책 때문에 사용할 수 없어요.")
            } catch (_: Settings.SettingNotFoundException) {
                Unavailable("해당 설정 값이 없어요.")
            } catch (_: PackageManager.NameNotFoundException) {
                Unavailable("이 앱에 등록된 대상이 없어요.")
            } catch (_: UnsupportedOperationException) {
                missing()
            } catch (_: Exception) {
                if (tool.mode == PhoneTool.Mode.R) ToolResult.Failed(Stage.READ) else uncertain()
            }
        }
    }

    private suspend fun dispatch(c: PhoneCommand, expected: Any?): ToolResult {
        val id = c.tool.id
        val a = c.args
        return when (id) {
            "system.get", "system.put", "brightness.read", "brightness.write", "secure.get", "global.get" -> settings(c)
            "network.active", "network.links", "network.capabilities" -> network(id)
            "network.request" -> request(c, a as A.Network)
            "network.release" -> {
                val number = (a as A.Request).requestId
                if (c.target != networkTarget(number)) return ToolResult.Ambiguous
                val lease = leases[number] ?: return missing()
                observed(release(number, lease))
            }
            "wifi.state" -> Answer("와이파이: " + when (service<WifiManager>().wifiState) {
                WifiManager.WIFI_STATE_ENABLED -> "켜짐"
                WifiManager.WIFI_STATE_DISABLED -> "꺼짐"
                WifiManager.WIFI_STATE_ENABLING -> "켜는 중"
                WifiManager.WIFI_STATE_DISABLING -> "끄는 중"
                else -> "알 수 없음"
            })
            "bluetooth.state", "bluetooth.bonds" -> bluetooth(id)
            "nfc.enabled" -> Answer("NFC: " + (service<NfcManager>().defaultAdapter ?: return missing()).isEnabled.state())
            "cellular.service" -> cellular(c, (a as A.Line).subscriptionId)
            "volume.get", "volume.set", "mute.get", "mute.set", "ringer.get", "ringer.set" -> audio(c)
            "dnd.get", "dnd.set" -> policy(c)
            "torch.get", "torch.set" -> torch(c, expected)
            "focus.obtain", "focus.release" -> focus(c)
            "vibrator.state", "vibrator.vibrate", "vibrator.cancel" -> vibration(c)
            "alarm.next" -> Answer(service<AlarmManager>().nextAlarmClock?.let { "다음 알람: ${localTime(it.triggerTime)}" }
                ?: "다음 알람이 없어요.")
            "alarm.list", "alarm.create", "alarm.change", "alarm.cancel",
            "timer.list", "timer.create", "timer.change", "timer.cancel" ->
                SystemSchedules(context).execute(c, expected as? SystemSchedules.Binding)
            "display.list" -> Answer(service<DisplayManager>().displays.joinToString { "${it.displayId}번 ${it.name}" }
                .ifEmpty { "표시 가능한 디스플레이가 없어요." })
            "window.metrics", "window.brightness", "window.brightnessSet", "flags.set", "flags.clear" -> window(c, expected)
            "wake.acquire", "wake.release" -> wake(c)
            "sensor.event" -> light()
            "location.fresh" -> location()
            "accessibility.get" -> Answer("접근성 서비스: ${service<AccessibilityManager>().isEnabled.state()}")
            "control.get", "control.set" -> control(c, expected)
            "widget.update" -> widget(c, a as A.Widget, expected)
            else -> missing()
        }
    }

    private fun settings(c: PhoneCommand): ToolResult {
        val resolver = context.contentResolver
        val key = when (c.tool.id) {
            "system.get", "system.put" -> A.Key.SCREEN_OFF_TIMEOUT
            "brightness.read", "brightness.write" -> A.Key.SCREEN_BRIGHTNESS
            "secure.get" -> A.Key.ACCESSIBILITY_ENABLED
            else -> A.Key.AIRPLANE_MODE_ON
        }
        val a = c.args
        if (a is A.Setting && a.key != key || a is A.Put && a.key != key) return ToolResult.Ambiguous
        val timeout = key == A.Key.SCREEN_OFF_TIMEOUT
        val name = when (key) {
            A.Key.ACCESSIBILITY_ENABLED -> return Answer("접근성 사용 설정: ${Settings.Secure.getInt(resolver, Settings.Secure.ACCESSIBILITY_ENABLED)}")
            A.Key.AIRPLANE_MODE_ON -> return Answer("비행기 모드 설정: ${Settings.Global.getInt(resolver, Settings.Global.AIRPLANE_MODE_ON)}")
            A.Key.SCREEN_OFF_TIMEOUT -> Settings.System.SCREEN_OFF_TIMEOUT
            A.Key.SCREEN_BRIGHTNESS -> Settings.System.SCREEN_BRIGHTNESS
        }
        if (c.target != (if (timeout) "화면 자동 꺼짐 시간" else "시스템 화면 밝기")) return ToolResult.Ambiguous
        if (a !is A.Put) return Answer("${c.target}: ${Settings.System.getInt(resolver, name)}" + if (timeout) "밀리초" else "")
        if (if (timeout) a.value !in 1000..86_400_000 || a.value % 1000 != 0 else a.value !in 1..255) return missing()
        if (!Settings.System.canWrite(context)) return missing()
        if (!Settings.System.putInt(resolver, name, a.value)) return ToolResult.Failed(Stage.DISPATCH)
        return observed(Settings.System.getInt(resolver, name, Int.MIN_VALUE) == a.value)
    }

    private fun network(id: String): ToolResult {
        val cm = service<ConnectivityManager>()
        val active = cm.activeNetwork ?: return missing()
        val text = when (id) {
            "network.active" -> "기본 네트워크: $active"
            "network.links" -> cm.getLinkProperties(active)?.let {
                "인터페이스 ${it.interfaceName}, 주소 ${it.linkAddresses.joinToString()}, DNS ${it.dnsServers.joinToString()}"
            }
            else -> cm.getNetworkCapabilities(active)?.let {
                val transports = buildList {
                    if (it.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) add("와이파이")
                    if (it.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) add("이동통신")
                    if (it.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) add("VPN")
                    if (it.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) add("유선")
                    if (it.hasTransport(NetworkCapabilities.TRANSPORT_BLUETOOTH)) add("블루투스")
                }
                "${transports.joinToString().ifEmpty { "기타 전송" }}, 인터넷 기능: " +
                    it.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET).state() +
                    ", 연결 검증: " + it.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED).state()
            }
        } ?: return missing()
        return if (cm.activeNetwork == active) Answer(text) else ToolResult.Ambiguous
    }

    private class Lease(val manager: ConnectivityManager, val end: Long) : ConnectivityManager.NetworkCallback() {
        val available = CompletableDeferred<Network?>()
        override fun onAvailable(network: Network) { available.complete(network) }
        override fun onUnavailable() { available.complete(null) }
    }
    private val leases = java.util.concurrent.ConcurrentHashMap<Int, Lease>()
    private fun networkTarget(id: Int) = "이 앱의 와이파이 연결 요청 ${id}번"
    private fun release(id: Int, lease: Lease): Boolean {
        if (leases[id] !== lease) return false
        lease.manager.unregisterNetworkCallback(lease)
        handler.removeCallbacksAndMessages(lease)
        lease.available.complete(null)
        return leases.remove(id) === lease && !leases.containsKey(id)
    }

    private suspend fun request(c: PhoneCommand, a: A.Network): ToolResult {
        val id = a.requestId
        if (id <= 0 || c.target != networkTarget(id) || leases.containsKey(id)) return ToolResult.Ambiguous
        if (a.timeoutMs !in 1..300_000) return missing()
        val cm = service<ConnectivityManager>()
        val request = NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_WIFI).build()
        val lease = Lease(cm, SystemClock.elapsedRealtime() + a.timeoutMs)
        try {
            cm.requestNetwork(request, lease, handler, a.timeoutMs)
        } catch (_: SecurityException) {
            return Unavailable("네트워크 요청 권한이 없어요.")
        }
        leases[id] = lease
        var retain = false
        try {
            if (!handler.postDelayed({
                    try { release(id, lease) } catch (_: RuntimeException) { lease.available.complete(null) }
                }, lease, a.timeoutMs.toLong())) return uncertain()
            val result = withTimeoutOrNull(minOf(WAIT_MS, a.timeoutMs.toLong())) { lease.available.await() }
            retain = result != null && leases[id] === lease && SystemClock.elapsedRealtime() < lease.end &&
                cm.getNetworkCapabilities(result)?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) == true
            return observed(retain, Evidence.CALLBACK)
        } finally {
            if (!retain) release(id, lease)
        }
    }

    private fun bluetooth(id: String): ToolResult {
        val adapter = service<BluetoothManager>().adapter ?: return missing()
        return try {
            val state = adapter.state
            if (id == "bluetooth.state") Answer("블루투스: " + when (state) {
                BluetoothAdapter.STATE_OFF -> "꺼짐"
                BluetoothAdapter.STATE_ON -> "켜짐"
                BluetoothAdapter.STATE_TURNING_ON -> "켜는 중"
                BluetoothAdapter.STATE_TURNING_OFF -> "끄는 중"
                else -> "알 수 없음"
            }) else {
                if (state != BluetoothAdapter.STATE_ON) return missing()
                val names = adapter.bondedDevices?.map { it.name ?: it.address } ?: return missing()
                if (adapter.state != state) return missing()
                Answer("페어링한 기기: " + names.sorted().joinToString().ifEmpty { "없음" })
            }
        } catch (_: SecurityException) { missing() }
    }

    // Optional capabilities: the current manifest deliberately has no phone or vibration
    // grants. Recheck at the point of use even after the catalog's availability check.
    @androidx.annotation.RequiresPermission(allOf = [Permission.READ_PHONE_STATE, Permission.ACCESS_COARSE_LOCATION], conditional = true)
    private fun cellular(c: PhoneCommand, line: Int): ToolResult {
        if (line <= 0 || c.target != "${line}번 회선의 이동통신 서비스 상태") return ToolResult.Ambiguous
        if (!allowed(Permission.READ_PHONE_STATE) || !allowed(Permission.ACCESS_COARSE_LOCATION)) {
            return Unavailable("전화 상태와 대략적인 위치 권한이 필요해요.")
        }
        return try {
            val subs = service<SubscriptionManager>()
            if (subs.getActiveSubscriptionInfo(line)?.subscriptionId != line) return missing()
            val phone = service<TelephonyManager>().createForSubscriptionId(line)
            val state = phone.serviceState?.state ?: return missing()
            if (subs.getActiveSubscriptionInfo(line)?.subscriptionId != line) return ToolResult.Ambiguous
            Answer("${c.target}: " + when (state) {
                ServiceState.STATE_IN_SERVICE -> "사용 가능"
                ServiceState.STATE_OUT_OF_SERVICE -> "서비스 범위 밖"
                ServiceState.STATE_EMERGENCY_ONLY -> "긴급 통화만 가능"
                ServiceState.STATE_POWER_OFF -> "전원 꺼짐"
                else -> "알 수 없음"
            })
        } catch (_: SecurityException) { missing() }
    }

    private fun outputs(am: AudioManager) = if (Build.VERSION.SDK_INT >= 33) {
        am.getAudioDevicesForAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build()).map { it.id }
    } else am.getDevices(AudioManager.GET_DEVICES_OUTPUTS).map { it.id }

    private fun audio(c: PhoneCommand): ToolResult {
        val am = service<AudioManager>()
        val stream = AudioManager.STREAM_MUSIC
        when (c.tool.id) {
            "volume.get" -> return Answer("미디어 음량: ${am.getStreamVolume(stream)}단계")
            "mute.get" -> return Answer("미디어 음소거: ${am.isStreamMute(stream).state()}")
            "ringer.get" -> return Answer("벨소리 모드: " + when (am.ringerMode) {
                AudioManager.RINGER_MODE_NORMAL -> "소리"
                AudioManager.RINGER_MODE_VIBRATE -> "진동"
                AudioManager.RINGER_MODE_SILENT -> "무음"
                else -> return missing()
            })
        }
        if (am.isVolumeFixed) return Unavailable("음량이 고정된 기기예요.")
        val a = c.args
        if (a is A.Ringer) {
            if (c.target != "벨소리 모드") return ToolResult.Ambiguous
            val mode = when (a.value) {
                A.RingMode.SILENT -> AudioManager.RINGER_MODE_SILENT
                A.RingMode.NORMAL -> AudioManager.RINGER_MODE_NORMAL
                A.RingMode.VIBRATE -> if (vibrator().hasVibrator()) AudioManager.RINGER_MODE_VIBRATE else return missing()
            }
            if (!grant(G.POLICY_IF_CROSSING_DND, a)) return missing()
            am.ringerMode = mode
            return observed(am.ringerMode == mode)
        }
        val before = outputs(am)
        val matches = when (a) {
            is A.Volume -> {
                if (c.target != "미디어 음량") return ToolResult.Ambiguous
                if (a.value !in am.getStreamMinVolume(stream)..am.getStreamMaxVolume(stream)) return missing()
                am.setStreamVolume(stream, a.value, 0)
                am.getStreamVolume(stream) == a.value
            }
            is A.Mute -> {
                if (c.target != "미디어 음소거") return ToolResult.Ambiguous
                am.adjustStreamVolume(stream, if (a.value) AudioManager.ADJUST_MUTE else AudioManager.ADJUST_UNMUTE, 0)
                am.isStreamMute(stream) == a.value
            }
            else -> return missing()
        }
        return observed(matches && outputs(am) == before)
    }

    private fun policy(c: PhoneCommand): ToolResult {
        val manager = service<NotificationManager>()
        val before = manager.currentInterruptionFilter
        if (c.tool.id == "dnd.get") return Answer("현재 방해 금지 필터: " + when (before) {
            NotificationManager.INTERRUPTION_FILTER_ALL -> "모두 허용"
            NotificationManager.INTERRUPTION_FILTER_PRIORITY -> "우선순위 알림만"
            NotificationManager.INTERRUPTION_FILTER_ALARMS -> "알람만"
            NotificationManager.INTERRUPTION_FILTER_NONE -> "모두 차단"
            else -> return missing()
        })
        if (c.target != "이 앱의 방해 금지 모드") return ToolResult.Ambiguous
        if (!manager.isNotificationPolicyAccessGranted) return missing()
        val requested = NotificationManager.INTERRUPTION_FILTER_PRIORITY
        manager.setInterruptionFilter(requested)
        val after = manager.currentInterruptionFilter
        // Android 15+ exposes the combined filter, not the state of our implicit app rule.
        val implicitRule = Build.VERSION.SDK_INT >= 35 && context.applicationInfo.targetSdkVersion >= 35
        return observed(!implicitRule && manager.isNotificationPolicyAccessGranted && after == requested)
    }

    private fun rearFlashes(): List<String> {
        val cameras = service<CameraManager>()
        return cameras.cameraIdList.filter {
            val info = cameras.getCameraCharacteristics(it)
            info[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_BACK &&
                info[CameraCharacteristics.FLASH_INFO_AVAILABLE] == true
        }
    }

    private suspend fun torch(c: PhoneCommand, expected: Any?): ToolResult {
        val cameras = service<CameraManager>()
        val id = rearFlashes().singleOrNull() ?: return ToolResult.Ambiguous
        if (expected != null && expected != id) return ToolResult.Ambiguous
        val events = Channel<Boolean?>(Channel.CONFLATED)
        val listener = object : CameraManager.TorchCallback() {
            override fun onTorchModeChanged(cameraId: String, enabled: Boolean) {
                if (cameraId == id) events.trySend(enabled)
            }
            override fun onTorchModeUnavailable(cameraId: String) {
                if (cameraId == id) events.trySend(null)
            }
        }
        cameras.registerTorchCallback(listener, handler)
        try {
            // Consume the initial snapshot before dispatch. It is not evidence of a write.
            val before = withTimeoutOrNull(WAIT_MS) { events.receive() } ?: return missing()
            val a = c.args as? A.Torch ?: return Answer("후면 손전등: ${before.state()}")
            if (c.target != "후면 손전등" || rearFlashes().singleOrNull() != id) return ToolResult.Ambiguous
            if (context.checkSelfPermission(Permission.CAMERA) != PackageManager.PERMISSION_GRANTED) return missing()
            currentCoroutineContext().ensureActive()
            cameras.setTorchMode(id, a.enabled)
            val after = withTimeoutOrNull(WAIT_MS) { events.receive() }
            return observed(after == a.enabled && rearFlashes().singleOrNull() == id, Evidence.CALLBACK)
        } finally {
            cameras.unregisterTorchCallback(listener)
            events.close()
        }
    }

    @Volatile private var retainedFocus: AudioFocusRequest? = null
    private suspend fun focus(c: PhoneCommand): ToolResult {
        if (c.target != "이 앱의 안내 음성용 오디오 포커스") return ToolResult.Ambiguous
        val am = service<AudioManager>()
        if (c.tool.id == "focus.release") {
            val request = retainedFocus ?: return missing()
            val status = am.abandonAudioFocusRequest(request)
            if (status == AudioManager.AUDIOFOCUS_REQUEST_GRANTED && retainedFocus === request) retainedFocus = null
            return observed(status == AudioManager.AUDIOFOCUS_REQUEST_GRANTED && retainedFocus == null)
        }
        if (retainedFocus != null) return ToolResult.Ambiguous
        if (Build.VERSION.SDK_INT >= 35 && foreground() == null) return Unavailable("전면 앱에서만 포커스를 요청할 수 있어요.")
        val gained = CompletableDeferred<Boolean>()
        lateinit var request: AudioFocusRequest
        request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ASSISTANCE_NAVIGATION_GUIDANCE)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
            .setOnAudioFocusChangeListener({ change ->
                if (retainedFocus === request) {
                    if (change == AudioManager.AUDIOFOCUS_LOSS) retainedFocus = null
                    gained.complete(change == AudioManager.AUDIOFOCUS_GAIN)
                }
            }, handler).build()
        if (am.requestAudioFocus(request) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) return ToolResult.Failed(Stage.DISPATCH)
        retainedFocus = request
        // A synchronous grant need not generate a gain callback. Keep the exact handle for release.
        return try {
            val matched = withTimeoutOrNull(WAIT_MS) { gained.await() } == true
            observed(matched && retainedFocus === request, Evidence.CALLBACK)
        } catch (cancel: CancellationException) {
            if (retainedFocus === request) {
                retainedFocus = null
                am.abandonAudioFocusRequest(request)
            }
            throw cancel
        }
    }

    private fun vibrator() = if (Build.VERSION.SDK_INT >= 31) service<VibratorManager>().defaultVibrator else service<Vibrator>()
    @Volatile private var vibrationEnd = 0L
    @androidx.annotation.RequiresPermission(value = Permission.VIBRATE, conditional = true)
    private fun vibration(c: PhoneCommand): ToolResult {
        val device = vibrator()
        if (c.tool.id == "vibrator.state") return Answer(if (device.hasVibrator()) "진동 지원" else "진동 미지원")
        if (!allowed(Permission.VIBRATE)) return Unavailable("진동 권한이 필요해요.")
        when (val a = c.args) {
            is A.Vibration -> {
                if (c.target != "휴대전화 진동" || vibrationEnd > SystemClock.elapsedRealtime()) return ToolResult.Ambiguous
                if (a.milliseconds !in 1..10_000 || foreground() == null) return missing()
                val effect = VibrationEffect.createOneShot(a.milliseconds.toLong(), VibrationEffect.DEFAULT_AMPLITUDE)
                device.vibrate(effect)
                vibrationEnd = SystemClock.elapsedRealtime() + a.milliseconds
            }
            else -> {
                if (c.target != "이 앱의 진동" || vibrationEnd <= SystemClock.elapsedRealtime()) return missing()
                device.cancel()
                vibrationEnd = 0L
            }
        }
        // Neither void API reports the start or end of this caller's physical vibration.
        return uncertain()
    }

    @Volatile private var lock: PowerManager.WakeLock? = null
    private fun wake(c: PhoneCommand): ToolResult {
        if (c.target != "이 앱의 CPU 절전 방지") return ToolResult.Ambiguous
        val active = lock?.takeIf { it.isHeld }
        val a = c.args
        if (a is A.Wake) {
            if (a.timeoutMs !in 1..300_000 || active != null) return ToolResult.Ambiguous
            val own = service<PowerManager>().newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Velody:PhoneTool")
            own.setReferenceCounted(false)
            own.acquire(a.timeoutMs.toLong())
            lock = own
            return observed(own.isHeld)
        }
        if (active == null) return missing()
        active.release()
        val released = !active.isHeld
        if (released) lock = null
        return observed(released)
    }

    private fun window(c: PhoneCommand, expected: Any?): ToolResult {
        val owner = foreground() ?: return Unavailable("표시 중인 이 앱의 창이 없어요.")
        val window = owner.window
        if (expected is Triple<*, *, *> && (expected.first !== window || expected.second != window.decorView.windowToken)) {
            return ToolResult.Ambiguous
        }
        fun same() = foreground() === owner && owner.window === window
        when (c.tool.id) {
            "window.metrics" -> {
                val metrics = owner.windowManager.currentWindowMetrics
                val bounds = metrics.bounds
                val insets = metrics.windowInsets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
                return Answer("${bounds.width()} 곱하기 ${bounds.height()} 픽셀, 여백 ${insets.left}, ${insets.top}, ${insets.right}, ${insets.bottom}")
            }
            "window.brightness" -> {
                val value = window.attributes.screenBrightness
                return Answer(if (value < 0) "시스템 밝기를 따르고 있어요." else "창 밝기: ${value * 100}퍼센트")
            }
            "window.brightnessSet" -> {
                val value = (c.args as A.Brightness).fraction
                if (c.target != "현재 앱 창 밝기" || value !in 0f..1f || !same()) return ToolResult.Ambiguous
                window.attributes = android.view.WindowManager.LayoutParams().apply {
                    copyFrom(window.attributes)
                    screenBrightness = value
                }
                return observed(same() && window.attributes.screenBrightness == value)
            }
            else -> {
                if (c.target != "현재 앱 창의 화면 켜짐 유지" || !same()) return ToolResult.Ambiguous
                val keep = c.tool.id == "flags.set"
                if (keep) window.addFlags(FLAG_KEEP_SCREEN_ON) else window.clearFlags(FLAG_KEEP_SCREEN_ON)
                return observed(same() && (window.attributes.flags and FLAG_KEEP_SCREEN_ON != 0) == keep)
            }
        }
    }

    private suspend fun light(): ToolResult {
        val owner = foreground() ?: return missing()
        val manager = service<SensorManager>()
        val sensor = manager.getDefaultSensor(Sensor.TYPE_LIGHT) ?: return missing()
        val start = SystemClock.elapsedRealtimeNanos()
        val sample = CompletableDeferred<Float>()
        val listener = object : SensorEventListener {
            override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) = Unit
            override fun onSensorChanged(event: SensorEvent) {
                val lux = event.values.firstOrNull() ?: return
                if (event.sensor === sensor && event.timestamp in start..SystemClock.elapsedRealtimeNanos() &&
                    lux.isFinite() && lux >= 0) sample.complete(lux)
            }
        }
        if (!manager.registerListener(listener, sensor, SensorManager.SENSOR_DELAY_NORMAL, handler)) return missing()
        try {
            val lux = withTimeoutOrNull(WAIT_MS) { sample.await() } ?: return missing()
            return if (foreground() === owner) Answer("주변 밝기: $lux 럭스") else missing()
        } finally {
            manager.unregisterListener(listener, sensor)
        }
    }

    private fun provider(): String? {
        val manager = service<LocationManager>()
        if (!manager.isLocationEnabled) return null
        val enabled = manager.getProviders(true)
        return listOf(LocationManager.NETWORK_PROVIDER, LocationManager.GPS_PROVIDER).firstOrNull { it in enabled }
    }

    private suspend fun location(): ToolResult {
        val owner = foreground() ?: return missing()
        val provider = provider() ?: return missing()
        val signal = CancellationSignal()
        val fix = CompletableDeferred<Location?>()
        try {
            service<LocationManager>().getCurrentLocation(provider, signal, context.mainExecutor) { fix.complete(it) }
            val value = withTimeoutOrNull(10_000L) { fix.await() } ?: return missing()
            val timestamp = value.elapsedRealtimeNanos
            fun current() = timestamp > 0 && SystemClock.elapsedRealtimeNanos() - timestamp in
                0L..A.Location.maxAgeSeconds * 1_000_000_000L && allowed(Permission.ACCESS_COARSE_LOCATION)
            if (foreground() !== owner || value.provider != provider || !current() ||
                !value.hasAccuracy() || value.accuracy !in 0.01f..5000f || value.latitude !in -90.0..90.0 ||
                value.longitude !in -180.0..180.0) return missing()
            return Answer("대략적인 위치: 위도 %.2f, 경도 %.2f".format(java.util.Locale.KOREA, value.latitude, value.longitude), ::current)
        } catch (_: SecurityException) {
            return missing()
        } finally {
            signal.cancel()
        }
    }

    // The supplier returns only an already authorized live provider. Never bind to another app.
    private fun ownControls(): ControlsProviderService? {
        val service = controls() ?: return null
        if (service.packageName != context.packageName) return null
        val info = context.packageManager.getServiceInfo(ComponentName(context, service.javaClass), 0)
        return service.takeIf { info.enabled && info.applicationInfo.uid == context.applicationInfo.uid &&
            info.permission == "android.permission.BIND_CONTROLS" }
    }

    private suspend fun control(c: PhoneCommand, expected: Any?): ToolResult {
        val service = ownControls() ?: return missing()
        if (expected != null && expected !== service) return ToolResult.Ambiguous
        val id = A.LivingLight.id
        val events = Channel<Control>(Channel.CONFLATED)
        val subscription = AtomicReference<Flow.Subscription?>()
        val closed = java.util.concurrent.atomic.AtomicBoolean()
        val dispatched = java.util.concurrent.atomic.AtomicBoolean()
        val changes = Channel<Control>(Channel.CONFLATED)
        val subscriber = object : Flow.Subscriber<Control> {
            override fun onSubscribe(s: Flow.Subscription) {
                if (!subscription.compareAndSet(null, s) || closed.get()) s.cancel() else s.request(Long.MAX_VALUE)
            }
            override fun onNext(item: Control) {
                if (item.controlId == id) (if (dispatched.get()) changes else events).trySend(item)
            }
            override fun onError(throwable: Throwable) = onComplete()
            override fun onComplete() {
                events.close()
                changes.close()
            }
        }
        suspend fun next(source: Channel<Control>): ToggleTemplate? {
            val control = withTimeoutOrNull(WAIT_MS) { source.receiveCatching().getOrNull() } ?: return null
            if (control.status != Control.STATUS_OK || control.deviceType != DeviceTypes.TYPE_LIGHT) return null
            return control.controlTemplate as? ToggleTemplate
        }
        try {
            service.createPublisherFor(listOf(id)).subscribe(subscriber)
            val before = next(events) ?: return missing()
            val a = c.args as? A.SwitchLight ?: return Answer("거실 조명: ${before.isChecked.state()}")
            if (c.target != "이 앱이 제공하는 거실 조명" || ownControls() !== service) return ToolResult.Ambiguous
            val applied = CompletableDeferred<Int>()
            currentCoroutineContext().ensureActive()
            dispatched.set(true)
            service.performControlAction(id, BooleanAction(before.templateId, a.enabled)) { applied.complete(it) }
            val response = withTimeoutOrNull(WAIT_MS) { applied.await() } ?: return uncertain()
            if (response != ControlAction.RESPONSE_OK) return ToolResult.Failed(Stage.DISPATCH)
            val after = next(changes) ?: return uncertain()
            return observed(ownControls() === service && after.templateId == before.templateId &&
                after.isChecked == a.enabled, Evidence.CALLBACK)
        } finally {
            closed.set(true)
            events.close()
            changes.close()
            subscription.get()?.cancel()
        }
    }

    private fun boundWidget(manager: AppWidgetManager, id: Int): ComponentName? {
        val info = manager.getAppWidgetInfo(id) ?: return null
        val provider = info.provider
        if (provider.packageName != context.packageName || info.profile != android.os.Process.myUserHandle()) return null
        val receiver = context.packageManager.getReceiverInfo(provider, 0)
        return provider.takeIf { receiver.enabled && receiver.applicationInfo.uid == context.applicationInfo.uid &&
            id in manager.getAppWidgetIds(provider) }
    }

    private fun widget(c: PhoneCommand, a: A.Widget, expected: Any?): ToolResult {
        if (a.widgetId <= 0 || a.text.isBlank() || a.text.length > 160 || c.target != "이 앱의 ${a.widgetId}번 위젯") {
            return ToolResult.Ambiguous
        }
        val manager = AppWidgetManager.getInstance(context)
        fun bound() = boundWidget(manager, a.widgetId)
        val owner = bound() ?: return Unavailable("이 앱에 연결된 해당 위젯이 없어요.")
        if (expected != null && owner != expected) return ToolResult.Ambiguous
        val views = RemoteViews(context.packageName, android.R.layout.simple_list_item_1)
        views.setTextViewText(android.R.id.text1, a.text)
        if (bound() != owner) return ToolResult.Ambiguous
        manager.updateAppWidget(a.widgetId, views)
        // Inspect the submitted RemoteViews off-screen. This does not assert host rendering.
        val text = views.apply(context, FrameLayout(context)).findViewById<TextView>(android.R.id.text1)?.text
        return observed(bound() == owner && text?.toString() == a.text)
    }
}

// The ledger records our requests, never an enumeration of OS alarms. A previous boot's
// entries cannot prove a live schedule. No component is registered or launched here.
private class SystemSchedules(private val context: Context) {
    private val receiver = ComponentName(context.packageName, "io.github.yhzion.velody.tasks.PhoneScheduleReceiver")
    private val database = "phone-schedules.db"
    private val boot get() = Settings.Global.getInt(context.contentResolver, Settings.Global.BOOT_COUNT)

    fun declared(): Boolean = try {
        val info = context.packageManager.getReceiverInfo(receiver, 0)
        !info.exported && info.enabled && info.applicationInfo.uid == context.applicationInfo.uid
    } catch (_: PackageManager.NameNotFoundException) { false }

    private fun pending(kind: String, id: Int, revision: Long, flags: Int): PendingIntent? {
        val intent = Intent("${context.packageName}.PHONE_SCHEDULE").setComponent(receiver)
            .setData(Uri.Builder().scheme("velody-schedule").authority(context.packageName)
                .appendPath(kind).appendPath(id.toString()).appendPath(revision.toString()).build())
        return PendingIntent.getBroadcast(context, id, intent, PendingIntent.FLAG_IMMUTABLE or flags)
    }

    private fun list(db: SQLiteDatabase, kind: String): ToolResult {
        val now = if (kind == "alarm") System.currentTimeMillis() else SystemClock.elapsedRealtime()
        val entries = db.query("schedules", arrayOf("id", "due"), "kind=? AND boot=? AND cancelled=0 AND due>?",
            arrayOf(kind, boot.toString(), now.toString()), null, null, "due").use { cursor ->
            buildList {
                while (cursor.moveToNext()) {
                    val due = cursor.getLong(1)
                    val whenDue = if (kind == "alarm") localTime(due) else "${(due - now + 999) / 1000}초 남음"
                    add("${cursor.getInt(0)}번 $whenDue")
                }
            }
        }
        return Answer("앱 예약 기록: " + entries.joinToString().ifEmpty { "없음" })
    }

    data class Binding(val id: Int, val revision: Long, val boot: Int, val zone: ZoneId)

    fun snapshot(c: PhoneCommand): Binding? {
        if (!declared()) return null
        val kind = c.tool.id.substringBefore('.')
        val creating = c.tool.id.endsWith(".create")
        val zone = ZoneId.systemDefault()
        val number = when (val a = c.args) {
            is A.Alarm -> {
                if (a.at.zone != zone && a.at.zone != ZoneId.of("Asia/Seoul") ||
                    a.at.zone.rules.getValidOffsets(a.at.toLocalDateTime()).singleOrNull() != a.at.offset ||
                    a.at.toInstant().toEpochMilli() <= System.currentTimeMillis()) return null
                a.id
            }
            is A.Timer -> { if (a.durationSeconds !in 1..86_400) return null; a.id }
            is A.ScheduleId -> a.id
            else -> return null
        }
        val path = context.getDatabasePath(database)
        val count = boot
        if (!path.exists()) return if (creating) Binding(number ?: 1, 0, count, zone) else null
        SQLiteDatabase.openDatabase(path.path, null, SQLiteDatabase.OPEN_READONLY).use { db ->
            val id = number ?: db.rawQuery("SELECT COALESCE(MAX(id),0)+1 FROM schedules WHERE kind=?", arrayOf(kind)).use {
                it.moveToFirst()
                it.getLong(0).takeIf { value -> value in 1..999_999_999L }?.toInt() ?: return null
            }
            val now = if (kind == "alarm") System.currentTimeMillis() else SystemClock.elapsedRealtime()
            db.query("schedules", arrayOf("revision", "boot", "cancelled", "due"), "kind=? AND id=?",
                arrayOf(kind, id.toString()), null, null, null).use {
                if (!it.moveToFirst()) return if (creating) Binding(id, 0, count, zone) else null
                val live = it.getInt(1) == count && it.getInt(2) == 0 && it.getLong(3) > now
                if (live == creating || live && pending(kind, id, it.getLong(0), PendingIntent.FLAG_NO_CREATE) == null) return null
                return Binding(id, it.getLong(0), count, zone)
            }
        }
    }

    suspend fun execute(c: PhoneCommand, expected: Binding?): ToolResult {
        val kind = c.tool.id.substringBefore('.')
        val op = c.tool.id.substringAfter('.')
        val alarm = kind == "alarm"
        val a = c.args
        if (a is A.Schedules) {
            if (a.kind != (if (alarm) A.Kind.ALARM else A.Kind.TIMER)) return ToolResult.Ambiguous
            val path = context.getDatabasePath(database)
            if (!path.exists()) return Answer("앱 예약 기록이 없어요.")
            return SQLiteDatabase.openDatabase(path.path, null, SQLiteDatabase.OPEN_READONLY).use { list(it, kind) }
        }
        if (!declared()) return Unavailable("이 앱에 등록된 전용 알람 수신기가 없어요.")
        val number = when (a) {
            is A.Timer -> a.id
            is A.Alarm -> a.id
            is A.ScheduleId -> a.id
            else -> return missing()
        }
        val label = if (alarm) "기상 알람" else "요리 타이머"
        val target = if (number == null) "이 앱의 새 $label" else "이 앱의 $label ${number}번"
        if (c.target != target || (number == null && op != "create") || (number != null && number <= 0)) return ToolResult.Ambiguous
        if (a is A.Timer && a.durationSeconds !in 1..86_400) return missing()
        if (a is A.Alarm && (a.at.zone != ZoneId.systemDefault() && a.at.zone != ZoneId.of("Asia/Seoul") ||
            a.at.zone.rules.getValidOffsets(a.at.toLocalDateTime()).singleOrNull() != a.at.offset ||
            a.at.toInstant().toEpochMilli() <= System.currentTimeMillis())) return missing()
        val manager = context.getSystemService(AlarmManager::class.java) ?: return missing()
        val job = currentCoroutineContext()
        context.openOrCreateDatabase(database, Context.MODE_PRIVATE, null).use { db ->
            db.execSQL("CREATE TABLE IF NOT EXISTS schedules(kind TEXT, id INTEGER, revision INTEGER, due INTEGER, boot INTEGER, cancelled INTEGER, PRIMARY KEY(kind,id))")
            db.beginTransaction()
            try {
                val id = number ?: db.rawQuery("SELECT COALESCE(MAX(id),0)+1 FROM schedules WHERE kind=?", arrayOf(kind)).use {
                    it.moveToFirst()
                    it.getLong(0).takeIf { value -> value in 1..999_999_999L }?.toInt() ?: return missing()
                }
                val args = arrayOf(kind, id.toString())
                val bootCount = boot
                val now = if (alarm) System.currentTimeMillis() else SystemClock.elapsedRealtime()
                var revision = 0L
                var live = false
                db.query("schedules", arrayOf("revision", "boot", "cancelled", "due"), "kind=? AND id=?", args, null, null, null).use {
                    if (it.moveToFirst()) {
                        revision = it.getLong(0)
                        live = it.getInt(1) == bootCount && it.getInt(2) == 0 && it.getLong(3) > now
                    }
                }
                if (live != (op != "create")) return ToolResult.Ambiguous
                val old = if (live) pending(kind, id, revision, PendingIntent.FLAG_NO_CREATE) ?: return missing() else null
                val due = when (a) {
                    is A.Alarm -> a.at.toInstant().toEpochMilli().takeIf { it > now } ?: return missing()
                    is A.Timer -> Math.addExact(now, a.durationSeconds * 1000L)
                    else -> 0L
                }
                if (!declared() || op != "cancel" && Build.VERSION.SDK_INT >= 31 && !manager.canScheduleExactAlarms()) return missing()
                if (expected != null && expected != Binding(id, revision, bootCount, ZoneId.systemDefault())) return ToolResult.Ambiguous
                job.ensureActive()
                if (op != "cancel") {
                    val next = pending(kind, id, revision + 1, 0) ?: return missing()
                    try {
                        if (alarm) manager.setAlarmClock(AlarmManager.AlarmClockInfo(due, null), next)
                        else manager.setExactAndAllowWhileIdle(AlarmManager.ELAPSED_REALTIME_WAKEUP, due, next)
                    } catch (_: SecurityException) {
                        next.cancel()
                        return Unavailable("정확한 알람 예약 권한이 필요해요.")
                    }
                }
                if (old != null) {
                    manager.cancel(old)
                    old.cancel()
                }
                db.replaceOrThrow("schedules", null, ContentValues().apply {
                    put("kind", kind)
                    put("id", id)
                    put("revision", revision + 1)
                    put("due", due)
                    put("boot", bootCount)
                    put("cancelled", op == "cancel")
                })
                db.setTransactionSuccessful()
            } finally {
                db.endTransaction()
            }
            // Scheduling and committing are not a matching firing. Only cancellation has
            // immediate evidence: invalidated token and durable tombstone for the same ID.
            if (op != "cancel" || number == null) return uncertain()
            return db.query("schedules", arrayOf("revision", "cancelled"), "kind=? AND id=?",
                arrayOf(kind, number.toString()), null, null, null).use {
                observed(it.moveToFirst() && it.getInt(1) == 1 &&
                    pending(kind, number, it.getLong(0) - 1, PendingIntent.FLAG_NO_CREATE) == null)
            }
        }
    }
}
