package io.github.yhzion.velody.phone

import android.Manifest
import android.app.Application
import android.app.KeyguardManager
import android.app.NotificationManager
import android.content.ComponentName
import android.os.Looper
import android.os.PowerManager
import android.view.accessibility.AccessibilityNodeInfo as Info
import android.view.accessibility.AccessibilityWindowInfo as Window
import android.graphics.Rect
import android.view.WindowManager
import android.view.inspector.WindowInspector
import io.github.yhzion.velody.CursorService
import io.github.yhzion.velody.StopReceiver
import io.github.yhzion.velody.VelodyService
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.VelodyRuntime
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.ServerEvent
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceLink
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Before
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.android.controller.ServiceController
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowNotificationManager
import org.robolectric.shadows.ShadowSystemClock
import java.time.Duration

@Implements(NotificationManager::class)
class PhoneNotificationChecks : ShadowNotificationManager() {
    var beforeCheck: (() -> Unit)? = null
    var afterCheck: (() -> Unit)? = null
    var remainingChecks: Int? = null

    @Implementation
    override fun areNotificationsEnabled(): Boolean {
        val left = remainingChecks ?: return super.areNotificationsEnabled()
        remainingChecks = (left - 1).takeIf { it > 0 }
        if (left != 1) return super.areNotificationsEnabled()
        beforeCheck?.also { beforeCheck = null }?.invoke()
        return super.areNotificationsEnabled().also { afterCheck?.also { afterCheck = null }?.invoke() }
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [34], shadows = [PhoneWindowSource::class, PhoneLayer::class,
    PhoneConnection::class, PhoneNotificationChecks::class])
class PhoneTasksTest {
    private val app = RuntimeEnvironment.getApplication()
    private val service = Robolectric.buildService(PhoneService::class.java).create()
    private val controller = PreviewVoiceController(UiState(resident = true, mode = Mode.CONTINUOUS))
    private val guard = shadowOf(app.getSystemService(KeyguardManager::class.java))
    private val main = shadowOf(Looper.getMainLooper())
    private val target = object : TrustedTarget {
        override val app = "demo.board"
        override val component = ComponentName(app, "$app.Main")
        override fun safeWindow(window: Int) = window == 8
        override fun role(id: String) = if (id == "$app:id/grid") Operation.SELECT else null
        override fun expectedLabel(id: String) = if (role(id) != null) "Grid" else null
    }
    private val step = Step(Operation.SELECT, "demo.board:id/grid")
    private val control = Info.obtain().apply {
        packageName = target.app
        viewIdResourceName = step.target
        className = "android.widget.CheckBox"
        isVisibleToUser = true
        isEnabled = true
        isClickable = true
        text = "Grid"
        setBoundsInScreen(Rect(20, 48, 120, 96))
        addAction(Info.AccessibilityAction.ACTION_CLICK)
    }
    private val connection = Shadow.extract<PhoneConnection>(control)
    private val layer = Window.obtain().also { Shadow.extract<PhoneLayer>(it).content = control }
    private val outcomes = mutableListOf<Result>()
    private val notices get() = Shadow.extract<PhoneNotificationChecks>(service.get().getSystemService(NotificationManager::class.java))
    private var cursorService: ServiceController<CursorService>? = null
    private var realController: VoiceController? = null
    private lateinit var speech: (String) -> Unit

    @Before fun setup() {
        shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS, Manifest.permission.RECORD_AUDIO)
        shadowOf(app.getSystemService(PowerManager::class.java)).setIsInteractive(true)
        guard.setKeyguardLocked(false)
        VelodyRuntime.instance = controller
        Shadow.extract<PhoneWindowSource>(service.get()).layers = listOf(layer)
        PhoneTasks.bind(service.get())
    }

    @After fun teardown() {
        PhoneTasks.unbind(service.get())
        cursorService?.destroy()
        realController?.stopFromService()
        realController?.let { shadowOf(it.audioThread.looper).idle() }
        main.idleFor(Duration.ofSeconds(2))
        service.destroy()
        VelodyRuntime.instance = null
    }

    private fun request(requested: Step = step) {
        CoroutineScope(Dispatchers.Main.immediate).launch { outcomes.add(PhoneTasks.run(target, listOf(requested))) }
        main.idle()
    }

