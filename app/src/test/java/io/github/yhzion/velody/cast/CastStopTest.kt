package io.github.yhzion.velody.cast

import android.app.Activity
import android.app.Application
import android.content.Intent
import android.media.AudioManager
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Handler
import androidx.test.core.app.ApplicationProvider
import io.github.yhzion.velody.MainActivity
import io.github.yhzion.velody.VelodyRuntime
import io.github.yhzion.velody.ui.Broadcast
import io.github.yhzion.velody.ui.StageAddress
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.Settings
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceLink
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadow.api.Shadow
import org.robolectric.util.ReflectionHelpers.getField
import org.robolectric.util.ReflectionHelpers.setField

/** A grant revoked at registration, before a display or an encoder can be opened. */
@Implements(MediaProjection::class)
class RevokedProjection {
    var queued: MediaProjection.Callback? = null
    var stopped = false

    @Implementation
    fun registerCallback(callback: MediaProjection.Callback, handler: Handler?) {
        queued = callback
        throw SecurityException("revoked")
    }

    @Implementation
    fun unregisterCallback(callback: MediaProjection.Callback) {
        // A callback already posted to the main looper can still run.
    }

    @Implementation
    fun stop() { stopped = true }
}

@Implements(MediaProjectionManager::class)
class GrantDelivery {
    var beforeReturn: (() -> Unit)? = null
    var issued: RevokedProjection? = null

    @Implementation
    fun getMediaProjection(resultCode: Int, resultData: Intent): MediaProjection {
        val projection = Shadow.newInstanceOf(MediaProjection::class.java)
        issued = Shadow.extract<RevokedProjection>(projection)
        beforeReturn?.invoke()
        return projection
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [GrantDelivery::class, RevokedProjection::class])
class CastStopTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val host = Robolectric.buildActivity(MainActivity::class.java)
    private val activity get() = host.get()
    private val stage = checkNotNull(StageAddress.of(Settings(serverHost = "example.test", token = "t"), "phone"))
    private val page = mutableListOf<Boolean>()
    private lateinit var controller: VoiceController
    private lateinit var caster: Caster
    private lateinit var socket: CastLink

    private fun offline() = VoiceController(app) {
        object : VoiceLink {
            override val isOnline = false
            override fun connect(host: String, token: String) {}
            override fun disconnect() {}
            override fun sendText(text: String) = false
            override fun sendBinary(bytes: ByteArray) = false
        }
    }

    @Before fun attach() {
        VelodyRuntime.instance = PreviewVoiceController(UiState(powered = false))
        host.setup().windowFocusChanged(true)
        controller = offline()
        caster = Caster.attach(activity, controller, { socket = it }) { Intent(it, MainActivity::class.java) }
        caster.front(activity, true)
        caster.pageOpened(activity, stage) { page.add(it) }
    }

    @After fun detach() {
        caster.detach(activity)
        controller.power(false)
        host.pause().stop().destroy()
        VelodyRuntime.instance = null
    }

    private fun ask(): Int {
        caster.toggle(true, stage)
        socket.receive(CastOrder.Wanted(true))
        return shadowOf(activity).nextStartedActivityForResult.requestCode
    }

    private fun allow(code: Int) {
        activity.activityResultRegistry.dispatchResult(code, Activity.RESULT_OK, Intent())
    }

    private fun nextStart(): Intent? {
        while (true) {
            val intent = shadowOf(app).nextStartedService ?: return null
            if (intent.component?.className == CastService::class.java.name) return intent
        }
    }

    private fun request(): Intent {
        allow(ask())
        return checkNotNull(nextStart())
    }

    private fun service() = Robolectric.buildService(CastService::class.java).create().get()
    private fun delivery(service: CastService) =
        Shadow.extract<GrantDelivery>(service.getSystemService(MediaProjectionManager::class.java))

    @Test fun onlyTheOwnerCanStopAndRestoreThePhoneEvenBeforeConsent() {
        val other = offline()
        val audio = app.getSystemService(AudioManager::class.java)
        audio.setStreamVolume(AudioManager.STREAM_MUSIC, 6, 0)
        try {
            caster.toggle(true, stage)
            PhoneVolume(app).silence()
            Caster.stopFor(other)
            assertEquals(0, audio.getStreamVolume(AudioManager.STREAM_MUSIC))
            assertEquals(listOf(true), page)
            Caster.stopFor(controller)
            assertEquals(6, audio.getStreamVolume(AudioManager.STREAM_MUSIC))
            assertEquals(listOf(true, false), page)
            assertNull(caster.broadcast(false))
        } finally {
            other.power(false)
        }
    }

