package io.github.yhzion.velody.voice

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothA2dp
import android.bluetooth.BluetoothHeadset
import android.bluetooth.BluetoothHearingAid
import android.bluetooth.BluetoothLeAudio
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioRecordingConfiguration
import android.media.AudioRouting
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.AudioEffect
import android.media.audiofx.NoiseSuppressor
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Process
import android.os.SystemClock
import android.util.Log
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import io.github.yhzion.velody.tasks.PhoneAudio
import io.github.yhzion.velody.tasks.PhoneListener
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeoutOrNull

/**
 * PCM jitter buffer: playback starts once 2 frames have arrived, and backlog beyond
 * maxBacklogSamples (1.2 s at 24 kHz) drops the oldest audio.
 */
class PcmJitterBuffer(
    private val maxBacklogSamples: Int = AudioMath.SAMPLE_RATE * 6 / 5,
    private val startFrames: Int = 2,
) {
    private val lock = ReentrantLock()
    private val dataAvailable = lock.newCondition()
    private val queue = ArrayDeque<ShortArray>()
    private var headOffset = 0 // samples of the queue's first frame that are already consumed or dropped
    private var queuedSamples = 0
    private var receivedFrames = 0
    private var started = false
    private var writesInFlight = 0

    fun offer(samples: ShortArray) {
        if (samples.isEmpty()) return
        lock.withLock {
            queue.addLast(samples.copyOf())
            queuedSamples += samples.size
            receivedFrames++
            if (!started && receivedFrames >= startFrames) started = true
            while (queuedSamples > maxBacklogSamples && queue.isNotEmpty()) {
                val left = queue.first().size - headOffset
                val excess = queuedSamples - maxBacklogSamples
                if (left <= excess) {
                    queue.removeFirst()
                    headOffset = 0
                    queuedSamples -= left
                } else {
                    headOffset += excess
                    queuedSamples -= excess
                }
            }
            dataAvailable.signalAll()
        }
    }

    fun poll(out: ShortArray, waitMs: Long = 10L): Int = lock.withLock {
        if (!started) {
            if (waitMs > 0) await(waitMs)
            if (!started) return 0
        }
        if (queue.isEmpty()) {
            started = false
            receivedFrames = 0
            if (waitMs > 0) await(waitMs)
            return 0
        }
        drain(out)
    }

    /**
     * Waits without a time limit until playback can start, and takes what fits into [out]. Returns 0, with nothing
     * consumed, once [active] is false or the thread is interrupted (it stays interrupted). [active] is asked under the
     * lock: whoever makes it false calls [wake] afterwards.
     */
    internal fun take(out: ShortArray, active: () -> Boolean): Int = lock.withLock {
        while (active()) {
            if (started) return drain(out)
            try {
                dataAvailable.await()
            } catch (_: InterruptedException) {
                Thread.currentThread().interrupt()
                return 0
            }
        }
        0
    }

    /** Moves the oldest samples into [out]; the caller holds the lock. */
    private fun drain(out: ShortArray): Int {
        var copied = 0
        while (copied < out.size && queue.isNotEmpty()) {
            val head = queue.first()
            val count = minOf(head.size - headOffset, out.size - copied)
            System.arraycopy(head, headOffset, out, copied, count)
            copied += count
            headOffset += count
            if (headOffset == head.size) {
                queue.removeFirst()
                headOffset = 0
            }
        }
        queuedSamples -= copied
        if (queuedSamples <= 0) {
            queuedSamples = 0
            started = false
            receivedFrames = 0
        }
        if (copied > 0) writesInFlight++
        return copied
    }

    fun clear() {
        lock.withLock {
            queue.clear()
            headOffset = 0
            queuedSamples = 0
            receivedFrames = 0
            started = false
            dataAvailable.signalAll()
        }
    }

    /** The single playback thread acknowledges a block after the track takes it, not at dequeue. */
    internal fun written() = lock.withLock { writesInFlight-- }

    /** End of private audio: play even one final frame that would otherwise wait for the next utterance. */
    internal fun drained(): Boolean = lock.withLock {
        if (!started && queuedSamples > 0) {
            started = true
            dataAvailable.signalAll()
        }
        queuedSamples == 0 && writesInFlight == 0
    }

    fun backlogSamples(): Int = lock.withLock { queuedSamples }

    fun isStarted(): Boolean = lock.withLock { started }

    fun wake() {
        lock.withLock { dataAvailable.signalAll() }
    }

    private fun await(ms: Long) {
        try {
            dataAvailable.await(ms, TimeUnit.MILLISECONDS)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        }
    }
}

/**
 * Makes one sound of the recorders that follow each other in a conversation: opening the next one takes half a second, a
 * Bluetooth microphone two, and he speaks from the touch on. The recorder that is heard stays it until the next really
 * delivers, and the next goes on at the very sample where the old one ends, by the clock both were read with.
 *
 * Blocks come in from the recorders' own threads; [hear] gets them one after the other. [taken] tells which recorder may go.
 */
internal class MicRelay<M : Any>(private val hear: (ShortArray, Int) -> Unit, private val taken: (old: M, by: M) -> Unit) {
    /** Where a recorder is on the clock. A read can return late but never early, so the earliest of the last few is right. */
    private class Line {
        private val zeros = LongArray(3)
        private var blocks = 0
        private var read = 0L

        /** The clock at the end of the block of [count] samples that was read at [now]. */
        fun end(count: Int, now: Long): Long {
            read += count
            zeros[blocks++ % zeros.size] = now - read
            var zero = zeros[0]
            for (i in 1 until minOf(blocks, zeros.size)) zero = minOf(zero, zeros[i])
            return zero + read
        }
    }

    /** The recorder that is heard. */
    @Volatile
    var heard: M? = null
        private set

    /** The one that is to follow it. */
    @Volatile
    var coming: M? = null
        private set

    private var heardLine = Line()
    private var heardTo = 0L // the clock at the last sample that was heard
    private var late = 0L // samples of the heard recorder that the one before it has already delivered

    private var comingLine = Line()
    private val held = ArrayDeque<ShortArray>() // what [coming] delivered lately
    private var heldSamples = 0
    private var heldTo = 0L
    private var waited = 0L
    private var otherPlace = false
    private var pause = EnergyGate(hangTimeMs = PAUSE_MS)

    /**
     * [mic] is heard at once if none is, otherwise as soon as it delivers. [otherPlace]: it does not hear what the present
     * one hears at the same moment (a Bluetooth link is a tenth of a second behind), so it takes over while he pauses, where
     * nothing can be said twice or be missing.
     */
    @Synchronized
    fun begin(mic: M, otherPlace: Boolean = false) {
        if (heard == null) {
            heard = mic
            heardLine = Line()
            late = 0
            return
        }
        forgetComing()
        coming = mic
        this.otherPlace = otherPlace
        pause = EnergyGate(hangTimeMs = PAUSE_MS)
    }

    /** Snapshot before each blocking read. Only the voice lock's owner changes the epoch; odd while reading aloud. */
    @Volatile
    var captureEpoch = 0L
        private set

    var reading: Boolean
        get() = (captureEpoch and 1L) != 0L
        set(value) {
            if (value != reading) captureEpoch++
        }

    /** [mic] recorded [count] samples, read when the clock (in samples) said [now]. [delivers]: they are sound of the
     * microphone it was opened for, not of another one or of a link that is still being made. */
    @Synchronized
    fun push(mic: M, samples: ShortArray, count: Int, now: Long, readEpoch: Long, delivers: Boolean = true) {
        // A read can stall across an entire answer. Keep both clocks moving, but never hold private PCM past drain.
        if ((readEpoch and 1L) != 0L || readEpoch != captureEpoch) samples.fill(0, 0, count)
        if (mic === heard) {
            heardTo = heardLine.end(count, now)
            pass(samples, count)
            if (coming == null) return
            if (otherPlace) pause.process(samples, 0, count)
            change()
        } else if (mic === coming) {
            if (!delivers) {
                clearHeld()
                return
            }
            held.addLast(samples.copyOf(count))
            heldSamples += count
            heldTo = comingLine.end(count, now)
            waited += count
            while (heldSamples - held.first().size >= HOLD) heldSamples -= held.removeFirst().size
            change()
        }
    }

    /** [mic] is closed or broken; if it was heard, the one that was to follow takes its place with all it has. */
    @Synchronized
    fun end(mic: M) {
        if (mic === coming) forgetComing()
        if (mic !== heard) return
        heard = null
        if (coming != null) follow(mic, 0)
    }

    private fun change() {
        if (waited < SETTLE) return
        val from = heldTo - heldSamples
        if (from > heardTo) {
            // Nothing may be missing between the two: wait for the present one, unless it has stopped delivering.
            if (heldSamples < HOLD) return
        } else if (otherPlace && pause.isOpen && waited < PATIENCE) {
            return
        }
        follow(heard ?: return, maxOf(heardTo - from, 0L))
    }