    private fun showCursor() {
        cursorService = Robolectric.buildService(CursorService::class.java).create().also { it.get().onServiceConnected() }
        main.idleFor(Duration.ofMillis(32))
    }

    private fun realOwner(): VoiceController {
        val owner = VoiceController(app) { hooks ->
            speech = { hooks.onEvent(ServerEvent.UserText(it, 1)) }
            object : VoiceLink {
                override val isOnline = false
                override fun connect(host: String, token: String) = Unit
                override fun disconnect() = Unit
                override fun sendText(text: String) = false
                override fun sendBinary(bytes: ByteArray) = false
            }
        }
        realController = owner
        VelodyRuntime.instance = owner
        owner.startResident()
        owner.allowPhoneTasks(true)
        assertTrue(owner.ui.value.phoneAccess)
        return owner
    }

    @Test fun `UserText during slow admission cancels before launching the app`() {
        realOwner()
        Shadow.extract<PhoneWindowSource>(service.get()).layers = emptyList()
        notices.beforeCheck = { speech("아니, 취소해 줘") }
        notices.remainingChecks = 1
        request(Step(Operation.OPEN))
        assertEquals(listOf(Result.CANCELLED), outcomes)
        assertNull(shadowOf(app).nextStartedActivity)
        assertNull(notices.beforeCheck)

        // A fresh OPEN with the same local grant conditions can reach the launch path.
        request(Step(Operation.OPEN))
        assertEquals(target.component, shadowOf(app).nextStartedActivity?.component)
    }

    @Test fun `muted or tap session cannot read the window even with stale consent`() {
        for (mode in listOf(Mode.IDLE, Mode.TAP)) {
            controller.set(controller.ui.value.copy(mode = mode, phoneAccess = true))
            request()
        }
        assertEquals(listOf(Result.REFUSED, Result.REFUSED), outcomes)
        assertEquals(0, Shadow.extract<PhoneLayer>(layer).reads)
    }

    @Test fun `expiry after the final system check prevents dispatch`() {
        finalCheck { notices.afterCheck = { ShadowSystemClock.advanceBy(Duration.ofSeconds(12)) } }
    }

    @Test fun `revocation after the final system check prevents dispatch`() {
        finalCheck { notices.afterCheck = { PhoneTasks.cancel() } }
    }

    @Test fun `blocking notifications at the final system check prevents dispatch`() {
        finalCheck { notices.beforeCheck = { notices.setNotificationsEnabled(false) } }
    }

    private fun finalCheck(inject: () -> Unit) {
        showCursor()
        controller.allowPhoneTasks(true)
        var refreshes = 0
        connection.onRefresh = {
            // Two observations and two refreshes in perform(). Its remaining system checks
            // are two for the final foreground scan and one immediately before dispatch.
            if (++refreshes == 4) notices.remainingChecks = 3
        }
        inject()
        request()
        main.idleFor(Duration.ofMillis(180))
        assertEquals("perform refreshed its candidate before the final gate", 4, refreshes)
        assertNull("the final gate was reached", notices.remainingChecks)
        assertNull(notices.beforeCheck)
        assertNull(notices.afterCheck)
        assertEquals(listOf(Result.CANCELLED), outcomes)
        assertTrue(connection.actions.isEmpty())
    }

    @Test fun `no consent or lock never fetches a root and a correction cancels before dispatch`() {
        request()
        controller.allowPhoneTasks(true)
        guard.setKeyguardLocked(true)
        request()
        assertEquals(0, Shadow.extract<PhoneLayer>(layer).reads)
        guard.setKeyguardLocked(false)
        request()
        assertNotNull(PhoneTasks.cursor.value)
        request()
        PhoneTasks.onSpeech("아니, 취소해 줘")
        main.idleFor(Duration.ofSeconds(2))
        assertTrue(connection.actions.isEmpty())
        assertEquals(listOf(Result.REFUSED, Result.REFUSED, Result.REFUSED, Result.CANCELLED), outcomes)
        assertNull(PhoneTasks.cursor.value)
    }

