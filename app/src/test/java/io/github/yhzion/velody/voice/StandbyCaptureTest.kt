package io.github.yhzion.velody.voice

import android.Manifest
import android.app.Application
import android.bluetooth.BluetoothClass
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioRecordingConfiguration
import android.media.MediaRecorder
import android.os.Build
import androidx.test.core.app.ApplicationProvider
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
import org.robolectric.shadow.api.Shadow
import org.robolectric.util.ReflectionHelpers

@Implements(AudioRecord.Builder::class)
class StandbyRecordBuilder {
    companion object {
        val sessions = CopyOnWriteArrayList<Int>()
        @Volatile var refuse = false
        @Volatile var beforeBuild: (() -> Unit)? = null
    }

    @RealObject private lateinit var real: AudioRecord.Builder

    @Implementation
    fun build(): AudioRecord {
        check(!refuse)
        beforeBuild?.invoke()
        val record = Shadow.directlyOn<AudioRecord, AudioRecord.Builder>(real, AudioRecord.Builder::class.java, "build")
        sessions.add(record.audioSessionId)
        return record
    }
}

@Implements(AudioRecord::class)
class StandbyRecord {
    enum class Action { START, STOP, RELEASE }
    data class Event(val action: Action, val session: Int)

    companion object {
        val events = CopyOnWriteArrayList<Event>()
        val reads = AtomicInteger()
        @Volatile var zeros = 0 // so many reads give nothing yet
    }

    @RealObject private lateinit var real: AudioRecord
    private var started = false

    @Implementation
    fun startRecording() {
        started = true
        events.add(Event(Action.START, real.audioSessionId))
    }

    @Implementation
    fun getRecordingState() = if (started) AudioRecord.RECORDSTATE_RECORDING else AudioRecord.RECORDSTATE_STOPPED

    @Implementation
    fun read(samples: ShortArray, offset: Int, count: Int): Int {
        samples.fill(if (reads.incrementAndGet() > zeros) 7000 else 0, offset, offset + count)
        return count
    }

    @Implementation
    fun stop() {
        started = false
        events.add(Event(Action.STOP, real.audioSessionId))
    }

    @Implementation
    fun release() {
        if (Thread.currentThread().name == "Finalizer") return // the garbage collector releases what an earlier test used once more
        events.add(Event(Action.RELEASE, real.audioSessionId))
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], shadows = [WatchedAudioManager::class, StandbyRecordBuilder::class, StandbyRecord::class, VoiceTrackVolume::class])
class StandbyCaptureTest {
    private val app = ApplicationProvider.getApplicationContext<Application>()
    private val manager = app.getSystemService(AudioManager::class.java)
    private val phone get() = shadowOf(manager)
    private val thread = AudioThread()
    private lateinit var audio: DuplexAudio
    private val sessions get() = StandbyRecordBuilder.sessions
    private val resets = AtomicInteger()
    private val failures = AtomicInteger()
    private val levels = AtomicInteger()
    private val reports = AtomicInteger()
    private val local = LinkedBlockingQueue<Int>()
    private val sent = LinkedBlockingQueue<ShortArray>()
    @Volatile private var afterCapture: (() -> Unit)? = null

    private fun idle() = shadowOf(thread.looper).idle()
    private fun pass(seconds: Long) = shadowOf(thread.looper).idleFor(Duration.ofSeconds(seconds))
    private fun switch(mode: CaptureMode) {
        audio.setCaptureMode(mode)
        idle()
    }

    @Before
    fun up() {
        shadowOf(app).grantPermissions(Manifest.permission.RECORD_AUDIO)
        sessions.clear()
        StandbyRecord.events.clear()
        StandbyRecord.reads.set(0)
        StandbyRecord.zeros = 0
        VoiceTrackVolume.events.clear()
        DuplexAudio.debugCapture = { Thread.sleep(10); ShortArray(2400) { 7000 } }
        audio = DuplexAudio(app, thread)
        audio.onLocalAudio = { _, count -> local.offer(count) }
        audio.onLocalReset = { resets.incrementAndGet() }
        audio.onLocalFailure = { failures.incrementAndGet() }
        audio.listener = object : DuplexAudio.Listener {
            override fun onAudioInUse(now: AudioInUse) { reports.incrementAndGet() }
            override fun onLevels(micLevel: Float, micWave: FloatArray, voiceLevel: Float, voiceWave: FloatArray) {
                levels.incrementAndGet()
            }
            override fun onCapture(samples: ShortArray) {
                sent.offer(samples)
                afterCapture?.invoke()
            }
        }
        idle()
    }

