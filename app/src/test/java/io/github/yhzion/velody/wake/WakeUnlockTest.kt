package io.github.yhzion.velody.wake

import android.Manifest
import android.app.Activity
import android.app.Application
import android.app.KeyguardManager
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.os.Bundle
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.view.ViewGroup
import android.widget.TextView
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.annotation.LooperMode
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowKeyguardManager
import org.robolectric.shadows.ShadowSystemClock
import org.robolectric.shadows.ShadowTextToSpeech
import org.robolectric.shadows.ShadowToneGenerator
import java.time.Duration

// Separate lock transitions from delivery of the system dismissal result.
@Implements(KeyguardManager::class)
class RecordingKeyguard : ShadowKeyguardManager() {
    var request: Pair<Activity, KeyguardManager.KeyguardDismissCallback>? = null
        private set

    @Implementation
    override fun requestDismissKeyguard(activity: Activity, callback: KeyguardManager.KeyguardDismissCallback) {
        request = activity to callback
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, shadows = [RecordingKeyguard::class])
@LooperMode(LooperMode.Mode.PAUSED)
class WakeUnlockTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val notices = app.getSystemService(NotificationManager::class.java)
    private val guard = shadowOf(app.getSystemService(KeyguardManager::class.java))
    private val power = shadowOf(app.getSystemService(PowerManager::class.java))
    private val main = shadowOf(Looper.getMainLooper())
    private val wake = WakeUnlock(app)
    private val outcomes = mutableListOf<String>()
    private val deadlines = mutableListOf<Long>()
    private var consent = true
    private val notice get() = notices.activeNotifications.single().notification
    private val tap get() = shadowOf(notice.contentIntent).savedIntent

    @Before
    fun locked() {
        shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
        shadowOf(notices).setNotificationsEnabled(true)
        power.setIsInteractive(true)
        guard.setKeyguardLocked(true)
    }

    @After
    fun stop() = wake.cancel()

    private fun detect() = wake.detected({ consent }, { until ->
        deadlines += until
        outcomes += "resume"
    }, { outcomes += "cancel" })

    private fun keyguard(window: WakeUnlockActivity): RecordingKeyguard =
        Shadow.extract(window.getSystemService(KeyguardManager::class.java))

    private fun requestedDismissal(window: WakeUnlockActivity): KeyguardManager.KeyguardDismissCallback {
        val (activity, callback) = checkNotNull(keyguard(window).request) { "No system dismissal requested" }
        assertSame(window, activity)
        return callback
    }

    private fun assertRetired(contentIntent: PendingIntent) {
        assertTrue(deadlines.isEmpty())
        assertTrue(notices.activeNotifications.isEmpty())
        assertThrows(PendingIntent.CanceledException::class.java) { contentIntent.send() }
        assertNull(shadowOf(app).nextStartedActivity)
    }

    private fun window() = Robolectric.buildActivity(WakeUnlockActivity::class.java, tap).setup()

    @Test
    fun `an unlocked interactive display needs no tap or prompt`() {
        guard.setKeyguardLocked(false)
        val detectedAt = SystemClock.elapsedRealtime()
        detect()
        assertEquals(listOf("resume"), outcomes)
        assertTrue(deadlines.single() in SystemClock.elapsedRealtime()..(detectedAt + 20_000L))
        assertEquals(detectedAt + 20_000L, deadlines.single())
        assertTrue(notices.activeNotifications.isEmpty())
        assertNull(shadowOf(app).nextStartedActivity)
    }

    @Test
    fun `turning on a display that is not locked continues without a tap`() {
        guard.setKeyguardLocked(false)
        power.setIsInteractive(false)
        detect()
        main.idleFor(Duration.ofSeconds(1))
        assertTrue(outcomes.isEmpty())
        power.setIsInteractive(true)
        main.idleFor(Duration.ofMillis(250))
        assertEquals(listOf("resume"), outcomes)
        assertTrue(notices.activeNotifications.isEmpty())
        assertNull(shadowOf(app).nextStartedActivity)
    }

    @Test
    fun `the cue sounds only while her voice may be heard`() {
        val quiet = WakeUnlock(app) { false }
        quiet.detected({ true }, {}, {})
        main.idleFor(Duration.ofSeconds(3))
        assertEquals(1, notices.activeNotifications.size)
        assertNull(ShadowTextToSpeech.getLastTextToSpeechInstance())
        assertTrue(ShadowToneGenerator.getPlayedTones().isEmpty())
        quiet.cancel()

        detect()
        assertTrue(ShadowTextToSpeech.getLastTextToSpeechInstance() != null)
        main.idleFor(Duration.ofSeconds(3))
        assertFalse("no engine answers here, so it beeps", ShadowToneGenerator.getPlayedTones().isEmpty())
    }

