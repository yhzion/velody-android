package io.github.yhzion.velody.samples

import android.Manifest
import android.app.Application
import android.media.AudioManager
import android.media.MediaRecorder
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.TextView
import androidx.core.view.children
import androidx.test.core.app.ApplicationProvider
import io.github.yhzion.velody.VelodyRuntime
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.StandbyRecord
import io.github.yhzion.velody.voice.StandbyRecordBuilder
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.WakeState
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.util.ReflectionHelpers
import java.nio.ByteBuffer
import java.nio.ByteOrder

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [34], shadows = [StandbyRecordBuilder::class, StandbyRecord::class])
class SamplesActivityTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val main = shadowOf(Looper.getMainLooper())
    private val phone = shadowOf(app.getSystemService(AudioManager::class.java))
    private lateinit var host: ActivityController<SamplesActivity>
    private val folder get() = Take.folder(app)

    @Before
    fun up() {
        StandbyRecord.events.clear()
        StandbyRecord.reads.set(0)
        StandbyRecord.zeros = 0
        phone.setActiveRecordingConfigurations(emptyList(), false)
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        host = Robolectric.buildActivity(SamplesActivity::class.java).setup()
    }

    @After
    fun down() {
        StandbyRecordBuilder.refuse = false
        VelodyRuntime.instance = null
        host.pause().stop().destroy()
    }

    private fun View.all(): Sequence<View> = sequenceOf(this) + ((this as? ViewGroup)?.children?.flatMap { it.all() } ?: emptySequence())
    private fun texts() = host.get().window.decorView.all().filterIsInstance<TextView>().map { it.text.toString() }.toList()
    private fun button(name: String) = host.get().window.decorView.all().filterIsInstance<Button>().first { it.text.toString() == name }
    private fun recorderGone() = StandbyRecord.events.any { it.action == StandbyRecord.Action.RELEASE }

    private fun waitFor(what: String, condition: () -> Boolean) {
        val until = System.nanoTime() + 10_000_000_000
        while (!condition() && System.nanoTime() < until) {
            Thread.sleep(5)
            main.idle()
        }
        assertTrue(what, condition())
    }

    @Test
    fun `a whole take becomes one file that can be cut by the clock`() {
        button("Start").performClick()
        waitFor("saved") { Take.HAND.file(app).exists() }
        assertEquals(listOf("hand.wav"), folder.list()!!.toList())
        val bytes = ByteBuffer.wrap(Take.HAND.file(app).readBytes()).order(ByteOrder.LITTLE_ENDIAN)
        assertEquals(24_000, bytes.getInt(24))
        assertEquals((5 + 10 * 4) * 24_000 * 2, bytes.getInt(40))
        assertEquals(44 + bytes.getInt(40), bytes.capacity())
        assertEquals(7000.toShort(), bytes.getShort(44))
        // One even tone is no speech: he is told, and stays to do it again.
        assertTrue(texts().any { "10개 중 0개만" in it })
        assertTrue(texts().any { "Step 1 of 6" in it })
    }

    @Test
    fun `he goes on where something is missing and is told when nothing is`() {
        folder.mkdirs()
        (Take.entries - Take.QUIET).forEach { it.file(app).writeBytes(byteArrayOf(1)) }
        host.pause().stop().destroy()
        host = Robolectric.buildActivity(SamplesActivity::class.java).setup()
        assertTrue(texts().any { "Step 6 of 6" in it })
        button("Start").performClick()
        waitFor("told") { texts().any { "모두 끝났습니다" in it } }
        assertEquals(6, folder.list()!!.size)
    }

    @Test
    fun `a take that another app silences is not kept`() {
        // Which session the recorder gets is known only once it is open.
        phone.setActiveRecordingConfigurations(List(200) { session ->
            phone.createActiveRecordingConfiguration(session, MediaRecorder.AudioSource.VOICE_RECOGNITION, app.packageName)
                .also { ReflectionHelpers.setField(it, "mClientSilenced", true) }
        }, false)
        button("Start").performClick()
        waitFor("told") { texts().any { "녹음하지 못했습니다" in it } }
        assertTrue(recorderGone())
        assertFalse(folder.exists())
    }

    @Test
    fun `leaving in the middle keeps the older recording and closes the microphone`() {
        folder.mkdirs()
        val older = byteArrayOf(1, 2, 3)
        Take.HAND.file(app).writeBytes(older)
        host.pause().stop().destroy()
        host = Robolectric.buildActivity(SamplesActivity::class.java).setup()
        button("Back").performClick()
        button("Record again").performClick()
        host.pause()
        waitFor("the recorder is closed") { recorderGone() }
        main.idle()
        assertArrayEquals(older, Take.HAND.file(app).readBytes())
        assertEquals(1, folder.list()!!.size)
        host.resume()
        assertTrue(button("Record again").isShown)
    }

    @Test
    fun `a microphone that does not open is told and leaves nothing`() {
        StandbyRecordBuilder.refuse = true
        button("Start").performClick()
        waitFor("told") { texts().any { "녹음하지 못했습니다" in it } }
        assertFalse(folder.exists())
        assertTrue(button("Start").isEnabled)
    }

    @Test
    fun `Velody stops listening before he records`() {
        val velody = PreviewVoiceController(UiState(wake = WakeState.WAITING))
        VelodyRuntime.instance = velody
        button("Start").performClick()
        assertEquals(WakeState.OFF, velody.ui.value.wake)
        button("Stop").performClick()
        assertFalse(folder.exists())
    }

    @Test
    fun `the lines change by the clock of the recording`() {
        val rate = 24_000
        val take = Take.HAND
        assertEquals(-1, take.at(0).line)
        assertEquals(1, take.at(5 * rate - 1).left)
        assertTrue(take.at(5 * rate).let { it.line == 0 && it.speaking })
        assertTrue(take.at(8 * rate).let { it.line == 0 && !it.speaking })
        assertTrue(take.at(9 * rate).let { it.line == 1 && it.speaking })
        assertEquals(9, take.at(take.samples - 1).line)
    }

    @Test
    fun `lines that do not stand out of the room are not counted as heard`() {
        val take = Take.DESK
        val random = java.util.Random(1)
        val pcm = ShortArray(take.samples) { (random.nextGaussian() * 80).toInt().toShort() }
        assertEquals(0, take.heard(pcm))
        for (line in listOf(0, 4, 9)) {
            val from = (take.lead + line * (take.speak + take.rest)) * 24_000
            for (i in from until from + 12_000) pcm[i] = (random.nextGaussian() * 1500).toInt().toShort()
        }
        assertEquals(3, take.heard(pcm))
    }
}