    @After
    fun down() {
        switch(CaptureMode.OFF)
        DuplexAudio.debugCapture = null
        StandbyRecordBuilder.refuse = false
        StandbyRecordBuilder.beforeBuild = null
        VoiceTrackVolume.events.clear()
        thread.looper.quitSafely()
        audio.ears.looper.quitSafely()
    }

    private fun recording(vararg configs: AudioRecordingConfiguration, notify: Boolean = true) {
        thread.handler.post { phone.setActiveRecordingConfigurations(configs.toList(), notify) }
        idle()
    }

    private fun recorder(id: Int, source: Int = MediaRecorder.AudioSource.MIC) =
        phone.createActiveRecordingConfiguration(id, source, "other.recorder")

    private fun assertNewSamples() {
        val samples = sent.poll(3, TimeUnit.SECONDS)
        assertTrue("expected a chunk containing only new samples", samples != null && samples.all { it == 7000.toShort() })
    }

    private fun assertPrivate() {
        assertEquals(0, levels.get())
        assertEquals(0, reports.get())
        assertTrue(sent.isEmpty())
        assertTrue(VoiceTrackVolume.events.isEmpty())
        assertFalse(audio.hears)
        assertFalse(audio.inCallMode)
        assertFalse(audio.echoReference(CaptureMode.LOCAL))
    }

    @Test
    fun localIsOneUnchunkedInputEvenAcrossAChangeOfRoute() {
        switch(CaptureMode.LOCAL)
        assertEquals(2400, local.poll(3, TimeUnit.SECONDS))
        assertEquals(1, sessions.size)
        recording(recorder(sessions.single()), recorder(4710, 1999)) // our recorder and HOTWORD
        repeat(2) { audio.enqueuePlayback(ByteArray(6400) { 1 }) }
        assertEquals(0, resets.get())
        val speaker = bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        phone.addOutputDevice(speaker, true)
        pass(1)
        assertEquals(1, resets.get())
        assertEquals(2, sessions.size)
        local.clear()
        assertEquals(2400, local.poll(3, TimeUnit.SECONDS))
        switch(CaptureMode.OFF)
        assertEquals(2, resets.get())
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertPrivate()
    }

    @Test
    fun aReadAlreadyStartedInStandbyCannotBecomeTheFirstChunkOfATap() {
        val reading = CountDownLatch(1)
        val finish = CountDownLatch(1)
        DuplexAudio.debugCapture = {
            reading.countDown()
            finish.await(3, TimeUnit.SECONDS)
            ShortArray(2400) { 3000 }
        }
        switch(CaptureMode.LOCAL)
        try {
            assertTrue(reading.await(3, TimeUnit.SECONDS))
            DuplexAudio.debugCapture = { Thread.sleep(10); ShortArray(2400) { 7000 } }
            audio.setCaptureMode(CaptureMode.FULL, inHand = true)
        } finally {
            finish.countDown()
        }
        idle()
        assertEquals(1, resets.get())
        assertTrue(local.isEmpty())
        repeat(3) { assertNewSamples() }
    }

    @Test
    fun evenAnOvertakenLocalBoundaryDiscardsBothOldReadersAndTheirPartialChunk() {
        val readers = CountDownLatch(2)
        val release = CountDownLatch(1)
        val firstRead = ThreadLocal<Boolean>()
        DuplexAudio.debugCapture = {
            if (firstRead.get() == null) {
                firstRead.set(true)
            } else {
                readers.countDown() // one block in the chunker and one waiting for relay settlement
                release.await(3, TimeUnit.SECONDS)
            }
            ShortArray(2400) { 3000 }
        }
        switch(CaptureMode.FULL)
        val busy = CountDownLatch(1)
        try {
            assertTrue(readers.await(3, TimeUnit.SECONDS))
            thread.handler.post { busy.await(3, TimeUnit.SECONDS) }
            audio.setCaptureMode(CaptureMode.LOCAL)
            audio.setCaptureMode(CaptureMode.FULL)
            DuplexAudio.debugCapture = { Thread.sleep(10); ShortArray(2400) { 7000 } }
            release.countDown()
        } finally {
            release.countDown()
            busy.countDown()
        }
        idle()
        repeat(3) { assertNewSamples() }
        assertTrue(local.isEmpty())
        assertEquals(4, sessions.size)
    }