    @Test
    fun `turning her voice off during the request ends the cue but not the request`() {
        var audible = true
        val request = WakeUnlock(app) { audible }
        request.detected({ true }, {}, {})
        val engine = shadowOf(ShadowTextToSpeech.getLastTextToSpeechInstance())
        assertFalse(engine.isShutdown)
        audible = false
        main.idleFor(Duration.ofMillis(250))
        assertTrue(engine.isShutdown)
        main.idleFor(Duration.ofSeconds(3))
        assertTrue(ShadowToneGenerator.getPlayedTones().isEmpty())
        assertEquals(1, notices.activeNotifications.size)
        request.cancel()
    }

    @Test
    fun `only the attached unlock window requests system dismissal`() {
        detect()
        val rejected = Robolectric.buildActivity(WakeUnlockActivity::class.java,
            Intent(tap).setIdentifier("not-the-request")).setup().get()
        assertTrue(rejected.isFinishing)
        assertNull(keyguard(rejected).request)

        val accepted = Robolectric.buildActivity(WakeUnlockActivity::class.java, tap).create()
        assertFalse(accepted.get().isFinishing)
        assertNull(keyguard(accepted.get()).request)
        accepted.start().resume().postResume()
        assertSame(accepted.get().dismissal, requestedDismissal(accepted.get()))
    }

    @Test
    fun `notification and unlock window show only fixed neutral text`() {
        detect()
        assertEquals("Unlock to continue", notice.extras.getCharSequence(Notification.EXTRA_TITLE)?.toString())
        assertEquals("Tap to open the unlock screen.", notice.extras.getCharSequence(Notification.EXTRA_TEXT)?.toString())
        assertNull(notice.extras.getCharSequence(Notification.EXTRA_SUB_TEXT))
        assertNull(notice.extras.getCharSequence(Notification.EXTRA_INFO_TEXT))
        assertNull(notice.tickerText)
        assertTrue(notice.contentIntent.isImmutable)
        assertNull(tap.extras)
        assertNull(tap.data)

        // Even text injected into a copy with the correct request ID is not rendered.
        val supplied = Intent(tap).putExtra(Notification.EXTRA_TITLE, "Private title")
            .putExtra(Notification.EXTRA_TEXT, "Private transcript")
            .putExtra(Intent.EXTRA_TEXT, "Private caller text")
        val activity = Robolectric.buildActivity(WakeUnlockActivity::class.java, supplied).create().get()
        val content = activity.findViewById<ViewGroup>(android.R.id.content)
        assertEquals(1, content.childCount)
        assertEquals("Unlock to continue", (content.getChildAt(0) as TextView).text.toString())
    }

    @Test
    fun `authentication hands off once despite duplicate callbacks`() {
        val detectedAt = SystemClock.elapsedRealtime()
        detect()
        val postedDeadline = SystemClock.elapsedRealtime() + notice.timeoutAfter
        val callback = requestedDismissal(window().get())
        main.idleFor(Duration.ofSeconds(1))
        guard.setKeyguardLocked(false)
        callback.onDismissSucceeded()
        callback.onDismissCancelled()
        callback.onDismissSucceeded()
        assertEquals(listOf("resume"), outcomes)
        assertTrue(deadlines.single() in SystemClock.elapsedRealtime()..(detectedAt + 20_000L))
        assertEquals(postedDeadline, deadlines.single())
        assertTrue(notices.activeNotifications.isEmpty())
    }

    @Test
    fun `refusal wins over a late success`() {
        detect()
        val callback = requestedDismissal(window().get())
        callback.onDismissCancelled()
        guard.setKeyguardLocked(false)
        callback.onDismissSucceeded()
        assertEquals(listOf("cancel"), outcomes)
    }

    @Test
    fun `a success while still locked is not authorization`() {
        detect()
        requestedDismissal(window().get()).onDismissSucceeded()
        assertEquals(listOf("cancel"), outcomes)
    }

    @Test
    fun `revoking consent during authentication blocks success`() {
        detect()
        val callback = requestedDismissal(window().get())
        consent = false
        guard.setKeyguardLocked(false)
        callback.onDismissSucceeded()
        assertEquals(listOf("cancel"), outcomes)
    }

