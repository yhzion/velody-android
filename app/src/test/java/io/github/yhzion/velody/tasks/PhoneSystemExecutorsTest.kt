package io.github.yhzion.velody.tasks

import android.Manifest.permission as Permission
import android.app.AppOpsManager
import android.app.AlarmManager
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.os.Build
import android.provider.Settings
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PhoneSystemExecutorsTest {
    private class FakePhone : ContextWrapper(RuntimeEnvironment.getApplication()) {
        val grants = mutableSetOf<String>()
        val checks = mutableListOf<String>()
        val services = mutableListOf<String>()
        var launches = 0

        override fun checkSelfPermission(permission: String): Int {
            checks.add(permission)
            return if (permission in grants) PackageManager.PERMISSION_GRANTED else PackageManager.PERMISSION_DENIED
        }

        override fun getSystemService(name: String): Any? {
            services.add(name)
            return super.getSystemService(name)
        }

        override fun startActivity(intent: Intent) { launches++ }
    }

    private lateinit var phone: FakePhone
    private lateinit var executor: PhoneSystemExecutors

    @Before fun setUp() {
        Dispatchers.setMain(Dispatchers.Unconfined)
        phone = FakePhone()
        executor = PhoneSystemExecutors(phone)
    }

    @After fun tearDown() { Dispatchers.resetMain() }

    private fun parse(text: String) = requireNotNull(PhoneCommandParser.parse(text)) { text }
    private fun run(command: PhoneCommand) = runBlocking { executor.execute(command) }
    private fun run(text: String) = run(parse(text))
    private fun readback(result: ToolResult) = assertEquals(ToolResult.Evidence.READBACK, (result as ToolResult.Verified).evidence)

    @Test fun exclusionsAndUnassignedCommandsDoNotEvenResolveAService() {
        val supported = PhoneSystemExecutors.supportedIds
        assertEquals(54, supported.size)
        assertEquals(28, supported.count { PhoneToolCatalog[it]?.mode == PhoneTool.Mode.R })
        assertEquals(26, supported.count { PhoneToolCatalog[it]?.mode == PhoneTool.Mode.W })
        for (tool in PhoneToolCatalog.all.filter { it.mode == PhoneTool.Mode.X }) {
            assertFalse(tool.id, tool.id in supported)
            val result = run(PhoneCommand(tool, PhoneArgs.None, "제외"))
            assertEquals(tool.id, tool.reason, (result as ToolResult.Unavailable).reason)
        }
        for (text in listOf("선택한 미디어 세션 재생해 줘", "이 앱이 게시한 알림 목록 알려 줘", "사용 가능한 이동통신 회선 목록 알려 줘")) {
            assertTrue(text, run(text) is ToolResult.Unavailable)
        }
        assertFalse("media.play" in supported)
        assertFalse("notification.read" in supported)
        assertFalse("phone.subscription" in supported)
        // An impostor with a real ID but no WAKE_LOCK gate must not enter dispatch.
        val forged = PhoneTool("wake.acquire", PhoneTool.Mode.W, PhoneArgs.Wake::class, "", null, "")
        assertTrue(run(PhoneCommand(forged, PhoneArgs.Wake(1000), "이 앱의 CPU 절전 방지", "승인")) is ToolResult.Unavailable)
        assertTrue(phone.checks.isEmpty())
        assertTrue(phone.services.isEmpty())
        assertEquals(0, phone.launches)
    }

    @Test fun synchronousFocusGrantAloneIsNotACallbackAndReleaseIsSingleUse() {
        val audio = shadowOf(phone.baseContext.getSystemService(AudioManager::class.java)!!)
        audio.setNextFocusRequestResponse(AudioManager.AUDIOFOCUS_REQUEST_GRANTED)
        val request = parse("이 앱의 안내 음성용 오디오 포커스 일시적으로 요청해 줘")
        val release = parse("이 앱의 안내 음성용 오디오 포커스 반납해 줘")
        kotlinx.coroutines.test.runTest {
            Dispatchers.setMain(kotlinx.coroutines.test.StandardTestDispatcher(testScheduler))
            val result = executor.execute(request)
            assertEquals(ToolResult.Stage.VERIFY, (result as ToolResult.Unverified).stage)
            readback(executor.execute(release))
            assertTrue(executor.execute(release) is ToolResult.Unavailable)
        }
    }

    @Test fun cancelledFocusRequestReleasesOnlyItsOwnGrant() = kotlinx.coroutines.test.runTest {
        val audio = shadowOf(phone.baseContext.getSystemService(AudioManager::class.java)!!)
        audio.setNextFocusRequestResponse(AudioManager.AUDIOFOCUS_REQUEST_GRANTED)
        Dispatchers.setMain(kotlinx.coroutines.test.StandardTestDispatcher(testScheduler))
        val request = parse("이 앱의 안내 음성용 오디오 포커스 일시적으로 요청해 줘")
        val first = launch { executor.execute(request) }
        testScheduler.runCurrent()
        assertSame(ToolResult.Ambiguous, executor.execute(request))
        first.cancelAndJoin()
        assertTrue(executor.execute(request) is ToolResult.Unverified)
        readback(executor.execute(parse("이 앱의 안내 음성용 오디오 포커스 반납해 줘")))
    }

    @Test fun settingsAreKeyScopedAndRequireLiveSpecialAccess() {
        val resolver = phone.contentResolver
        val brightness = Settings.System.SCREEN_BRIGHTNESS
        val timeout = Settings.System.SCREEN_OFF_TIMEOUT
        Settings.System.putInt(resolver, brightness, 0)
        Settings.System.putInt(resolver, timeout, 25_000)
        assertEquals("시스템 화면 밝기: 0", (run("시스템 화면 밝기 알려 줘") as ToolResult.Answer).text)
        val write = parse("시스템 화면 밝기 128로 변경해 줘")
        val ops = shadowOf(phone.getSystemService(AppOpsManager::class.java)!!)
        val uid = android.os.Process.myUid()
        ops.setMode(AppOpsManager.OPSTR_WRITE_SETTINGS, uid, phone.opPackageName, AppOpsManager.MODE_IGNORED)
        assertTrue(run(write) is ToolResult.Unavailable)
        assertEquals(0, Settings.System.getInt(resolver, brightness))
        ops.setMode(AppOpsManager.OPSTR_WRITE_SETTINGS, uid, phone.opPackageName, AppOpsManager.MODE_ALLOWED)
        val wrong = PhoneArgs.Put(PhoneArgs.Key.SCREEN_OFF_TIMEOUT, 60_000)
        assertSame(ToolResult.Ambiguous, run(PhoneCommand(write.tool, wrong, write.target, write.proposal)))
        assertEquals(25_000, Settings.System.getInt(resolver, timeout))
        readback(run(write))
        assertEquals(128, Settings.System.getInt(resolver, brightness))
        readback(run("화면 자동 꺼짐 시간 60초로 설정해 줘"))
        assertEquals(60_000, Settings.System.getInt(resolver, timeout))
        assertEquals(128, Settings.System.getInt(resolver, brightness))
    }

    @Test fun musicVolumeChecksLiveBoundsAndLeavesTheAlarmStreamAlone() {
        val audio = phone.baseContext.getSystemService(AudioManager::class.java)!!
        audio.setStreamVolume(AudioManager.STREAM_MUSIC, 2, 0)
        audio.setStreamVolume(AudioManager.STREAM_ALARM, 3, 0)
        val change = parse("미디어 음량 5단계로 설정해 줘")
        assertTrue(run(change) is ToolResult.Unavailable)
        assertEquals(2, audio.getStreamVolume(AudioManager.STREAM_MUSIC))
        phone.grants.add(Permission.MODIFY_AUDIO_SETTINGS)
        assertSame(ToolResult.Ambiguous, run(PhoneCommand(change.tool, change.args, "알람 음량", change.proposal)))
        assertTrue(run("미디어 음량 100단계로 설정해 줘") is ToolResult.Unavailable)
        assertEquals(2, audio.getStreamVolume(AudioManager.STREAM_MUSIC))
        readback(run(change))
        assertEquals(5, audio.getStreamVolume(AudioManager.STREAM_MUSIC))
        assertEquals(3, audio.getStreamVolume(AudioManager.STREAM_ALARM))
    }

    @Test fun preparedReadsAreFreshAndCannotBeReplayed() = runBlocking {
        val command = parse("시스템 화면 밝기 알려 줘")
        val prepared = requireNotNull(executor.prepare(command))
        assertSame(command, prepared.command)
        Settings.System.putInt(phone.contentResolver, Settings.System.SCREEN_BRIGHTNESS, 85)
        assertTrue(executor.current(prepared))
        assertEquals("시스템 화면 밝기: 85", (executor.dispatch(prepared) as ToolResult.Answer).text)
        assertFalse(executor.current(prepared))
        assertSame(ToolResult.Ambiguous, executor.dispatch(prepared))
        assertEquals(null, executor.prepare(parse("와이파이 켜 줘")))
    }

    @Test fun preparationIsReadOnlyAndStaleVolumeCannotOverwriteANewerValue() = runBlocking {
        val audio = phone.baseContext.getSystemService(AudioManager::class.java)!!
        val stream = AudioManager.STREAM_MUSIC
        audio.setStreamVolume(stream, 2, 0)
        val command = parse("미디어 음량 5단계로 설정해 줘")
        assertEquals(null, executor.prepare(command))
        phone.grants.add(Permission.MODIFY_AUDIO_SETTINGS)
        val stale = requireNotNull(executor.prepare(command))
        assertSame(command, stale.command)
        assertTrue(executor.current(stale))
        assertEquals(2, audio.getStreamVolume(stream))
        audio.setStreamVolume(stream, 3, 0)
        // No intervening current() check: dispatch must perform its own recheck.
        assertSame(ToolResult.Ambiguous, executor.dispatch(stale))
        assertEquals(3, audio.getStreamVolume(stream))
        val approved = requireNotNull(executor.prepare(command))
        assertSame(ToolResult.Ambiguous, PhoneSystemExecutors(phone).dispatch(approved))
        readback(executor.dispatch(approved))
        assertEquals(5, audio.getStreamVolume(stream))
        audio.setStreamVolume(stream, 3, 0)
        assertSame(ToolResult.Ambiguous, executor.dispatch(approved))
        assertEquals(3, audio.getStreamVolume(stream))
    }

    @Test fun staleReleaseCannotReleaseAReplacementLockAndGrantLossIsFinal() = runBlocking {
        val acquire = parse("이 앱의 CPU 절전 방지 30초 동안 설정해 줘")
        val release = parse("이 앱의 CPU 절전 방지 해제해 줘")
        phone.grants.add(Permission.WAKE_LOCK)
        val revoked = requireNotNull(executor.prepare(acquire))
        assertTrue(executor.current(revoked))
        phone.grants.clear()
        assertFalse(executor.current(revoked))
        phone.grants.add(Permission.WAKE_LOCK)
        assertSame(ToolResult.Ambiguous, executor.dispatch(revoked))
        readback(executor.execute(acquire))
        val stale = requireNotNull(executor.prepare(release))
        readback(executor.execute(release))
        readback(executor.execute(acquire))
        assertSame(ToolResult.Ambiguous, executor.dispatch(stale))
        readback(executor.execute(release))
    }

    @Test fun wakeLockIsBoundedAndReleasedOnlyByItsOwner() {
        val acquire = parse("이 앱의 CPU 절전 방지 30초 동안 설정해 줘")
        val release = parse("이 앱의 CPU 절전 방지 해제해 줘")
        assertTrue(run(acquire) is ToolResult.Unavailable)
        assertFalse(Context.POWER_SERVICE in phone.services)
        phone.grants.add(Permission.WAKE_LOCK)
        assertSame(ToolResult.Ambiguous, run(PhoneCommand(acquire.tool, PhoneArgs.Wake(300_001), acquire.target, acquire.proposal)))
        assertFalse(Context.POWER_SERVICE in phone.services)
        readback(run(acquire))
        assertSame(ToolResult.Ambiguous, run(acquire))
        assertTrue(runBlocking { PhoneSystemExecutors(phone).execute(release) } is ToolResult.Unavailable)
        readback(run(release))
        assertTrue(run(release) is ToolResult.Unavailable)
    }

    @Test @Config(sdk = [30, 34]) fun bluetoothGrantDependsOnSdkAndCannotReplaceHardware() {
        val pm = shadowOf(phone.packageManager)
        val permission = if (Build.VERSION.SDK_INT >= 31) Permission.BLUETOOTH_CONNECT else Permission.BLUETOOTH
        val bonds = parse("페어링한 블루투스 기기 목록 알려 줘")
        pm.setSystemFeature(PackageManager.FEATURE_BLUETOOTH, true)
        assertTrue(run(bonds) is ToolResult.Unavailable)
        assertEquals(listOf(permission), phone.checks)
        phone.grants.add(permission)
        pm.setSystemFeature(PackageManager.FEATURE_BLUETOOTH, false)
        assertTrue(run(bonds) is ToolResult.Unavailable)
        assertFalse(Context.BLUETOOTH_SERVICE in phone.services)
    }

    @Test fun networkLeaseRequiresBothGrantsAndCannotReleaseAnUnknownRequest() {
        shadowOf(phone.packageManager).setSystemFeature(PackageManager.FEATURE_WIFI, true)
        val request = parse("이 앱의 와이파이 연결 요청 7번 30초 동안 등록해 줘")
        for (one in listOf(Permission.CHANGE_NETWORK_STATE, Permission.ACCESS_NETWORK_STATE)) {
            phone.grants.add(one)
            assertTrue(run(request) is ToolResult.Unavailable)
            phone.grants.clear()
        }
        phone.grants.add(Permission.CHANGE_NETWORK_STATE)
        assertTrue(run("이 앱의 와이파이 연결 요청 7번 해제해 줘") is ToolResult.Unavailable)
        assertFalse(Context.CONNECTIVITY_SERVICE in phone.services)
    }

    @Test @Config(sdk = [30]) fun noReceiverMeansNoScheduleOrLedgerEvenWithoutAnExactAlarmGate() {
        val alarms = shadowOf(phone.baseContext.getSystemService(AlarmManager::class.java)!!)
        for (request in listOf("내일 오전 7시에 알람 설정해 줘", "10분 타이머 시작해 줘", "이 앱의 기상 알람 7번 취소해 줘")) {
            val result = run(request) as ToolResult.Unavailable
            assertTrue(result.reason, "수신기" in result.reason)
        }
        assertTrue(alarms.scheduledAlarms.isEmpty())
        assertFalse(phone.getDatabasePath("phone-schedules.db").exists())
        assertEquals(0, phone.launches)
    }

    @Test fun absentWindowBackendAndWidgetNeverLaunchSetup() {
        for (request in listOf("현재 앱 창 밝기 50퍼센트로 설정해 줘", "이 앱이 제공하는 거실 조명 켜 줘",
            "이 앱의 7번 위젯 연습 문구로 갱신해 줘")) {
            assertTrue(request, run(request) is ToolResult.Unavailable)
        }
        assertEquals(0, phone.launches)
    }
}