    @Test
    fun failedSecondRecorderCannotCarryFirstWordsIntoANewConversation() {
        val oldReader = LinkedBlockingQueue<Thread>()
        val failedSecond = CountDownLatch(1)
        val reads = AtomicInteger()
        DuplexAudio.debugCapture = {
            if (reads.getAndIncrement() != 0) {
                // This read is reached only after the old marker has entered the partial chunk.
                oldReader.offer(Thread.currentThread())
                error("first-word recorder stopped delivering")
            }
            ShortArray(1200) { 5213 }
        }
        StandbyRecordBuilder.beforeBuild = {
            if (sessions.size == 1) {
                // Let the relay lose its fallback while the audio handler is still opening recorder two.
                val reader = checkNotNull(oldReader.poll(3, TimeUnit.SECONDS))
                reader.join(3000)
                check(!reader.isAlive)
                failedSecond.countDown()
                error("second recorder could not open")
            }
        }
        switch(CaptureMode.FULL)
        assertEquals(0L, failedSecond.count)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        assertEquals(StandbyRecord.Event(StandbyRecord.Action.RELEASE, sessions.single()), StandbyRecord.events.lastOrNull())
        assertTrue("the old marker was shorter than a packet", sent.isEmpty())

        StandbyRecordBuilder.beforeBuild = null
        DuplexAudio.debugCapture = { Thread.sleep(10); ShortArray(2400) { 7000 } }
        switch(CaptureMode.FULL)
        repeat(3) { assertNewSamples() }
        switch(CaptureMode.OFF)
        assertTrue(sent.all { chunk -> chunk.all { it == 7000.toShort() } })
    }

    @Test
    fun competitionEvenIfSilencedBlocksColdEntryAndIsRecheckedAfterTheGracePeriod() {
        val keyboard = recorder(4711).also { ReflectionHelpers.setField(it, "mClientSilenced", true) }
        recording(keyboard)
        switch(CaptureMode.LOCAL)
        assertTrue(sessions.isEmpty())
        recording()
        pass(4)
        recording(recorder(4712), notify = false) // a second app is already there, its callback is late
        pass(5)
        assertTrue(sessions.isEmpty())
        recording()
        pass(9)
        assertEquals(2400, local.poll(3, TimeUnit.SECONDS))
        recording(keyboard)
        assertEquals(1, resets.get())
        assertNull("no handover silence", sent.poll(300, TimeUnit.MILLISECONDS))
        recording()
        switch(CaptureMode.OFF)
        pass(9)
        assertEquals(1, sessions.size)
        assertEquals(0, failures.get())
        assertPrivate()
    }

    @Test
    fun aSilencedRecorderLeftOpenElsewhereDoesNotKeepAConversationFromHearingHim() {
        val leftOpen = recorder(4711).also { ReflectionHelpers.setField(it, "mClientSilenced", true) }
        recording(leftOpen)
        switch(CaptureMode.FULL)
        repeat(2) { assertNewSamples() }
        recording(leftOpen)
        assertTrue(audio.inCallMode)
        recording()
        recording(leftOpen) // stopped and started again during the conversation: now he wants it to record
        assertFalse(audio.inCallMode)
        sent.clear()
        val quiet = sent.poll(3, TimeUnit.SECONDS)
        assertTrue(quiet != null && quiet.all { it == 0.toShort() })
    }

    @Test
    fun aRecorderStartedDuringAConversationGetsTheMicrophoneEvenIfVelodySilencedIt() {
        switch(CaptureMode.FULL)
        assertNewSamples()
        assertTrue(audio.inCallMode)
        recording(recorder(4711).also { ReflectionHelpers.setField(it, "mClientSilenced", true) })
        assertFalse(audio.inCallMode)
        assertEquals(AudioManager.MODE_NORMAL, manager.mode)
        sent.clear()
        val quiet = sent.poll(3, TimeUnit.SECONDS)
        assertTrue(quiet != null && quiet.all { it == 0.toShort() })

        recording(recorder(4711)) // Velody has let go: now it hears him, for as long as it likes
        pass(30)
        assertFalse(audio.inCallMode)
        recording()
        pass(9)
        assertTrue(audio.inCallMode)

        recording(recorder(4712).also { ReflectionHelpers.setField(it, "mClientSilenced", true) })
        assertFalse(audio.inCallMode)
        pass(9) // it stays silenced without Velody, too: nobody uses the microphone
        assertTrue(audio.inCallMode)
        sent.clear()
        assertNewSamples()
    }