    /** [coming] is heard from now on, without its first [known] samples. */
    private fun follow(old: M, known: Long) {
        val next = coming ?: return
        heard = next
        heardLine = comingLine
        heardTo = maxOf(heldTo, heardTo)
        late = known
        val delivered = held.toList()
        forgetComing()
        for (block in delivered) pass(block, block.size)
        taken(old, next)
    }

    private fun pass(samples: ShortArray, count: Int) {
        if (late == 0L) return hear(samples, count)
        val skipped = minOf(late, count.toLong()).toInt()
        late -= skipped
        if (skipped < count) hear(samples.copyOfRange(skipped, count), count - skipped)
    }

    private fun forgetComing() {
        coming = null
        clearHeld()
    }

    private fun clearHeld() {
        held.clear()
        heldSamples = 0
        waited = 0
        comingLine = Line()
    }

    companion object {
        /** So much sound of the next recorder shows that it delivers, and where it is on the clock. */
        const val SETTLE = AudioMath.SAMPLE_RATE * 3 / 10

        /** So much of it is kept; a present recorder that is further behind has stopped. */
        const val HOLD = AudioMath.SAMPLE_RATE

        /** Longer than a Bluetooth link is behind. */
        const val PAUSE_MS = 300

        /** In a noise that never lets a pause be found the next one takes over all the same: the phone may be in his pocket. */
        const val PATIENCE = AudioMath.SAMPLE_RATE * 10
    }
}

/**
 * Full-duplex voice audio: 24 kHz mono PCM16 capture with platform AEC/NS/AGC and a
 * voice-communication AudioTrack fed from [PcmJitterBuffer]. Each recorder and playback run on
 * their own threads; everything that opens, routes and closes the audio runs on [thread], so no caller waits for it.
 */
internal class DuplexAudio(private val context: Context, private val thread: AudioThread) : PhoneAudio {
    interface Listener {
        /** An audio session began or ended, or its sound moved: what is really in use now. */
        fun onAudioInUse(now: AudioInUse) {}

        /** She is heard from now on, or no longer is. Called on any of the audio threads. */
        fun onHeardNow(heard: Boolean) {}

        fun onCapture(samples: ShortArray)
        fun onLevels(micLevel: Float, micWave: FloatArray, voiceLevel: Float, voiceWave: FloatArray)
    }

    private val appContext = context.applicationContext
    private val audioManager = appContext.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val jitter = PcmJitterBuffer()
    private val reading get() = microphones.reading
    private var readingBlocked = false // under voice, until this answer has drained
    private var draining = false
    @Volatile private var capturable = false
    private val micSmoother = AudioMath.LevelSmoother()
    init {
        debugTarget = this
    }
    private val voiceSmoother = AudioMath.LevelSmoother()
    private val micWaveform = AudioMath.WaveformHistory()
    private val voiceWaveform = AudioMath.WaveformHistory()

    @Volatile
    var listener: Listener? = null

    /** The mode [thread] is in, or on its way to. */
    @Volatile
    private var captureMode = CaptureMode.OFF

    /** The mode that was asked for last; [thread] follows. */
    private val wanted = AtomicReference(CaptureMode.OFF)

    @Volatile
    private var sessionActive = false

    /** An open recorder with its effects and the thread that reads it. [call]: one of the call audio mode, with its echo
     * canceller. [device]: the type of microphone it was opened for. */
    private class Microphone(val record: AudioRecord, val call: Boolean, val device: Int) {
        var canceller: AcousticEchoCanceler? = null
        var suppressor: NoiseSuppressor? = null
        var reader: Thread? = null

        @Volatile
        var closed = false
    }

    private val microphones = MicRelay<Microphone>(::hear) { old, by -> thread.handler.post { takenOver(old, by) } }

    @Volatile
    private var audioTrack: AudioTrack? = null

    /** A look at where she plays and what follows from it are one step, for the playback thread and for [ears]. */
    private val voice = Any()

    @Volatile
    private var voiceMode = VoiceMode.ALWAYS

    /** Whether she is heard now, by [sheIsHeard]. */
    @Volatile
    var heardNow = true
        private set

    /** The gain [audioTrack] has taken; NaN before it has taken one. */
    private var trackGain = Float.NaN

    /** Until then Android is not believed about where she plays: it tells that a headset goes before the sound has moved. */
    private var doubtUntil = 0L

    /** The routed device that was asked about last, so that its class is not asked again for every block. */
    private var routedTo: SoundDevice? = null

    /** Where a headset's going is heard of at once: [thread] may be half a second into opening a stream. */
    internal val ears = Handler(HandlerThread("velody-headset").apply { start() }.looper)

    /** A song or a video that the phone itself plays. */
    private var ownSound = false

    /** Asked on the screen's own thread: nothing here calls the audio system. */
    fun setVoiceMode(mode: VoiceMode) {
        val before: VoiceMode
        synchronized(voice) {
            before = voiceMode
            if (mode == before) return
            voiceMode = mode
            report(sheIsHeard(mode, elsewhere, null))
        }
        // What is queued may be on its way to the phone's own speaker.
        if (mode == VoiceMode.HEADSET) ears.post {
            synchronized(voice) { if (voiceMode == VoiceMode.HEADSET) hush() }
            judgeIdle()
        }
        thread.run {
            synchronized(voice) { setGain(gainFor(heardNow)) }
            audioTrack?.let(::bound)
            // Without a headset the two kinds of mode take different devices of the phone (see [quietDevice]).
            if (mode == VoiceMode.HEADSET || before == VoiceMode.HEADSET) routeAnew()
        }
    }

    fun setOwnSound(on: Boolean) = thread.run {
        if (on == ownSound) return@run
        ownSound = on
        if (voiceMode == VoiceMode.HEADSET) routeAnew()
    }

    private fun routeAnew() {
        if (call.on) call.outputChanged() else decideRoute()
    }

    /** Under [voice]. [output]: the device [audioTrack] plays on, as far as that is known. */
    private fun judge(output: SoundDevice?): Boolean {
        val now = sheIsHeard(voiceMode, elsewhere, output)
        if (!now && heardNow && voiceMode == VoiceMode.HEADSET) hush()
        setGain(gainFor(now))
        report(now)
        return now
    }

    /** Under [voice]. */
    private fun report(now: Boolean) {
        if (now == heardNow) return
        if (!now) decision?.invalidate()
        heardNow = now
        if (!now) blockReading()
        Log.i(TAG, "her voice is ${if (now) "heard" else "not heard"} ($voiceMode)")
        listener?.onHeardNow(now)
        thread.handler.post { if (sessionActive) tellAudioInUse() }
    }

    /** What is queued of hers is dropped. What the mixer has taken already plays out: that cannot be called back. Under [voice]. */
    private fun hush() {
        setGain(0f)
        try {
            audioTrack?.run {
                pause()
                flush()
            }
        } catch (_: IllegalStateException) {
        }
    }

    private fun gainFor(heard: Boolean) = if (heard && !readingBlocked && !debugMute) 1f else 0f

    /** Under [voice]. A gain is remembered only once the track has taken it, so a call that failed is made again. */
    private fun setGain(gain: Float) {
        if (gain == trackGain) return
        try {
            if (audioTrack?.setVolume(gain) == AudioTrack.SUCCESS) trackGain = gain
        } catch (_: IllegalStateException) {
        }
    }

    /** Under [voice]. Whether what is written to [track] now is heard. */
    private fun look(track: AudioTrack): Boolean =
        judge(if (voiceMode != VoiceMode.HEADSET || SystemClock.elapsedRealtime() < doubtUntil) null else playsOn(track))

    /** The device [track] plays on; null also without the permission to ask what it is: then it counts as no headset. */
    private fun playsOn(track: AudioTrack): SoundDevice? {
        val info = track.routedDevice ?: return null
        if (!mayAskBluetooth()) return null
        return routedTo?.takeIf { it.info?.id == info.id && it.type == info.type && it.info.address == info.address }
            ?: soundDevice(info).also { routedTo = it }
    }

    private fun mayAskBluetooth() = Build.VERSION.SDK_INT < 31 ||
        ContextCompat.checkSelfPermission(appContext, Manifest.permission.BLUETOOTH_CONNECT) == PackageManager.PERMISSION_GRANTED

    fun lookForHeadset() {
        ears.post(::judgeIdle)
    }

    /**
     * With no track to say where she plays, a connected headset decides what the screen shows. No sound follows from it:
     * a track starts silent and is looked at before every write. On [ears].
     */
    private fun judgeIdle() {
        synchronized(voice) {
            if (voiceMode != VoiceMode.HEADSET || audioTrack != null || SystemClock.elapsedRealtime() < doubtUntil) return
            val connected = if (mayAskBluetooth()) outputDevices().filter { it.type in BLUETOOTH_OUTPUTS } else emptyList()
            judge(connected.map(::soundDevice).firstOrNull { sheIsHeard(VoiceMode.HEADSET, elsewhere, it) })
        }
    }

