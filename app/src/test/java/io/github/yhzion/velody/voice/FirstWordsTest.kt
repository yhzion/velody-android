package io.github.yhzion.velody.voice

import android.bluetooth.BluetoothClass
import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.AudioRecord
import android.media.MediaRecorder
import androidx.test.core.app.ApplicationProvider
import java.util.concurrent.CopyOnWriteArrayList
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.annotation.RealObject
import org.robolectric.shadows.AudioDeviceInfoBuilder

/** Recorders in real time. One of the call audio mode is the headset's once the link stands, and a link is behind. */
@Implements(AudioRecord::class)
class RecordersInARoom {
    companion object {
        val opened = CopyOnWriteArrayList<Int>() // audio sources, in the order they were opened

        /** What sounds at a moment, in samples of the clock. */
        @Volatile
        var sound: (Long) -> Short = { 0 }

        /** When the headset's link stands; null: he wears none. */
        @Volatile
        var linkAt: Long? = null
        const val BEHIND = 24 * 120
        val headset: AudioDeviceInfo by lazy { AudioDeviceInfoBuilder.newBuilder().setType(AudioDeviceInfo.TYPE_BLUETOOTH_SCO).build() }

        fun now(): Long = System.nanoTime() / 1_000 * 24 / 1_000
    }

    @RealObject
    private lateinit var real: AudioRecord
    private var at = 0L

    private val linked get() = real.audioSource == MediaRecorder.AudioSource.VOICE_COMMUNICATION && linkAt?.let { now() >= it } == true

    @Implementation
    fun getRoutedDevice(): AudioDeviceInfo? = if (linked) headset else null // Robolectric cannot build the phone's own

    @Implementation
    fun startRecording() {
        opened.add(real.audioSource)
        at = now()
    }

    @Implementation
    fun read(into: ShortArray, offset: Int, size: Int): Int {
        val behind = if (linked) BEHIND else 0
        val wait = (at + size - now()) / 24
        if (wait > 0) Thread.sleep(wait)
        while (now() < at + size) Thread.yield()
        for (i in 0 until size) into[offset + i] = sound(at + i - behind)
        at += size
        return size
    }
}