    @Test
    fun standbyReleasesBeforeYieldingAndNeverReopensAfterStop() {
        DuplexAudio.debugCapture = null // exercise actual start, stop and release calls
        val keyboard = recorder(4711)
        val expected = mutableListOf<StandbyRecord.Event>()
        fun started() {
            assertEquals(2400, local.poll(3, TimeUnit.SECONDS))
            expected.add(StandbyRecord.Event(StandbyRecord.Action.START, sessions.last()))
            assertEquals(expected, StandbyRecord.events)
        }
        fun released(session: Int) {
            expected.add(StandbyRecord.Event(StandbyRecord.Action.STOP, session))
            expected.add(StandbyRecord.Event(StandbyRecord.Action.RELEASE, session))
            assertEquals(expected, StandbyRecord.events)
            local.clear()
        }

        switch(CaptureMode.LOCAL)
        started()
        val first = sessions.single()
        recording(keyboard)
        released(first) // the keyboard's takeover callback returned with our recorder released
        pass(9)
        assertEquals(expected, StandbyRecord.events)

        recording()
        pass(9)
        started()
        val second = sessions.last()
        val speaker = bluetooth(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, BluetoothClass.Device.AUDIO_VIDEO_LOUDSPEAKER)
        phone.addOutputDevice(speaker, true)
        idle()
        released(second)
        pass(1)
        started()

        val third = sessions.last()
        recording(keyboard)
        released(third)
        // Keep the registered callback to simulate deliveries that were already in flight when Stop unregistered it.
        val callback = ReflectionHelpers.getField<Set<AudioManager.AudioRecordingCallback>>(phone, "audioRecordingCallbacks").single()
        switch(CaptureMode.OFF)
        recording(notify = false)
        thread.handler.post { repeat(2) { callback.onRecordingConfigChanged(mutableListOf()) } }
        pass(17)
        assertEquals(expected, StandbyRecord.events)
        assertEquals(listOf(first, second, third), sessions)
    }

    @Test
    fun switchingToStandbyAlsoCutsOffAnExistingConversationSilenceClock() {
        DuplexAudio.debugCapture = { Thread.sleep(10); null }
        switch(CaptureMode.MUTED)
        val finishPacket = CountDownLatch(1)
        afterCapture = { finishPacket.await(3, TimeUnit.SECONDS) }
        recording(recorder(4711))
        val clock = ReflectionHelpers.getField<Thread>(audio, "silenceThread")
        try {
            val silence = sent.poll(3, TimeUnit.SECONDS)
            assertTrue(silence != null && silence.all { it == 0.toShort() })
            val applyMode = CountDownLatch(1)
            thread.handler.post { applyMode.await() }
            try {
                audio.setCaptureMode(CaptureMode.LOCAL)
                finishPacket.countDown()
                clock.join(3000)
                assertFalse("the silence clock must stop before LOCAL is applied", clock.isAlive)
                assertTrue("no capture callback after requesting LOCAL", sent.isEmpty())
            } finally {
                applyMode.countDown()
            }
        } finally {
            finishPacket.countDown()
        }
        idle()
        assertTrue(sent.isEmpty())
        assertFalse(audio.inCallMode)
        assertEquals(2, sessions.size)
    }

    private fun ringAcrossConversationHandover(): Int {
        switch(CaptureMode.FULL)
        assertNewSamples()
        val opened = sessions.size
        recording(recorder(4711))
        assertFalse(audio.inCallMode)
        manager.mode = AudioManager.MODE_RINGTONE
        recording()
        pass(9)
        assertEquals("no recorder while ringing", opened, sessions.size)
        assertEquals(AudioManager.MODE_RINGTONE, manager.mode)
        return opened
    }

    @Test
    @Config(sdk = [30, 34])
    fun conversationWaitsForRingingToEndAndResumesOnce() {
        val opened = ringAcrossConversationHandover()
        val reportsBefore = reports.get()
        manager.mode = AudioManager.MODE_NORMAL // no mode notification, as on Android 11
        pass(8)
        assertEquals(opened + 2, sessions.size) // first-word and call recorders for one resume
        assertTrue(audio.inCallMode)
        assertTrue(reports.get() > reportsBefore)
        pass(16)
        assertEquals(opened + 2, sessions.size)
    }

    @Test
    @Config(sdk = [30, 34])
    fun stopDuringRingingCancelsTheScheduledConversationResume() {
        val opened = ringAcrossConversationHandover()
        val retry = ReflectionHelpers.getField<Runnable>(audio, "takeMicBack")
        assertTrue(thread.handler.hasCallbacks(retry))
        switch(CaptureMode.OFF)
        assertFalse(thread.handler.hasCallbacks(retry))
        manager.mode = AudioManager.MODE_NORMAL
        pass(17)
        assertEquals(opened, sessions.size)
        assertFalse(audio.inCallMode)
    }