    @Test fun `the user taking over or losing microphone permission cancels the pointed action`() {
        showCursor()
        controller.allowPhoneTasks(true)
        request()
        assertNotNull(PhoneTasks.cursor.value)
        service.get().onAccessibilityEvent(android.view.accessibility.AccessibilityEvent.obtain(
            android.view.accessibility.AccessibilityEvent.TYPE_TOUCH_INTERACTION_START))
        main.idleFor(Duration.ofMillis(200))
        request()
        assertNotNull(PhoneTasks.cursor.value)
        shadowOf(app).denyPermissions(Manifest.permission.RECORD_AUDIO)
        main.idleFor(Duration.ofMillis(200))
        assertEquals(listOf(Result.CANCELLED, Result.CANCELLED), outcomes)
        assertTrue(connection.actions.isEmpty())
    }

    @Test fun `the same service proves an outcome before accepting another task`() {
        showCursor()
        controller.allowPhoneTasks(true)
        request()
        main.idleFor(Duration.ofMillis(180))
        assertEquals(1, connection.actions.size)
        assertTrue(outcomes.isEmpty())
        control.isSelected = true
        main.idleFor(Duration.ofMillis(200))
        assertEquals(listOf(Result.APPLIED), outcomes)
        assertNull(PhoneTasks.cursor.value)
        control.isSelected = false
        request()
        main.idleFor(Duration.ofMillis(180))
        PhoneTasks.unbind(service.get())
        main.idleFor(Duration.ofSeconds(2))
        assertEquals(2, connection.actions.size)
        assertEquals(Result.UNKNOWN, outcomes.last())
        assertFalse(controller.ui.value.phoneAccess)
    }

    @Test fun `relocking during pointing prevents dispatch`() {
        showCursor()
        controller.allowPhoneTasks(true)
        request()
        assertNotNull(PhoneTasks.cursor.value)
        guard.setKeyguardLocked(true)
        main.idleFor(Duration.ofMillis(600))
        assertEquals(listOf(Result.CANCELLED), outcomes)
        assertTrue(connection.actions.isEmpty())
    }

    @Test fun `without a cursor service a pointed action needs the user`() {
        controller.allowPhoneTasks(true)
        request()
        assertNotNull(PhoneTasks.cursor.value)
        main.idleFor(Duration.ofMillis(500))
        assertEquals(listOf(Result.NEEDS_USER), outcomes)
        assertTrue(connection.actions.isEmpty())
    }

    @Test fun `detaching an acknowledged pointer during pointing prevents the click`() {
        showCursor()
        controller.allowPhoneTasks(true)
        request()
        main.idleFor(Duration.ofMillis(50))
        val view = WindowInspector.getGlobalWindowViews().single {
            (it.layoutParams as? WindowManager.LayoutParams)?.type == WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY
        }
        cursorService!!.get().getSystemService(WindowManager::class.java).removeViewImmediate(view)
        main.idleFor(Duration.ofMillis(500))
        assertEquals(listOf(Result.REFUSED), outcomes)
        assertTrue(connection.actions.isEmpty())
    }

    @Test fun `notification Stop before dispatch cancels without a click`() = notificationStop(afterClick = false)

    @Test fun `notification Stop after dispatch leaves the outcome unknown`() = notificationStop(afterClick = true)

    private fun notificationStop(afterClick: Boolean) {
        val owner = realOwner()
        val start = requireNotNull(shadowOf(app).nextStartedService)
        val id = requireNotNull(start.identifier)
        VelodyService.idle(app, id)
        val stop = notices.allNotifications.single().actions.single().actionIntent
        showCursor()
        request()
        main.idleFor(Duration.ofMillis(if (afterClick) 180 else 50))
        assertNotNull(PhoneTasks.cursor.value)
        assertEquals(if (afterClick) 1 else 0, connection.actions.size)
        assertTrue(outcomes.isEmpty())

        // Deliver the actual notification's Stop intent to its manifest receiver.
        StopReceiver().onReceive(app, shadowOf(stop).savedIntent)
        main.idleFor(Duration.ofMillis(600))
        assertFalse(owner.ui.value.powered)
        assertEquals(listOf(if (afterClick) Result.UNKNOWN else Result.CANCELLED), outcomes)
        assertEquals(if (afterClick) 1 else 0, connection.actions.size)
    }
}