/** From the moment he sees that he is heard nothing he says is lost (#178), on the real audio path with recorders that open late. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [WatchedAudioManager::class, ShadowEchoCanceler::class, ShadowAudioEffectSwitch::class, RecordersInARoom::class])
class FirstWordsTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val manager get() = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val thread = AudioThread()
    private val inUse = CopyOnWriteArrayList<AudioInUse>()
    private val sent = CopyOnWriteArrayList<ShortArray>()
    private lateinit var audio: DuplexAudio

    @Before
    fun up() {
        shadowOf(ApplicationProvider.getApplicationContext<android.app.Application>()).grantPermissions(android.Manifest.permission.RECORD_AUDIO)
        RecordersInARoom.opened.clear()
        RecordersInARoom.linkAt = null
        RecordersInARoom.sound = { 0 }
        audio = DuplexAudio(context, thread)
        audio.listener = object : DuplexAudio.Listener {
            override fun onAudioInUse(now: AudioInUse) {
                inUse.add(now)
            }

            override fun onCapture(samples: ShortArray) {
                sent.add(samples)
            }

            override fun onLevels(micLevel: Float, micWave: FloatArray, voiceLevel: Float, voiceWave: FloatArray) {}
        }
        idle() // it reads the list of devices when it begins, which wear() changes
    }

    @After
    fun down() {
        audio.setCaptureMode(CaptureMode.OFF)
        idle()
    }

    private fun idle() = shadowOf(thread.looper).idle()

    private var worn = false

    private fun wear(deviceClass: Int) {
        worn = true
        val speaker = AudioDeviceInfoBuilder.newBuilder().setType(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER).build()
        shadowOf(manager).addAvailableCommunicationDevice(speaker, false)
        shadowOf(manager).addAvailableCommunicationDevice(bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, deviceClass), false)
        shadowOf(manager).setOutputDevices(listOf(speaker, bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, deviceClass)))
    }

    /** From [t0] on: words of 500 ms, pauses of 400 ms; no two samples of a word are alike. */
    private fun speech(t0: Long): (Long) -> Short = { t ->
        val since = t - t0
        if (since < 0 || since % (900 * 24) >= 500 * 24) 0 else (3000 + since % 25_000).toInt().toShort()
    }

    /** He holds the screen or unmutes, sees that he is heard, and speaks for [ms]. Returns what he said and what the gateway got of it. */
    private fun touchAndSpeak(ms: Long, inHand: Boolean): Pair<List<Short>, List<Short>> {
        if (worn) RecordersInARoom.linkAt = RecordersInARoom.now() + 1_300 * 24
        audio.setCaptureMode(CaptureMode.FULL, inHand)
        idle()
        waitFor { audio.hears }
        val begun = RecordersInARoom.now() + 24 * 20
        val said = speech(begun)
        RecordersInARoom.sound = said
        val until = begun + ms * 24
        while (RecordersInARoom.now() < until) {
            idle()
            Thread.sleep(20)
        }
        val got = sent.flatMap { it.asIterable() }.filter { it.toInt() != 0 }
        return (0 until (ms + 1_000) * 24).map { said(begun + it) }.filter { it.toInt() != 0 } to got
    }

    private fun waitFor(condition: () -> Boolean) {
        val until = System.nanoTime() + 5_000_000_000
        while (!condition() && System.nanoTime() < until) Thread.sleep(5)
        assertTrue(condition())
    }

    private fun assertHeardOnce(said: List<Short>, got: List<Short>) {
        assertTrue("${got.size} of ${said.size} samples", got.size >= said.size - 24 * 1_100) // a second more than he was heard
        val wrong = got.indices.firstOrNull { got[it] != said.getOrNull(it) }
        assertNull("the first sample that is not his, of ${got.size}: at ${wrong?.div(24)} ms of his words", wrong)
    }

    @Test
    fun everyWordIsHeardOnceWhenTheHeadsetsMicrophoneComesLate() {
        wear(BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET)
        val (said, got) = touchAndSpeak(4_500, inHand = false)
        assertHeardOnce(said, got)
        assertEquals("the headset's microphone in the end", AudioInUse(true, "bt_sco", "bt_sco"), inUse.last())
        assertTrue("the phone's before it: $inUse", AudioInUse(true, "builtin_mic", "bt_sco") in inUse)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
    }

    @Test
    fun withThePhoneInHisHandTheMicrophoneThatIsOpenStaysAndTheEarphonesKeepTheirMusic() {
        wear(BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET)
        val (said, got) = touchAndSpeak(2_000, inHand = true)
        assertHeardOnce(said, got)
        assertEquals("one recorder all the time", listOf(MediaRecorder.AudioSource.VOICE_RECOGNITION), RecordersInARoom.opened)
        assertNull("no call link is asked for", manager.communicationDevice)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertEquals("she is in his ears only", AudioInUse(true, "builtin_mic", "bt_a2dp"), inUse.last())
    }

    @Test
    fun aRequestThatBecomesAConversationGetsTheHeadsetsMicrophone() {
        wear(BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET)
        touchAndSpeak(600, inHand = true)
        audio.setCaptureMode(CaptureMode.FULL, inHand = false) // he unmutes the microphone
        shadowOf(thread.looper).idleFor(java.time.Duration.ofSeconds(1))
        assertEquals(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, manager.communicationDevice?.type)
        val until = System.nanoTime() + 5_000_000_000
        while (inUse.last().mic != "bt_sco" && System.nanoTime() < until) {
            Thread.sleep(20)
            idle()
        }
        assertEquals(AudioInUse(true, "bt_sco", "bt_sco"), inUse.last())
    }

    @Test
    fun aCarIsNoEarphoneSoItsMicrophoneAndTheCancellerAreUsedEvenAfterATouch() {
        wear(BluetoothClass.Device.AUDIO_VIDEO_CAR_AUDIO)
        audio.setCaptureMode(CaptureMode.FULL, inHand = true)
        idle()
        assertEquals(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, manager.communicationDevice?.type)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
    }

    @Test
    fun withoutAHeadsetTheFirstWordsAreHeardAsWellAndTheEchoCancellerTakesOver() {
        val (said, got) = touchAndSpeak(3_000, inHand = true)
        // Two recorders of one microphone meet by the clock they were read with, which a busy test machine reads late.
        val lead = said.zip(got).takeWhile { (a, b) -> a == b }.size
        assertTrue("whole up to ${lead / 24} ms, longer than the first recorder used to live", lead > 24 * 250)
        // From there on nothing is missing and nothing comes twice, but for the few milliseconds that clock is off.
        val shift = (-480..480).firstOrNull { s -> (got.size - 4_800 until got.size).all { got[it] == said.getOrNull(it + s) } }
        assertTrue("the last of ${got.size} samples are his", shift != null)
        assertEquals(AudioInUse(true, "builtin_mic", "builtin_speaker"), inUse.last())
        assertEquals(MediaRecorder.AudioSource.VOICE_COMMUNICATION, RecordersInARoom.opened.last())
    }

    @Test
    fun whatWasRecordedRightBeforeHeMutedArrivesAndSilenceFillsUpItsChunk() {
        wear(BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET) // in his hand: one recorder all the time
        RecordersInARoom.sound = { t -> (1 + t % 30_000).toInt().toShort() }
        audio.setCaptureMode(CaptureMode.FULL, inHand = true)
        idle()
        waitFor { sent.isNotEmpty() } // two blocks are recorded, and the rest of the second one waits for its chunk to be full
        audio.setCaptureMode(CaptureMode.MUTED, inHand = true)
        waitFor { sent.last().last().toInt() == 0 }
        val all = sent.flatMap { it.asIterable() }.map { it.toInt() }
        val his = all.takeWhile { it != 0 }
        assertTrue("silence from there on", all.drop(his.size).all { it == 0 })
        assertTrue("both blocks: ${his.size} samples", his.size >= 2 * 2400)
        assertEquals("every block that was recorded, to its end", 0, his.size % 2400)
        assertTrue("without a hole", his.zipWithNext().all { (a, b) -> b == a % 30_000 + 1 })
    }

    @Test
    @Config(shadows = [VoiceTrackVolume::class])
    fun heIsNotShownAsHeardWhileTheMicrophoneThatStandsInHearsHer() {
        wear(BluetoothClass.Device.AUDIO_VIDEO_WEARABLE_HEADSET)
        RecordersInARoom.linkAt = RecordersInARoom.now() + 4_000 * 24
        RecordersInARoom.sound = { 100 }
        audio.setCaptureMode(CaptureMode.FULL)
        idle()
        waitFor { audio.hears }
        repeat(3) { audio.enqueuePlayback(ByteArray(6400) { 20 }) }
        waitFor { !audio.hears } // silence goes out in the place of her echo
        waitFor { audio.hears } // her voice has died away
    }

    @Test
    fun whileHeIsMutedAsMuchSilenceLeavesThePhoneAsHeSpeaksAndNothingOfHisWords() {
        RecordersInARoom.sound = { 100 }
        audio.setCaptureMode(CaptureMode.FULL)
        idle()
        waitFor { sent.any { chunk -> chunk.any { it.toInt() == 100 } } }
        audio.setCaptureMode(CaptureMode.MUTED) // counts at once, whatever the audio thread is doing
        waitFor { !audio.hears }
        Thread.sleep(200) // the chunk that holds the end of his last word
        sent.clear()
        val from = System.nanoTime()
        Thread.sleep(1_000)
        val chunks = sent.toList()
        val passed = (System.nanoTime() - from) / 1_000_000
        assertEquals("nothing of his words", 0, chunks.sumOf { chunk -> chunk.count { it.toInt() != 0 } })
        val ms = chunks.sumOf { it.size } / 24
        assertTrue("the gateway's clock runs on: $ms ms of silence in $passed ms", ms in passed - 400..passed + 400)
        audio.setCaptureMode(CaptureMode.FULL)
        waitFor { sent.any { chunk -> chunk.any { it.toInt() == 100 } } }
    }
}