    @Test fun theSameActivityNeedsFreshConsentAndIgnoresThePreviousViewer() {
        val old = ask()
        val viewer = socket
        Caster.stopFor(controller)
        controller.power(false)
        caster.toggle(true, stage)
        assertNull(caster.broadcast(false))
        controller.power(true)
        caster.toggle(true, stage)
        viewer.receive(CastOrder.Wanted(true))
        assertNull(shadowOf(activity).nextStartedActivityForResult)
        val fresh = ask()
        allow(old)
        assertNull(nextStart())
        viewer.receive(null)
        assertEquals(Broadcast(true, true), caster.broadcast(false))
        allow(fresh)
        val start = checkNotNull(nextStart())
        Caster.stopFor(controller)
        val late = service()
        late.onStartCommand(start, 0, 1)
        assertNull(delivery(late).issued)
        assertTrue(shadowOf(late).isStoppedBySelf)
        assertTrue(shadowOf(late).isForegroundStopped)
    }

    @Test fun stopWhileAndroidReturnsAProjectionDiscardsItWithoutTouchingTheReplacement() {
        val start = request()
        val first = service()
        val android = delivery(first)
        android.beforeReturn = {
            Caster.stopFor(controller)
            request()
        }
        first.onStartCommand(start, 0, 1)
        val discarded = checkNotNull(android.issued)
        assertTrue(discarded.stopped)
        assertNull(discarded.queued)
        first.onDestroy()
        assertEquals(Broadcast(true, true), caster.broadcast(false))
    }

    @Test fun partialProjectionFailureReleasesTheGrantAndALateStopCannotEndTheNextCast() {
        val start = request()
        val first = service()
        first.onStartCommand(start, 0, 1)
        val failed = checkNotNull(delivery(first).issued)
        assertTrue(failed.stopped)
        assertTrue(shadowOf(first).isStoppedBySelf)
        assertEquals(listOf(true, false), page)
        caster.toggle(true, stage)
        checkNotNull(failed.queued).onStop()
        assertEquals(Broadcast(true, false), caster.broadcast(false))
    }

    @Test fun anOldStartOrEndCannotSpendTheNextGrantOrRemoveItsNotification() {
        val received = mutableListOf<MediaProjection?>()
        CastService.begin(app, "old", Intent()) { received.add(it) }
        val old = checkNotNull(nextStart())
        CastService.end("old")
        CastService.begin(app, "new", Intent()) { received.add(it) }
        val service = service()
        try {
            service.onStartCommand(old, 0, 1)
            assertTrue(received.isEmpty())
            service.onStartCommand(checkNotNull(nextStart()), 0, 2)
            assertNotNull(received.single())
            service.onStartCommand(old, 0, 3)
            CastService.end("old")
            assertFalse(shadowOf(service).isStoppedBySelf)
            assertFalse(shadowOf(service).isForegroundStopped)
        } finally {
            CastService.end("new")
        }
        assertTrue(shadowOf(service).isStoppedBySelf)
        assertTrue(shadowOf(service).isForegroundStopped)
    }

    @Test fun everyTimeHeLeavesTheCastHasItsOwnThreeSeconds() {
        val main = shadowOf(android.os.Looper.getMainLooper())
        fun pass(ms: Long) = main.idleFor(java.time.Duration.ofMillis(ms))
        val state = getField<kotlinx.coroutines.flow.MutableStateFlow<UiState>>(controller, "_ui")
        state.value = state.value.copy(resident = true)
        caster.toggle(true, stage)
        setField(caster, "matched", true)
        caster.visible(activity, true)
        caster.visible(activity, false)
        pass(2_000)
        caster.visible(activity, true)
        pass(500)
        caster.visible(activity, false)
        pass(2_500) // five seconds after he left for the first time
        assertNotNull(caster.broadcast(false))
        pass(600)
        assertNull(caster.broadcast(false))
    }
}