    /** The headset may be going: gain, pause and flush come here and now, not behind [thread]'s queue. */
    private fun headsetGoes(sign: String) {
        synchronized(voice) {
            decision?.invalidate()
            if (voiceMode != VoiceMode.HEADSET) return
            doubtUntil = SystemClock.elapsedRealtime() + DOUBT_MS
            Log.i(TAG, "headset going: $sign")
            hush()
            judge(null)
        }
        ears.postDelayed(::judgeIdle, DOUBT_MS) // it may have been another one that went
    }

    private val headsets = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>) {
            val back = addedDevices.any {
                it.isSink && it.type in BLUETOOTH_OUTPUTS && sheIsHeard(VoiceMode.HEADSET, false, soundDevice(it))
            }
            if (!back) return
            synchronized(voice) { doubtUntil = 0 }
            judgeIdle()
        }

        override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>) {
            if (removedDevices.any { it.isSink && it.type in BLUETOOTH_OUTPUTS }) headsetGoes("device removed")
        }
    }

    private val moved = AudioRouting.OnRoutingChangedListener { of ->
        synchronized(voice) {
            if (of === audioTrack) decision?.invalidate()
            val track = audioTrack
            if (voiceMode == VoiceMode.HEADSET && track != null && of === track) {
                look(track)
                bound(track) // another output may have enlarged the buffer
            }
        }
    }

    private val news = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val state = intent.getIntExtra(BluetoothProfile.EXTRA_STATE, -1)
            val going = when (intent.action) {
                AudioManager.ACTION_AUDIO_BECOMING_NOISY -> true
                // The sound link also ends when Velody leaves the call audio mode itself.
                BluetoothHeadset.ACTION_AUDIO_STATE_CHANGED -> callModeSet && state == BluetoothHeadset.STATE_AUDIO_DISCONNECTED &&
                        intent.getIntExtra(BluetoothProfile.EXTRA_PREVIOUS_STATE, -1) == BluetoothHeadset.STATE_AUDIO_CONNECTED
                else -> state == BluetoothProfile.STATE_DISCONNECTING || state == BluetoothProfile.STATE_DISCONNECTED
            }
            if (going) headsetGoes(intent.action.orEmpty().substringAfterLast('.'))
        }
    }

    /** With a headset only, little is queued: what is queued when it goes is played somewhere else. */
    private fun bound(track: AudioTrack) {
        try {
            val frames = if (voiceMode == VoiceMode.HEADSET) HEADSET_QUEUE_FRAMES else track.bufferCapacityInFrames
            if (track.bufferSizeInFrames != frames) Log.d(TAG, "voice buffer ${track.setBufferSizeInFrames(frames)} frames")
        } catch (_: IllegalStateException) {
        }
    }

    val audibleVoiceLevel: Float get() = if (heardNow) voiceLevel else 0f

    @Volatile
    var micLevel: Float = 0f
        private set

    @Volatile
    var voiceLevel: Float = 0f
        private set

    /** Whether the phone is connected to a car (#349), so that a way is gone by car. Kept up to date here, so that nobody else asks. */
    @Volatile
    var inACar = false
        private set

    /** Told on the audio thread when [inACar] changes. */
    @Volatile
    var onCar: (() -> Unit)? = null

    /** Only an output that comes or goes moves the sound; a microphone changes nothing. */
    private val outputs = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>) = changed(addedDevices)

        override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>) = changed(removedDevices)

        private fun changed(devices: Array<out AudioDeviceInfo>) {
            if (devices.none { it.isSink }) return
            decision?.invalidate()
            if (call.on) call.outputChanged() else decideRoute() // the next `hello` or `set_mode` tells of it
            val car = connectedToCar(outputDevices().map(::soundDevice))
            if (car != inACar) {
                inACar = car
                onCar?.invoke()
            }
        }
    }
    private val call: CallMode = CallMode(object : CallMode.Port {
        override fun enter() {
            phoneCall = false
            route = decideRoute()
            if (route?.route?.call == true) {
                audioManager.mode = AudioManager.MODE_IN_COMMUNICATION
                callModeSet = true
                Log.d(TAG, "call audio mode on")
            } else {
                restoreAudio() // nothing to undo, unless a phone call came between two routes
            }
            listenModes()
            routeAudio()
            routeChanging = false
        }

        override fun reroute() {
            val next = decideRoute()
            if (fits(next.route)) {
                route = next
                routeAudio()
                routeChanging = false
                // The headset went while its microphone was still awaited: the phone's own one is it now.
                if (microphones.coming != null) listenWith(call = true, microphoneOf(route?.device?.type))
            } else {
                // Its audio objects are built for the other kind. Devices come and go in several steps: act on the last.
                changingRoute()
                thread.handler.removeCallbacks(rebuild)
                thread.handler.postDelayed(rebuild, SETTLE_MS)
            }
        }

        override fun leave() {
            thread.handler.removeCallbacks(rebuild)
            stopListeningModes()
            phoneCall = false
            restoreAudio()
            route = null
        }

        override fun suspend() {
            // The call's routing decides now. The mode listener stays: it is what hears the call end. So does the
            // memory of the route we asked for: it is given back when the conversation is over, call or no call.
            changingRoute()
            thread.handler.removeCallbacks(rebuild)
            Log.d(TAG, "audio route given up: a phone call has the audio")
        }
    })

    /** How the open conversation hears and speaks; null while none is open. */
    @Volatile
    private var route: RouteChoice? = null
    @Volatile
    private var callModeSet = false

    @Volatile private var routeChanging = false
    private val allowCapture get() = elsewhere && !reading

    private fun changingRoute() = synchronized(voice) {
        routeChanging = true
        blockReading()
    }

    /** Whether the session that is running can go on with [next]: both kinds of call audio share their audio objects. */
    private fun fits(next: AudioRoute): Boolean = route?.route.let {
        (it == next || it?.call == true && next.call) && capturable == allowCapture
    }

    private val rebuild = Runnable { rebuildForRoute() }

    /** The conversation goes on with audio objects of the other kind; what she has not said yet is kept. */
    private fun rebuildForRoute() {
        if (!sessionActive || !call.on) return
        if (fits(decideRoute().route)) {
            routeChanging = false
            return
        }
        stopSession(tell = false, keepVoice = true, keepMicrophone = true)
        startSession()
    }

    private fun soundDevice(info: AudioDeviceInfo): SoundDevice {
        val bluetooth = info.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO || info.type in BLUETOOTH_MUSIC_TYPES
        return SoundDevice(info.type, if (bluetooth) bluetoothClass(info.address) else null, info)
    }

    /** What the device at [address] says it is; null without the permission or when it is not known. */
    @SuppressLint("MissingPermission")
    private fun bluetoothClass(address: String): Int? = try {
        val adapter = (appContext.getSystemService(Context.BLUETOOTH_SERVICE) as? BluetoothManager)?.adapter
        adapter?.getRemoteDevice(address)?.bluetoothClass?.deviceClass
    } catch (e: SecurityException) {
        null
    } catch (e: IllegalArgumentException) { // Android hides the address from an app without the permission
        null
    }

    private fun outputDevices(): List<AudioDeviceInfo> = audioManager.getDevices(AudioManager.GET_DEVICES_OUTPUTS).toList()

    /** The Bluetooth output music plays on, if it plays on one. */
    private fun bluetoothMusic(): AudioDeviceInfo? {
        val listed = outputDevices().firstOrNull { it.type in BLUETOOTH_MUSIC_TYPES } ?: return null
        // Our own call audio mode takes the music along, so then the answer would be about us, not about him.
        if (Build.VERSION.SDK_INT < 33 || callModeSet) return listed
        val used = audioManager.getAudioDevicesForAttributes(MUSIC_ATTRIBUTES)
        return if (used.isEmpty()) listed else used.firstOrNull { it.type in BLUETOOTH_MUSIC_TYPES }
    }

    private fun decideRoute(): RouteChoice {
        val calls = if (Build.VERSION.SDK_INT >= 31) audioManager.availableCommunicationDevices else outputDevices()
        val music = bluetoothMusic()?.let(::soundDevice)
        var choice = chooseRoute(calls.map(::soundDevice), music, elsewhere)
        if (inHand && choice.route == AudioRoute.HEADSET) {
            // The phone is nearer to his mouth than to his pocket, and its microphone is open already; the headset's comes
            // two seconds later and takes the music's sound down to a call's. What he wears is only listened to.
            chooseRoute(emptyList(), music).takeIf { it.route == AudioRoute.HEADPHONES }?.let { choice = it }
        }
        if (choice.route == AudioRoute.PHONE) quietDevice(calls)?.let { choice = choice.copy(device = soundDevice(it)) }
        nextRoute = choice.route
        return choice
    }
    /**
     * With a headset only and none there, the earpiece: a sound of hers that slipped through is near nobody else. Not
     * while the phone plays a song or a video, which would go there too.
     */
    private fun quietDevice(devices: List<AudioDeviceInfo>): AudioDeviceInfo? =
        if (voiceMode != VoiceMode.HEADSET || ownSound) null else devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE }

    /** A computer in the room takes all sound of the phone and plays it. */
    @Volatile
    private var elsewhere = false
    @Volatile private var elsewhereRequested = false
    @Volatile var castDelayMs: Long? = null

    /** The conversation that is open goes on, with the microphone and the voice that suit the place where she is heard. */
    fun soundElsewhere(on: Boolean) {
        synchronized(voice) {
            // The audio thread can be busy opening a stream. Close the gate now, not after that work.
            elsewhereRequested = on
            if (on) blockReading()
        }
        thread.run {
            if (elsewhere == on) return@run
            synchronized(voice) {
                if (sessionActive) routeChanging = true
                if (on && reading) {
                    blockReading()
                    if (trackGain > 0f) hush() // do not move a still-audible queue if this thread beat ears
                }
                elsewhere = on
            }
            routeAnew()
            synchronized(voice) { audioTrack?.let(::look) }
            lookForHeadset()
        }
    }

    /** He opened this conversation with a touch for one request and has the phone in his hand. */
    private var inHand = false

    /** The route a conversation would take, as far as is known, for those who must not wait for the audio system. */
    @Volatile
    private var nextRoute: AudioRoute? = null

    @Volatile
    private var cancellerAvailable = false

    private val routing = AudioRouting.OnRoutingChangedListener { of ->
        if (of === microphones.heard?.record || of === audioTrack) tellAudioInUse()
    }
    private var toldAudio: AudioInUse? = null

    /** Names the microphone and the output in use, in the log and to the gateway: the real ones once the system says them. */
    private fun tellAudioInUse(always: Boolean = false) {
        val planned = route?.device?.type
        val heard = microphones.heard
        val mic = heard?.record?.routedDevice?.type ?: heard?.device ?: microphoneOf(planned)
        val output = audioTrack?.routedDevice?.type ?: planned ?: bluetoothMusic()?.type ?: AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
        // While she is not heard nothing of hers can come back, neither through the phone nor in a car.
        val now = AudioInUse(cancelsEcho || sessionActive && !heardNow, deviceName(mic), deviceName(output), sessionActive && heardNow && route?.inCar == true)
        if (now == toldAudio && !always) return
        toldAudio = now
        Log.i(TAG, "audio in use: microphone ${now.mic}, sound ${now.output}, route ${route?.route}${if (now.inCar) " in a car" else ""}, echo cancelled ${now.cancelsEcho}")
        listener?.onAudioInUse(now)
    }

    /** A phone call takes the audio mode from Velody: while it lasts nothing is routed and nothing is put back; when the
     * phone is idle again a conversation that is still open gets the call audio mode back, and one that ended meanwhile
     * has what it left cleared. */
    private var phoneCall = false

    internal fun onAudioModeChanged(mode: Int) = thread.run {
        val ours = mode == AudioManager.MODE_IN_COMMUNICATION || mode == AudioManager.MODE_NORMAL
        when {
            call.on && !ours -> {
                decision?.invalidate()
                phoneCall = true
                call.suspend()
            }
            phoneCall && ours -> {
                // The call is over: the system returns either to our own mode request or to a normal phone.
                phoneCall = false
                if (sessionActive && captureMode != CaptureMode.OFF) {
                    val before = route?.route?.call
                    call.enter()
                    if (before != route?.route?.call || capturable != allowCapture) { // the route or broadcast changed during the call
                        stopSession(tell = false, keepVoice = true, keepMicrophone = true)
                        startSession()
                    }
                } else {
                    restoreAudio()
                }
            }
        }
    }

    private val modes = AudioManager.OnModeChangedListener { mode -> onAudioModeChanged(mode) }
    private var modesHeard = false  // the listener stays registered through a phone call: it is what hears the call end

    private fun listenModes() {
        if (Build.VERSION.SDK_INT < 31 || modesHeard) return // the mode listener exists since Android 12
        audioManager.addOnModeChangedListener(thread.executor, modes)
        modesHeard = true
    }

    private fun stopListeningModes() {
        if (Build.VERSION.SDK_INT < 31 || !modesHeard) return
        audioManager.removeOnModeChangedListener(modes)
        modesHeard = false
    }

    @Volatile
    private var playbackThread: Thread? = null
    private var communicationDeviceSet = false

    /** What the running conversation sends, and when her voice sounds in the room; null outside one. */
    @Volatile
    private var uplink: Uplink? = null

    @Volatile
    private var herVoice: HerVoice? = null

    /** How loud music plays: 0 when none does, 1 at full volume. */
    @Volatile
    var musicLoudness: () -> Float = { 0f }

    /** The boss is speaking over music, or was a moment ago. */
    val heSpeaks: Boolean get() = uplink?.speaking == true

    /** Another app (a voice keyboard such as Typeless) has the microphone; see [recordingWatch]. */
    @Volatile
    private var micHandedOver = false
    private var watching = false

    @Volatile
    private var silenceThread: Thread? = null
    private val ownSessions = ArrayDeque<Int>()
    private val takeMicBack = Runnable { resumeAfterHandover() }

    /**
     * Velody hands the microphone over when another app starts recording: it releases its capture and the call audio
     * mode, and takes the microphone back [HANDOVER_GRACE_MS] after the other app is done. A voice keyboard that
     * refused to start in the call audio mode works on the next tap within that time. Wake-word listeners record all
     * the time and are ignored. On the speaker this can only begin once the other app records at all (#90 keeps
     * the call audio mode for the whole conversation).
     */
    private val recordingWatch = object : AudioManager.AudioRecordingCallback() {
        override fun onRecordingConfigChanged(configs: MutableList<AudioRecordingConfiguration>) {
            onRecordings(configs)
        }
    }

    private fun otherRecorder(configs: List<AudioRecordingConfiguration>): AudioRecordingConfiguration? =
        synchronized(ownSessions) {
            configs.firstOrNull {
                it.clientAudioSessionId !in ownSessions && it.clientAudioSource != HOTWORD_SOURCE && !it.isClientSilenced
            }
        }

    private fun onRecordings(configs: List<AudioRecordingConfiguration>) {
        val other = otherRecorder(configs)
        if (other != null) {
            thread.handler.removeCallbacks(takeMicBack)
            if (micHandedOver || captureMode == CaptureMode.OFF) return
            micHandedOver = true
            decision?.invalidate()
            Log.i(TAG, "microphone handed to another app (source ${other.clientAudioSource}, mode $captureMode)")
            stopSession()
            startSilence()
        } else if (micHandedOver) {
            thread.handler.removeCallbacks(takeMicBack)
            thread.handler.postDelayed(takeMicBack, HANDOVER_GRACE_MS)
        }
    }

    private fun resumeAfterHandover() {
        if (!micHandedOver) return
        if (otherRecorder(audioManager.activeRecordingConfigurations) != null) return // its stop calls back
        micHandedOver = false
        stopSilence()
        Log.i(TAG, "microphone back (mode $captureMode)")
        if (captureMode != CaptureMode.OFF) startSession()
    }

    private fun watch() {
        if (watching) return
        watching = true
        audioManager.registerAudioRecordingCallback(recordingWatch, thread.handler)
    }

    private fun endHandover() {
        micHandedOver = false
        thread.handler.removeCallbacks(takeMicBack)
        stopSilence()
        if (!watching) return
        watching = false
        audioManager.unregisterAudioRecordingCallback(recordingWatch)
    }

    /**
     * While another app has the microphone during a conversation, the gateway gets silence: its
     * conversation clock advances one step per frame and would otherwise stop mid-sentence.
     */
    private fun startSilence() {
        if (silenceThread != null) return
        Thread({
            val chunker = AudioMath.Chunker()
            val block = ShortArray(AudioMath.SAMPLE_RATE / 10)
            while (micHandedOver && captureMode != CaptureMode.OFF && Thread.currentThread() === silenceThread) {
                val l = listener
                chunker.push(block, 0, block.size) { chunk -> if (decision == null) l?.onCapture(chunk) }
                try {
                    Thread.sleep(100)
                } catch (_: InterruptedException) {
                    break
                }
            }
        }, "velody-silence").also { silenceThread = it }.start()
    }

    private fun stopSilence() {
        val t = silenceThread ?: return
        silenceThread = null
        t.interrupt()
    }

    /**
     * OFF releases the microphone. FULL (he is heard) and MUTED (he is not) are one session: the voice-communication one
     * with echo cancellation and Velody's voice track, except with a Bluetooth loudspeaker (see [AudioRoute]), where the
     * phone's audio mode stays alone. MUTED sends silence in the place of what is recorded: the gateway's conversation
     * clock runs on the sound that comes in, and she could not finish her answer without it.
     *
     * [inHand]: he touched the phone for one request and holds it, so it listens itself even when he wears a headset.
     *
     * Returns at once. What is recorded from now on is already heard as [mode] asks, whatever the audio system still has
     * to open for it. An opening that is no longer wanted when its turn comes is left out; a closing never is, because
     * the gateway is told of it.
     */
    fun setCaptureMode(mode: CaptureMode, inHand: Boolean = false) {
        if (wanted.getAndSet(mode) != mode) askedAt = System.nanoTime()
        thread.run { if (mode == CaptureMode.OFF || mode == wanted.get()) switchTo(mode, inHand) }
    }

    private fun switchTo(mode: CaptureMode, inHand: Boolean) {
        val previous = captureMode
        captureMode = mode
        when {
            mode == CaptureMode.OFF -> {
                this.inHand = false
                if (previous == CaptureMode.OFF) return
                endHandover()
                stopSession()
            }
            // Another app has the microphone: the session starts when Velody takes it back.
            sessionActive || micHandedOver -> if (this.inHand && !inHand) {
                // One request became a conversation: the phone may go into his pocket now. The other way round nothing is
                // gained by a change, the headset's microphone is open.
                this.inHand = false
                call.outputChanged()
            }
            else -> {
                this.inHand = inHand
                startSession()
            }
        }
        if (mode != previous) Log.d(TAG, "capture mode $previous -> $mode (active=$sessionActive, handed over=$micHandedOver)")
    }

    fun micWave(): FloatArray = micWaveform.snapshot()
    fun voiceWave(): FloatArray = voiceWaveform.snapshot()

    /** Only an explicit broadcast gets a capturable track. A previous cast may still be changing routes. */
    val privateRoute get() = heardNow && !elsewhereRequested && !elsewhere && !capturable && !routeChanging

    /** The entire private exchange, including any recorder tail, bypasses the public
     * chunker and uplink. No audio callback takes the task controller's monitor. */
    private class DecisionAudio(val output: Int) {
        val quiet = CompletableDeferred<Boolean>()
        var quietSamples = 0
        @Volatile var valid = true
        @Volatile var probe: Microphone? = null
        @Volatile var listener: PhoneListener? = null
        @Volatile var awaitingRelease = false

        fun invalidate() {
            valid = false
            quiet.complete(false)
        }
    }

    @Volatile private var decision: DecisionAudio? = null

    private fun privateOutput(): Int? {
        if (!privateRoute || reading || !sessionActive || micHandedOver || debugCapture != null || debugMute ||
            microphones.coming != null || !inCallMode || !hasMicPermission()) return null
        val output = audioTrack?.routedDevice ?: return null
        return when (output.type) {
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_WIRED_HEADSET,
            AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> output.id
            else -> output.id.takeIf { mayAskBluetooth() && sheIsHeard(VoiceMode.HEADSET, false, soundDevice(output)) }
        }
    }

    val decisionEligible: Boolean get() {
        val gate = decision
        return gate == null || gate.valid && gate.output == privateOutput()
    }

    override fun protect(): Boolean {
        val output = privateOutput() ?: return false
        if (decision != null || !jitter.drained() || voiceLevel > 0f) return false
        decision = DecisionAudio(output)
        return true
    }

    /** Reopen rather than merely zeroing one block: the hardware can buffer several
     * reads and a second recorder can have a held tail. Only new samples prove quiet. */
    private fun freshRecorder(): Microphone? {
        val old = microphones.heard ?: return null
        microphones.coming?.let(::close)
        close(old)
        chunker = AudioMath.Chunker()
        uplink?.restart()
        if (!sessionActive || !hasMicPermission() || !openMicrophone(old.call, old.device)) return null
        return microphones.heard
    }

    override suspend fun clearEcho(): Boolean {
        val gate = decision ?: return false
        thread.run {
            if (gate !== decision || !gate.valid) return@run
            gate.probe = freshRecorder()
            if (gate.probe == null) gate.invalidate()
        }
        return withTimeoutOrNull(3_000) { gate.quiet.await() } == true && gate === decision && decisionEligible
    }

    override fun listen(listener: PhoneListener): Boolean {
        val gate = decision ?: return false
        if (!gate.quiet.isCompleted || gate.probe !== microphones.heard || !decisionEligible) return false
        // A hold that began while the proposal was sounding is never the reply.
        // Continuous mode instead requires a fresh directed wake from the verifier.
        gate.awaitingRelease = inHand && wanted.get() == CaptureMode.FULL
        gate.listener = listener
        return true
    }

    override fun release() {
        val gate = decision ?: return
        gate.invalidate()
        gate.listener = null
        thread.run {
            if (gate !== decision) return@run
            if (sessionActive && freshRecorder() == null) stopSession()
            decision = null
        }
    }

    fun beginReading() {
        synchronized(voice) {
            microphones.reading = true
            if (!privateRoute) blockReading()
        }
    }

    /** A private lookup lost its owner while the answer was still playing. */
    internal fun interruptReading() = synchronized(voice) { blockReading() }

    /** Under [voice]. Losing the route retires the whole answer, including partial writes and the jitter backlog.
     * The caller may be on the screen thread: let [ears] discard what the track has already queued. */
    private fun blockReading() {
        if (!reading || readingBlocked) return
        readingBlocked = true
        val track = audioTrack ?: return
        ears.post { synchronized(voice) { if (readingBlocked && audioTrack === track) hush() } }
    }

    /** The server has stopped sending, not necessarily the speaker. Hold the microphone, debug tap and
     * cast gate through the last write and the track and mixer tail. Discard a stalled session instead
     * of ever releasing an unplayed private block into another route. Never wait on the UI thread. */
    suspend fun drainReading() {
        synchronized(voice) { draining = true }
        val drained = withTimeoutOrNull(4_000) {
            while (!jitter.drained()) delay(20)
            true
        }
        if (drained == null) {
            val stopped = CompletableDeferred<Unit>()
            thread.run {
                jitter.clear()
                if (sessionActive) {
                    val restart = wanted.get() != CaptureMode.OFF
                    stopSession(tell = false, keepMicrophone = restart)
                    if (restart) startSession()
                }
                stopped.complete(Unit)
            }
            stopped.await()
        }
        val frames = audioTrack?.let { runCatching { it.bufferCapacityInFrames }.getOrNull() } ?: 0
        delay(frames * 1000L / AudioMath.SAMPLE_RATE + HerVoice.TAIL_MS)
        synchronized(voice) {
            readingBlocked = false
            draining = false
            microphones.reading = false
        }
        // A broadcast may have opened a noncapturable media track during the answer.
        thread.run { if (allowCapture && !capturable) rebuildForRoute() }
    }

    fun enqueuePlayback(pcm16le: ByteArray) {
        decision?.let { it.invalidate(); return }
        if (debugDropGatewayPlayback) return // echo test: the injected recording is the only playback
        feedPlayback(pcm16le)
    }

    private fun feedPlayback(pcm16le: ByteArray) {
        // Accept voice while the conversation's session is still opening.
        if (wanted.get() == CaptureMode.OFF) return
        if (micHandedOver) return // nothing plays while another app records
        if (pcm16le.size < 2) return
        if (reading) {
            // A lone late frame must not wait for the first public frame to start it.
            synchronized(voice) { if (reading && !draining) jitter.offer(AudioMath.bytesToShorts(pcm16le)) }
        } else {
            jitter.offer(AudioMath.bytesToShorts(pcm16le))
        }
    }

    /** Whether the conversation ([mode]) keeps Velody's own voice out of the microphone: with the call audio mode's
     * echo canceller, fed by the voice track, or because she is heard in headphones only. A Bluetooth loudspeaker
     * has neither. The gateway is told this in `hello`; what the session really has follows once it is open. */
    fun echoReference(mode: CaptureMode): Boolean = mode != CaptureMode.OFF && (!heardNow || when (nextRoute) {
        null, AudioRoute.LOUDSPEAKER -> false
        AudioRoute.HEADPHONES -> true
        AudioRoute.HEADSET, AudioRoute.PHONE -> !debugNoAec && cancellerAvailable
    })

    /** What `hello` declares: the reference a conversation would have, whichever mode the phone is in now. The gateway
     * may open the conversation itself (a report), so the mode of this moment must not decide it. */
    val declaredEchoReference: Boolean get() = echoReference(CaptureMode.FULL)

    /** Whether the phone's audio mode is being watched for a call taking it and giving it back. */
    internal val hearsAudioModes: Boolean get() = modesHeard

    /** Whether the phone is in the call audio mode for Velody right now (not while a phone call has the audio). */
    internal val inCallMode: Boolean get() = call.on && route?.route?.call == true

    /** Whether the live session really keeps her voice out: its echo canceller was attached for it, or none is needed. */
    val cancelsEcho: Boolean
        get() = sessionActive && ((microphones.coming ?: microphones.heard)?.canceller != null || route?.route == AudioRoute.HEADPHONES)

    fun flushPlayback() {
        jitter.clear()
    }

    private fun hasMicPermission(): Boolean =
        ContextCompat.checkSelfPermission(appContext, Manifest.permission.RECORD_AUDIO) ==
                PackageManager.PERMISSION_GRANTED

    @SuppressLint("MissingPermission")
    private fun startSession() {
        if (sessionActive) return
        if (!hasMicPermission()) {
            Log.w(TAG, "RECORD_AUDIO not granted; audio session not started")
            return
        }
        try {
            // He speaks already: something listens before the call audio mode is set, which takes half a second.
            if (microphones.heard == null) openMicrophone(call = false, AudioDeviceInfo.TYPE_BUILTIN_MIC)
            // One call audio mode for the whole conversation (#90), set before the call's audio objects are built so
            // the voice-communication source and its echo canceller get the route from the first sample.
            if (!debugNeverCommunication) call.enter()
            // Without the call audio mode there is no canceller to feed: the microphone is taken unprocessed, and her
            // voice is music to the phone, so it comes out where the music plays and nothing is routed anew.
            val callAudio = route?.route?.call != false
            if (!listenWith(callAudio, if (callAudio) microphoneOf(route?.device?.type) else AudioDeviceInfo.TYPE_BUILTIN_MIC)) {
                call.leave()
                givenUp()
                Log.e(TAG, "no microphone")
                return
            }
            micSmoother.reset()
            voiceSmoother.reset()
            micWaveform.reset()
            voiceWaveform.reset()
            uplink = Uplink(open = route?.route == AudioRoute.LOUDSPEAKER)
            sessionActive = true
            tellAudioInUse(always = true)  // what this session's audio really has

            val minTrack = AudioTrack.getMinBufferSize(
                AudioMath.SAMPLE_RATE,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            capturable = allowCapture
            val track = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(if (callAudio) AudioAttributes.USAGE_VOICE_COMMUNICATION else AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .setAllowedCapturePolicy(if (capturable) AudioAttributes.ALLOW_CAPTURE_BY_ALL else AudioAttributes.ALLOW_CAPTURE_BY_NONE)
                        .build(),
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(AudioMath.SAMPLE_RATE)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build(),
                )
                .setBufferSizeInBytes(maxOf(minTrack, AudioMath.SAMPLE_RATE * 2 * TRACK_BUFFER_MS / 1000))
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build()
            herVoice = HerVoice(track.bufferSizeInFrames * 1000L / AudioMath.SAMPLE_RATE) {
                if (elsewhere) HerVoice.elsewhereTail(castDelayMs) else HerVoice.TAIL_MS
            }
            synchronized(voice) {
                audioTrack = track
                trackGain = Float.NaN // a new track has taken none yet
                // Where it plays is not known yet: with a headset only it starts silent.
                setGain(if (voiceMode == VoiceMode.HEADSET) 0f else gainFor(heardNow))
            }
            bound(track)
            track.addOnRoutingChangedListener(routing, thread.handler)
            track.addOnRoutingChangedListener(moved, ears)
            track.play()
            // The loop goes on only while it is the session's own thread: it is named before it starts.
            Thread({ audioThread("velody-playback") { playbackLoop() } }, "velody-playback").also { playbackThread = it }.start()
        } catch (e: Exception) {
            Log.e(TAG, "audio session start failed", e)
            givenUp()
            stopSession()
        }
    }

    /** The session cannot be opened: the next one who asks for it tries again. */
    private fun givenUp() {
        wanted.compareAndSet(captureMode, CaptureMode.OFF)
        captureMode = CaptureMode.OFF
    }

    /** Hears him with a recorder for [device], one of the call audio mode or not. The present one stays until it delivers. */
    private fun listenWith(call: Boolean, device: Int): Boolean {
        fun Microphone.fits() = this.call == call && (!call || this.device == device)
        val heard = microphones.heard
        val coming = microphones.coming
        if (coming != null) {
            if (coming.fits()) return true
            close(coming)
        }
        if (heard?.fits() == true) return true
        // Without the new one the present one goes on: a worse microphone is better than none.
        return openMicrophone(call, device) || microphones.heard != null
    }

    @SuppressLint("MissingPermission")
    private fun openMicrophone(call: Boolean, device: Int): Boolean {
        val minRec = AudioRecord.getMinBufferSize(
            AudioMath.SAMPLE_RATE,
            AudioFormat.CHANNEL_IN_MONO,
            AudioFormat.ENCODING_PCM_16BIT,
        )
        val recBufferBytes = maxOf(minRec, AudioMath.SAMPLE_RATE * 2 * 2 / 5)
        val record = try {
            // Not privacy sensitive: that would keep the microphone from every other app. Velody hands
            // it over to an app that starts recording instead (see recordingWatch).
            AudioRecord.Builder()
                .setAudioSource(if (call) MediaRecorder.AudioSource.VOICE_COMMUNICATION else MediaRecorder.AudioSource.VOICE_RECOGNITION)
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(AudioMath.SAMPLE_RATE)
                        .setChannelMask(AudioFormat.CHANNEL_IN_MONO)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .build(),
                )
                .setBufferSizeInBytes(recBufferBytes)
                .setPrivacySensitive(false)
                .build()
        } catch (e: Exception) {
            Log.e(TAG, "AudioRecord not built", e)
            return false
        }
        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            Log.e(TAG, "AudioRecord not initialized")
            return false
        }
        synchronized(ownSessions) {
            ownSessions.addLast(record.audioSessionId)
            while (ownSessions.size > 8) ownSessions.removeFirst()
        }
        watch()
        // The phone's own microphone stays it when the call audio mode turns to a headset: Android would move a running
        // recorder there with a hole in the middle of a word.
        if (!call) ownMicrophone()?.let { record.setPreferredDevice(it) }
        val mic = Microphone(record, call, device)
        if (call) attachEffects(mic)
        record.addOnRoutingChangedListener(routing, thread.handler)
        microphones.begin(mic, otherPlace = device != AudioDeviceInfo.TYPE_BUILTIN_MIC)
        Thread({ audioThread("velody-capture") { captureLoop(mic) } }, "velody-capture").also { mic.reader = it }.start()
        return true
    }

    /** The phone's microphone, unless one on a cable is there: that one is nearer to him and the system's own choice. */
    private fun ownMicrophone(): AudioDeviceInfo? {
        val inputs = audioManager.getDevices(AudioManager.GET_DEVICES_INPUTS)
        if (inputs.any { it.type == AudioDeviceInfo.TYPE_WIRED_HEADSET || it.type == AudioDeviceInfo.TYPE_USB_HEADSET }) return null
        return inputs.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_MIC }
    }

    /** [by] is heard now, and [old] has nothing left to do. */
    private fun takenOver(old: Microphone, by: Microphone) {
        close(old)
        if (microphones.heard !== by) return
        Log.i(TAG, "microphone taken over by ${deviceName(by.record.routedDevice?.type ?: by.device)} ${(System.nanoTime() - askedAt) / 1_000_000} ms after it was asked for")
        if (sessionActive) tellAudioInUse()
    }

    private fun close(mic: Microphone) {
        if (mic.closed) return
        mic.closed = true
        microphones.end(mic)
        try {
            mic.record.stop()
        } catch (_: Exception) {
        }
        joinThread(mic.reader)
        releaseEffect(mic.canceller)
        releaseEffect(mic.suppressor)
        try {
            mic.record.release()
        } catch (_: Exception) {
        }
    }

    private fun attachEffects(mic: Microphone) {
        val sessionId = mic.record.audioSessionId
        try {
            if (!debugNoAec && AcousticEchoCanceler.isAvailable()) {
                // It counts only once it is really switched on: a canceller that cannot be is no reference.
                mic.canceller = AcousticEchoCanceler.create(sessionId)?.takeIf { it.setEnabled(true) == AudioEffect.SUCCESS }
            }
        } catch (e: Exception) {
            Log.w(TAG, "AEC unavailable", e)
        }
        try {
            if (NoiseSuppressor.isAvailable()) {
                mic.suppressor = NoiseSuppressor.create(sessionId)?.apply { enabled = true }
            }
        } catch (e: Exception) {
            Log.w(TAG, "NS unavailable", e)
        }
        // No automatic gain: it lifts room noise to the level where the conversation model
        // starts answering the noise. Echo cancellation and noise suppression stay on.
    }

    /** Asks the system for the [route]'s device. A route without the call audio mode asks for nothing. */
    private fun routeAudio() {
        val target = route?.takeIf { it.route.call } ?: return
        thread.handler.removeCallbacks(forgetDevice)
        if (Build.VERSION.SDK_INT >= 31) {
            // Already there: a device change that leaves the route as it is asks nothing of the system.
            val device = target.device?.info ?: return
            if (audioManager.communicationDevice?.type == device.type) return
            communicationDeviceSet = trySetCommunicationDevice(device)
            if (!communicationDeviceSet && target.route == AudioRoute.HEADSET) {
                val devices = audioManager.availableCommunicationDevices
                val own = quietDevice(devices) ?: devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
                own?.let { communicationDeviceSet = trySetCommunicationDevice(it) }
                route = RouteChoice(AudioRoute.PHONE, own?.let(::soundDevice)) // nobody waits for the headset's microphone
            }
        } else {
            val speaker = target.route == AudioRoute.PHONE && target.device?.type != AudioDeviceInfo.TYPE_BUILTIN_EARPIECE
            @Suppress("DEPRECATION")
            if (audioManager.isSpeakerphoneOn != speaker) {
                audioManager.isSpeakerphoneOn = speaker
                communicationDeviceSet = true
            }
        }
    }

    @RequiresApi(31)
    private fun trySetCommunicationDevice(device: AudioDeviceInfo): Boolean = try {
        audioManager.setCommunicationDevice(device)
    } catch (e: Exception) {
        Log.w(TAG, "setCommunicationDevice failed", e)
        false
    }

    /**
     * The mode goes first and the device a moment later. A phone in the call audio mode that no longer has a device sends
     * everything to the earpiece: a song that had just begun went there and back, silent for 1.2 s on the Fold8.
     */
    private fun restoreAudio() {
        if (!callModeSet) return
        callModeSet = false
        Log.d(TAG, "call audio mode off")
        // Always back to a normal phone: a mode saved while another app (a ringing call) had the audio would be
        // put back over it otherwise.
        try {
            audioManager.mode = AudioManager.MODE_NORMAL
        } catch (_: Exception) {
        }
        if (communicationDeviceSet) thread.handler.postDelayed(forgetDevice, MODE_MS)
    }

    private val forgetDevice = Runnable {
        communicationDeviceSet = false
        try {
            if (Build.VERSION.SDK_INT >= 31) {
                audioManager.clearCommunicationDevice()
            } else {
                @Suppress("DEPRECATION")
                audioManager.isSpeakerphoneOn = false
            }
        } catch (_: Exception) {
        }
    }

    /** [keepMicrophone]: another session follows, and what he says until its own microphone is open is heard by this one. */
    private fun stopSession(tell: Boolean = true, keepVoice: Boolean = false, keepMicrophone: Boolean = false) {
        decision?.invalidate()
        if (!sessionActive && microphones.heard == null && audioTrack == null) return
        synchronized(voice) {
            sessionActive = false
            // Keep the gate closed through leave and the next enter, even on a restart after a phone call.
            routeChanging = keepVoice
            if (keepVoice && reading) readingBlocked = true // this track is flushed below
        }
        val track = audioTrack
        try {
            track?.pause()
            track?.flush()
        } catch (_: Exception) {
        }
        if (!keepVoice) jitter.clear()
        jitter.wake()
        if (!keepMicrophone) {
            microphones.coming?.let(::close)
            microphones.heard?.let(::close)
            heardAs = CaptureMode.OFF
        }
        joinThread(playbackThread)
        playbackThread = null
        synchronized(voice) { audioTrack = null } // the signs of [ears] leave it alone from here on
        capturable = false
        lookForHeadset()
        try {
            track?.stop()
            track?.release()
        } catch (_: Exception) {
        }
        uplink = null
        herVoice = null
        call.leave()
        toldAudio = null
        if (tell) listener?.onAudioInUse(AudioInUse(cancelsEcho = false))

        hears = false
        micLevel = 0f
        voiceLevel = 0f
        micSmoother.reset()
        voiceSmoother.reset()
        micWaveform.reset()
        voiceWaveform.reset()
        emitLevels()
    }

    private fun releaseEffect(effect: android.media.audiofx.AudioEffect?) {
        try {
            effect?.enabled = false
            effect?.release()
        } catch (_: Exception) {
        }
    }

    /** Audio threads take the Linux audio priority for their own thread (Java's 1..10 scale cannot express it). */
    private inline fun audioThread(name: String, body: () -> Unit) {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        } catch (e: Exception) {
            Log.w(TAG, "audio priority not set for $name", e)
        }
        body()
    }

    private fun joinThread(thread: Thread?) {
        val t = thread ?: return
        try {
            t.join(800)
            if (t.isAlive) t.interrupt()
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        }
    }

    private fun captureLoop(mic: Microphone) {
        val buf = ShortArray(AudioMath.SAMPLE_RATE / 10) // 100 ms reads
        val opened = System.nanoTime()
        var sounded = 0L // samples since it delivers
        var live = false
        try {
            if (debugCapture == null) mic.record.startRecording()
            while (!mic.closed) {
                val readEpoch = microphones.captureEpoch
                val gate = decision
                val reply = gate?.listener
                val enabled = wanted.get() == CaptureMode.FULL
                val source = debugCapture
                val n = if (source != null) {
                    val block = source()
                    if (block == null || block.isEmpty()) 0 else minOf(block.size, buf.size).also { System.arraycopy(block, 0, buf, 0, it) }
                } else {
                    mic.record.read(buf, 0, buf.size)
                }
                val now = System.nanoTime() / 1_000 * AudioMath.SAMPLE_RATE / 1_000_000
                if (n < 0) break
                if (n == 0) continue
                if (gate !== decision) continue
                if (gate != null) {
                    if (!gate.valid || mic !== gate.probe || source != null || mic.closed) continue
                    if (gate.awaitingRelease) {
                        if (!enabled) gate.awaitingRelease = false
                        continue
                    }
                    if (!gate.quiet.isCompleted) {
                        // Require 300 ms of actual post-playback quiet below -50 dBFS, not a timer.
                        gate.quietSamples = if (AudioMath.rms(buf, 0, n) < 0.003f) gate.quietSamples + n else 0
                        if (gate.quietSamples >= AudioMath.SAMPLE_RATE * 3 / 10) gate.quiet.complete(true)
                    } else if (enabled && wanted.get() == CaptureMode.FULL && reply != null && reply === gate.listener) {
                        reply.push(buf, n)
                    }
                    continue
                }
                if (!live && mic === microphones.coming) {
                    // A recorder that is still being switched on gives nothing but zeros, and one for a headset records
                    // with the phone's microphone until the link stands. Of the phone's own a second of zeros is silence.
                    // A link that does not come is not waited for longer: this recorder has the echo canceller.
                    val own = mic.device == AudioDeviceInfo.TYPE_BUILTIN_MIC || System.nanoTime() - opened > LINK_NS
                    val there = own || source != null || mic.record.routedDevice?.type == mic.device
                    if (there) sounded += n else sounded = 0
                    live = there && ((0 until n).any { buf[it].toInt() != 0 } || own && sounded >= AudioMath.SAMPLE_RATE)
                }
                microphones.push(mic, buf, n, now, readEpoch, live)
            }
        } catch (e: Exception) {
            if (!mic.closed) Log.e(TAG, "capture loop failed", e)
        }
        microphones.end(mic)
    }

    // What follows belongs to the thread of the microphone that is heard; [microphones] lets in one at a time.
    private var heardAs = CaptureMode.OFF
    private var chunker = AudioMath.Chunker()
    private val silence = ShortArray(AudioMath.SAMPLE_RATE / 10) // as long as the longest block

    /** What the microphone records right now is sent, and not silence in its place. */
    @Volatile
    var hears = false
        private set

    /** When the present mode was asked for, and how much was heard since. */
    @Volatile
    private var askedAt = 0L
    private var heardSince = 0L

    private fun hear(samples: ShortArray, count: Int) {
        val requested = wanted.get()
        val mode = if (reading && requested == CaptureMode.FULL) CaptureMode.MUTED else requested
        if (mode != heardAs) hearAs(mode)
        if (mode == CaptureMode.OFF) return
        if (mode == CaptureMode.MUTED) return send(silence, count)
        val end = System.nanoTime() / 1_000_000
        val hers = herVoice?.sounds(end - count * 1000L / AudioMath.SAMPLE_RATE, end) == true
        val up = uplink
        hears = when {
            // The microphone that only stands in has no canceller.
            hers && microphones.coming != null -> {
                send(silence, count)
                false
            }

            up != null -> up.push(samples, count, musicLoudness(), hers, ::send)
            else -> {
                send(samples, count)
                true
            }
        }
        val level = micSmoother.next(AudioMath.dbLevel(AudioMath.rms(samples, 0, count)))
        micLevel = level
        micWaveform.push(level)
        emitLevels() // [hears] is shown with them
        val before = heardSince
        heardSince += count
        if (before < HEARD_LOG_SAMPLES && heardSince >= HEARD_LOG_SAMPLES) {
            val passed = (System.nanoTime() - askedAt) / 1_000_000
            val heard = heardSince * 1000 / AudioMath.SAMPLE_RATE
            Log.i(TAG, "since the touch: $heard ms heard in $passed ms, microphone ${deviceName(microphones.heard?.device ?: 0)}")
        }
    }

    private fun hearAs(mode: CaptureMode) {
        // The rest of an older sound is not part of a new one; when he lets go, the end of his last word is still sent.
        if (mode != CaptureMode.MUTED) chunker = AudioMath.Chunker()
        uplink?.restart()
        heardSince = 0
        heardAs = mode
        if (mode == CaptureMode.FULL) return
        hears = false
        micLevel = 0f
        micSmoother.reset()
        micWaveform.reset()
        emitLevels()
    }

    private fun send(samples: ShortArray, count: Int) {
        val l = listener
        chunker.push(samples, 0, count) { chunk -> if (decision == null) l?.onCapture(chunk) }
    }

    private fun playbackLoop() {
        val out = ShortArray(AudioMath.SAMPLE_RATE * 2 / 50) // 40 ms writes
        val quiet = ShortArray(out.size)
        val self = Thread.currentThread()
        val track = audioTrack ?: return
        val active = { sessionActive && playbackThread === self }
        try {
            while (active()) {
                // Only a level that still falls needs a beat; in silence the thread sleeps until she speaks or it ends.
                val silent = voiceLevel == 0f
                val n = if (silent) jitter.take(out, active) else jitter.poll(out, waitMs = 10L)
                if (!active()) {
                    if (n > 0) jitter.written()
                    break
                }
                if (n <= 0) {
                    if (silent) break // interrupted
                    if (voiceLevel > 0f) {
                        val decayed = voiceSmoother.next(0f)
                        voiceLevel = if (decayed < 0.01f) 0f else decayed
                        if (voiceLevel == 0f) voiceSmoother.reset()
                        emitLevels()
                    }
                    continue
                }
                try {
                    val rms = AudioMath.rms(out, 0, n)
                    // TaskControl begins reading before requesting PCM. Even a mixed block keeps reading set
                    // through written() or track retirement. False here proves the whole copied range public;
                    // a later beginReading cannot change it, but writeVoice still checks each piece anew.
                    val mayBePrivate = reading
                    if (!mayBePrivate) {
                        showVoice(rms)
                        if (!reading && active()) debugPlaybackTap?.invoke(out, n)
                    }
                    val sounded = try {
                        writeVoice(track, out, quiet, n, rms, active)
                    } catch (_: Exception) {
                        0f
                    }
                    if (mayBePrivate && active()) {
                        if (sounded == 0f) voiceSmoother.reset()
                        showVoice(sounded)
                    }
                } finally {
                    jitter.written()
                }
            }
        } catch (e: Exception) {
            Log.e(TAG, "playback loop failed", e)
        }
    }

    private fun showVoice(rms: Float) {
        val level = voiceSmoother.next(AudioMath.dbLevel(rms))
        voiceLevel = level
        voiceWaveform.push(level)
        emitLevels()
    }

    /**
     * Her voice goes to the track, or as much silence while she is not heard: the track stays routed and keeps the pace,
     * and nothing of hers is left in it for later. An answer or broadcast can start even between ordinary short
     * writes. Check the route and submit each piece under [voice], never waiting for space with the lock held.
     * Returns the loudest piece actually heard.
     */
    private fun writeVoice(track: AudioTrack, samples: ShortArray, quiet: ShortArray, count: Int, rms: Float, active: () -> Boolean): Float {
        fun played(at: Int, wrote: Int): Float {
            if (wrote <= 0) return 0f
            val sound = if (wrote == count) rms else AudioMath.rms(samples, at, wrote)
            if (sound > HerVoice.VOICED_RMS) herVoice?.played(System.nanoTime() / 1_000_000)
            return sound
        }

        var stalledMs = 0L
        var at = 0
        var loudest = 0f
        while (at < count) {
            val wrote = synchronized(voice) {
                if (!active() || audioTrack !== track) return loudest
                if (track.playState != AudioTrack.PLAYSTATE_PLAYING) track.play() // or it does not say where it plays
                val heard = look(track)
                if (reading && !privateRoute) blockReading()
                val sendVoice = heard && !readingBlocked && (!reading || trackGain > 0f && !debugMute)
                val n = track.write(if (sendVoice) samples else quiet, at, count - at, AudioTrack.WRITE_NON_BLOCKING)
                // A full buffer's time without a single sample is a stall. Don't pin ordinary playback to it.
                if (n == 0 && stalledMs >= TRACK_BUFFER_MS && !reading && voiceMode != VoiceMode.HEADSET) return loudest
                if (sendVoice && trackGain > 0f) loudest = maxOf(loudest, played(at, n))
                n
            }
            if (wrote < 0) break
            if (wrote == 0) {
                Thread.sleep(FULL_WAIT_MS)
                stalledMs += FULL_WAIT_MS
            } else {
                at += wrote
                stalledMs = 0L
            }
        }
        return loudest
    }

    private fun emitLevels() {
        listener?.onLevels(micLevel, micWaveform.snapshot(), voiceLevel, voiceWaveform.snapshot())
    }

    init {
        ears.post {
            audioManager.registerAudioDeviceCallback(headsets, ears)
            val filter = IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY).apply {
                addAction(BluetoothHeadset.ACTION_CONNECTION_STATE_CHANGED)
                addAction(BluetoothHeadset.ACTION_AUDIO_STATE_CHANGED)
                addAction(BluetoothA2dp.ACTION_CONNECTION_STATE_CHANGED)
                addAction(BluetoothHearingAid.ACTION_CONNECTION_STATE_CHANGED)
                if (Build.VERSION.SDK_INT >= 33) addAction(BluetoothLeAudio.ACTION_LE_AUDIO_CONNECTION_STATE_CHANGED)
            }
            // Exported: the Bluetooth app sends these, and it does not run as the system. Nobody else may.
            ContextCompat.registerReceiver(appContext, news, filter, null, ears, ContextCompat.RECEIVER_EXPORTED)
        }
        thread.run {
            cancellerAvailable = AcousticEchoCanceler.isAvailable()
            decideRoute()
            audioManager.registerAudioDeviceCallback(outputs, thread.handler)
        }
    }

    companion object {
        private const val TAG = "DuplexAudio"
        /** MediaRecorder.AudioSource.HOTWORD, a system API: always-on wake-word listeners record with it. */
        private const val HOTWORD_SOURCE = 1999

        /** How long Velody waits after another app stops recording before it takes the microphone back. */
        private const val HANDOVER_GRACE_MS = 8_000L

        /** A Bluetooth device comes and goes in steps (its calls, its music): the route follows once they are over. */
        private const val SETTLE_MS = 500L

        /** The phone changes its audio mode on a thread of its own, in 0.2 s where it was measured (Fold8, Velvet). */
        private const val MODE_MS = 500L

        /** A headset's link stands after two seconds, or something is wrong with it. */
        private const val LINK_NS = 6_000_000_000L

        /** After so much sound the log says how long it took: a hole in it would show. */
        private const val HEARD_LOG_SAMPLES = AudioMath.SAMPLE_RATE * 3L

        /** About 60 ms of her voice. */
        private const val HEADSET_QUEUE_FRAMES = AudioMath.SAMPLE_RATE * 60 / 1000

        /** The requested capacity of the voice track. */
        private const val TRACK_BUFFER_MS = 400

        /** How long a full track is left before it is looked at and written to again. */
        private const val FULL_WAIT_MS = 5L

        /** Android holds the sound where it was for up to a second after it has told that the headset goes. */
        private const val DOUBT_MS = 2_000L

        private val BLUETOOTH_OUTPUTS =
            BLUETOOTH_MUSIC_TYPES + AudioDeviceInfo.TYPE_BLUETOOTH_SCO + AudioDeviceInfo.TYPE_HEARING_AID

        private val MUSIC_ATTRIBUTES: AudioAttributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
            .build()

        /**
         * Loopback test hooks (debug builds only, see `LoopbackActivity`); all null/false in normal use.
         * [debugCapture] returns the next 100 ms block in real time instead of the microphone,
         * [debugPlaybackTap] receives everything Velody's voice track plays, [debugMute] silences that track.
         */
        @Volatile
        var debugCapture: (() -> ShortArray?)? = null

        @Volatile
        var debugPlaybackTap: ((ShortArray, Int) -> Unit)? = null

        @Volatile
        var debugMute: Boolean = false

        /** The session the debug loopback activity drives; debug builds only. */
        @Volatile
        private var debugTarget: DuplexAudio? = null

        /** Feeds 24 kHz mono PCM16 to the active session's playback path as if the gateway sent it. */
        fun debugPlayback(pcm16le: ByteArray) {
            debugTarget?.feedPlayback(pcm16le)
        }

        /** Echo-test switches (debug builds only): drop the gateway's own playback frames, keep the phone out
         * of the call audio mode, or disable echo cancellation. */
        @Volatile
        var debugDropGatewayPlayback: Boolean = false

        @Volatile
        var debugNoAec: Boolean = false

        @Volatile
        var debugNeverCommunication: Boolean = false
    }
}