    @Test
    @Config(sdk = [30, 34])
    fun thePhoneCanAlreadyBeRingingOrTakeStandbyAndGiveItBackToAnotherApp() {
        fun mode(value: Int) {
            manager.mode = value
            if (Build.VERSION.SDK_INT >= 31) audio.onAudioModeChanged(value)
            pass(1)
        }
        manager.mode = AudioManager.MODE_RINGTONE
        switch(CaptureMode.LOCAL)
        mode(AudioManager.MODE_IN_CALL)
        assertTrue(sessions.isEmpty())
        mode(AudioManager.MODE_NORMAL)
        pass(9)
        assertEquals(2400, local.poll(3, TimeUnit.SECONDS))
        mode(AudioManager.MODE_RINGTONE)
        assertEquals(1, resets.get())
        mode(AudioManager.MODE_IN_COMMUNICATION)
        pass(9)
        assertEquals(1, sessions.size)
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
        assertEquals(0, failures.get())
        assertPrivate()
    }

    /** What a local listener gets first from a recorder that begins with [zeros] empty reads, and with which read. */
    private fun firstHeard(zeros: Int): Pair<Short, Int>? {
        val first = LinkedBlockingQueue<Pair<Short, Int>>()
        audio.onLocalAudio = { samples, _ -> first.offer(samples[0] to StandbyRecord.reads.get()) }
        DuplexAudio.debugCapture = null
        StandbyRecord.zeros = zeros
        switch(CaptureMode.LOCAL)
        return first.poll(3, TimeUnit.SECONDS)
    }

    @Test
    fun theZerosOfARecorderBeingSwitchedOnAreNotTakenForAQuietRoom() =
        assertEquals(7000.toShort() to 5, firstHeard(zeros = 4))

    @Test
    fun aSecondOfZerosIsSilence() = assertEquals(0.toShort() to 10, firstHeard(zeros = Int.MAX_VALUE))

    @Test
    fun theCallModeVelodyHasJustLeftIsNobodyElses() {
        val watched = phone as WatchedAudioManager
        for (told in listOf(true, false)) { // does the phone tell that the conversation's recorder is gone?
            switch(CaptureMode.FULL)
            assertEquals(AudioManager.MODE_IN_COMMUNICATION, manager.mode)
            val before = sessions.size
            watched.late = true
            switch(CaptureMode.LOCAL)
            if (told) recording()
            assertEquals("not yet", before, sessions.size)
            watched.late = false
            manager.mode = AudioManager.MODE_NORMAL
            pass(1)
            assertEquals(before + 1, sessions.size)
        }

        switch(CaptureMode.FULL)
        val before = sessions.size
        watched.late = true
        switch(CaptureMode.LOCAL)
        pass(1)
        assertEquals(before, sessions.size)
        watched.late = false
        manager.mode = AudioManager.MODE_NORMAL
        audio.onAudioModeChanged(AudioManager.MODE_NORMAL)
        pass(1)
        assertEquals("one that stays is somebody's, and he may go on", before, sessions.size)
        pass(9)
        assertEquals(before + 1, sessions.size)
    }

    @Test
    fun anUnexpectedOpenFailureIsReportedOnceAndLeavesNoRecoveryWork() {
        StandbyRecordBuilder.refuse = true
        switch(CaptureMode.LOCAL)
        StandbyRecordBuilder.refuse = false
        recording(recorder(4711))
        recording()
        pass(9)
        assertEquals(1, failures.get())
        assertTrue(sessions.isEmpty())
        assertFalse(audio.hearsAudioModes)
        assertPrivate()
    }
    @Test
    fun theMicrophoneIsStillClosedWhileTheEarIsMadeAndNotNeededWhenHeStopsMeanwhile() {
        var made = 0
        audio.onLocalOpening = {
            made++
            assertTrue(sessions.isEmpty())
            audio.setCaptureMode(CaptureMode.OFF)
            true
        }
        switch(CaptureMode.LOCAL)
        pass(9)
        assertEquals(1, made)
        assertTrue(sessions.isEmpty())
        assertEquals(0, failures.get())
        audio.onLocalOpening = { true }
        switch(CaptureMode.LOCAL)
        assertEquals(1, sessions.size)
    }

    @Test
    fun aCallThatComesWhileTheEarIsMadeGetsTheMicrophone() {
        audio.onLocalOpening = { true.also { manager.mode = AudioManager.MODE_IN_CALL } }
        switch(CaptureMode.LOCAL)
        assertTrue(sessions.isEmpty())
        assertEquals(0, failures.get())
    }

    @Test
    fun withoutAnEarTheMicrophoneStaysClosedAndThatIsToldOnce() {
        audio.onLocalOpening = { false }
        switch(CaptureMode.LOCAL)
        pass(9)
        assertTrue(sessions.isEmpty())
        assertEquals(1, failures.get())
    }
}