    @Test
    fun `deadline expires even without a tap and the saved intent is inert`() {
        detect()
        val intent = tap
        val timeout = notice.timeoutAfter
        assertTrue(timeout > 0)
        main.idleFor(Duration.ofMillis(timeout))
        assertTrue(notices.activeNotifications.isEmpty())
        guard.setKeyguardLocked(false)
        val late = Robolectric.buildActivity(WakeUnlockActivity::class.java, intent).create().get()
        assertTrue(late.isFinishing)
        assertEquals(listOf("cancel"), outcomes)
    }

    @Test
    fun `late success at the deadline loses even before the timeout runnable is dispatched`() {
        detect()
        val contentIntent = notice.contentIntent
        val timeout = notice.timeoutAfter
        val callback = requestedDismissal(window().get())
        ShadowSystemClock.advanceBy(Duration.ofMillis(timeout))
        guard.setKeyguardLocked(false)
        callback.onDismissSucceeded()
        assertEquals(listOf("cancel"), outcomes)
        main.idle()
        assertEquals(listOf("cancel"), outcomes)
        assertRetired(contentIntent)
    }

    @Test
    fun `an unlocked phone continues although the system never answers the dismissal`() {
        detect()
        val activity = window().get()
        val callback = requestedDismissal(activity)
        main.idleFor(Duration.ofSeconds(1))
        assertTrue(outcomes.isEmpty())
        guard.setKeyguardLocked(false)
        main.idleFor(Duration.ofMillis(250))
        assertEquals(listOf("resume"), outcomes)
        assertTrue(activity.isFinishing)
        assertTrue(notices.activeNotifications.isEmpty())

        // A late answer changes nothing.
        callback.onDismissCancelled()
        callback.onDismissSucceeded()
        assertEquals(listOf("resume"), outcomes)
    }

    @Test
    fun `a lock that engages after the display went off keeps the request`() {
        guard.setKeyguardLocked(false)
        power.setIsInteractive(false)
        detect()
        main.idleFor(Duration.ofSeconds(1))
        guard.setKeyguardLocked(true)
        main.idleFor(Duration.ofSeconds(1))
        power.setIsInteractive(true)
        main.idleFor(Duration.ofSeconds(1))
        assertTrue(outcomes.isEmpty())
        guard.setKeyguardLocked(false)
        main.idleFor(Duration.ofMillis(250))
        assertEquals(listOf("resume"), outcomes)
    }

    @Test
    fun `success delivered after cancel cannot resume or launch anything`() {
        detect()
        val contentIntent = notice.contentIntent
        val callback = requestedDismissal(window().get())
        wake.cancel()
        guard.setKeyguardLocked(false)
        callback.onDismissSucceeded()
        main.idle()
        assertTrue(outcomes.isEmpty())
        assertRetired(contentIntent)
    }

    @Test
    fun `turning the screen off retires the request before a later unlock`() {
        detect()
        val callback = requestedDismissal(window().get())
        power.setIsInteractive(false)
        main.idleFor(Duration.ofSeconds(1))
        power.setIsInteractive(true)
        guard.setKeyguardLocked(false)
        callback.onDismissSucceeded()
        assertEquals(listOf("cancel"), outcomes)
    }

    @Test
    fun `Stop invalidates both the old tap and its callback without cancelling the next request`() {
        detect()
        val old = tap
        val callback = requestedDismissal(window().get())
        wake.cancel()
        detect()
        val stale = Robolectric.buildActivity(WakeUnlockActivity::class.java, old).create().get()
        assertTrue(stale.isFinishing)
        callback.onDismissError()
        callback.onDismissSucceeded()
        assertTrue(outcomes.isEmpty())
        notice.deleteIntent.send()
        main.idle()
        assertEquals(listOf("cancel"), outcomes)
    }

    @Test
    fun `restoring an unlock activity cannot inherit a live detection`() {
        detect()
        val restored = Robolectric.buildActivity(WakeUnlockActivity::class.java, tap).create(Bundle()).get()
        assertTrue(restored.isFinishing)
        guard.setKeyguardLocked(false)
        restored.dismissal.onDismissSucceeded()
        assertEquals(listOf("cancel"), outcomes)
    }

    @Test
    fun `blocked notifications cancel rather than waiting invisibly`() {
        shadowOf(notices).setNotificationsEnabled(false)
        detect()
        assertEquals(listOf("cancel"), outcomes)
        assertTrue(notices.activeNotifications.isEmpty())
    }
}
