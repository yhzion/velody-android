package io.github.yhzion.velody

import android.Manifest
import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.content.Context
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceLink
import io.github.yhzion.velody.voice.WakeState
import kotlinx.coroutines.flow.MutableStateFlow
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ServiceController
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.annotation.LooperMode
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowNotificationManager

@Implements(NotificationManager::class)
class NoticePublication : ShadowNotificationManager() {
    var beforeNextNotify: (() -> Unit)? = null

    @Implementation
    override fun notify(id: Int, notification: Notification) {
        val before = beforeNextNotify
        beforeNextNotify = null
        before?.invoke()
        super.notify(id, notification)
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [NoticePublication::class])
@LooperMode(LooperMode.Mode.PAUSED)
class VelodyServiceNoticeTest {
    private val context = ApplicationProvider.getApplicationContext<Application>()
    private val app get() = shadowOf(context)
    private val notices: NoticePublication
        get() = Shadow.extract(context.getSystemService(Context.NOTIFICATION_SERVICE))
    private val main get() = shadowOf(Looper.getMainLooper())
    private val id = "resident-test"
    private lateinit var controller: VoiceController
    private var service: ServiceController<VelodyService>? = null
    private var startId = 0

    @Before
    fun setUp() {
        app.grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        controller = VoiceController(context) {
            object : VoiceLink {
                override val isOnline = false
                override fun connect(host: String, token: String) = Unit
                override fun disconnect() = Unit
                override fun sendText(text: String) = false
                override fun sendBinary(bytes: ByteArray) = false
            }
        }
    }

    @After
    fun tearDown() {
        VelodyService.stop(context)
        service?.destroy()
        controller.stopFromService()
        shadowOf(controller.audioThread.looper).idle()
    }

    // Drive only the UI snapshot: the real service publishes it without starting capture.
    private fun state(wake: WakeState, mode: Mode = Mode.IDLE, connection: Connection = Connection.ONLINE) {
        val ui = controller.ui as MutableStateFlow<UiState>
        ui.value = ui.value.copy(resident = true, wake = wake, mode = mode, connection = connection)
    }

    private fun start() {
        VelodyService.start(context, controller, id, listening = true, songOn = false, navigating = false, resident = true)
        val intent = requireNotNull(app.nextStartedService)
        val running = service ?: Robolectric.buildService(VelodyService::class.java, intent).create().also { service = it }
        running.get().onStartCommand(intent, 0, ++startId)
    }

    private fun refresh() = VelodyService.refresh(context, controller, id, listening = true, playing = false, navigating = false)

    private fun title() = notices.allNotifications.singleOrNull()?.extras?.getCharSequence(Notification.EXTRA_TITLE)?.toString()

    @Test
    fun `refresh during start publishes the latest state after the foreground notice`() {
        state(WakeState.WAITING)
        start()
        // The replacement foreground notice has already sampled WAITING when notify is called.
        notices.beforeNextNotify = {
            state(WakeState.UNLOCKING)
            assertTrue(refresh())
        }
        start()
        assertEquals("Wake word · on this phone only", title())
        state(WakeState.TALKING, Mode.CONTINUOUS)
        main.idle()
        assertEquals("Conversation active · voice may be sent", title())
    }

    @Test
    fun `stop invalidates a queued refresh before service destruction`() {
        state(WakeState.WAITING)
        start()
        state(WakeState.UNLOCKING)
        assertTrue(refresh())
        assertEquals("Wake word · on this phone only", title())

        VelodyService.stop(context)
        service!!.destroy()
        service = null
        assertNull(title())
        main.idle()
        assertNull(title())
    }

    @Test
    fun `a replacement ticket invalidates the queued refresh for the same owner and id`() {
        state(WakeState.WAITING)
        start()
        assertTrue(refresh())

        state(WakeState.UNLOCKING)
        start()
        assertEquals("Waiting for unlock · no voice sent", title())
        state(WakeState.TALKING, Mode.CONTINUOUS)
        main.idle()
        assertEquals("Waiting for unlock · no voice sent", title())
    }

    @Test
    fun `resident foreground titles describe unlock conversation and reconnecting`() {
        state(WakeState.UNLOCKING)
        start()
        assertEquals("Waiting for unlock · no voice sent", title())

        state(WakeState.TALKING, Mode.CONTINUOUS)
        start()
        assertEquals("Conversation active · voice may be sent", title())

        state(WakeState.OFF, Mode.CONTINUOUS, Connection.OFFLINE)
        start()
        assertEquals("Reconnecting · no voice sent", title())
    }
}
