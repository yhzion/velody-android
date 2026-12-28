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
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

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

    /** [mic] recorded [count] samples, read when the clock (in samples) said [now]. [delivers]: they are sound of the
     * microphone it was opened for, not of another one or of a link that is still being made. */
    @Synchronized
    fun push(mic: M, samples: ShortArray, count: Int, now: Long, delivers: Boolean = true) {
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
internal class DuplexAudio(private val context: Context, private val thread: AudioThread) {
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
    private val micSmoother = AudioMath.LevelSmoother()
    init {
        debugTarget = this
    }
    private val voiceSmoother = AudioMath.LevelSmoother()
    private val micWaveform = AudioMath.WaveformHistory()
    private val voiceWaveform = AudioMath.WaveformHistory()

    @Volatile
    var listener: Listener? = null

    /** Before the microphone opens, on [thread]. It may take a moment; the microphone stays closed when it is false. */
    @Volatile internal var onLocalOpening: (() -> Boolean)? = null
    /** Borrowed for the duration of the callback. All three callbacks are serialized on [thread], outside the relay. */
    @Volatile internal var onLocalAudio: ((ShortArray, Int) -> Unit)? = null
    @Volatile internal var onLocalReset: (() -> Unit)? = null
    @Volatile internal var onLocalFailure: (() -> Unit)? = null

    private val CaptureMode.conversation get() = this == CaptureMode.FULL || this == CaptureMode.MUTED

    /** Only FULL and MUTED share a lifetime. Even a LOCAL request overtaken before it opens cuts the old readers off. */
    private class Request(val mode: CaptureMode, val lifetime: Any = Any()) {
        val at = System.nanoTime()
    }

    private val wanted = AtomicReference(Request(CaptureMode.OFF))
    @Volatile private var active = wanted.get()
    private val captureMode get() = active.mode
    private val conversation get() = wanted.get().let { it.mode.conversation && it.lifetime === active.lifetime }
    private val localWanted get() = wanted.get().let { it.mode == CaptureMode.LOCAL && it === active }

    @Volatile
    private var sessionActive = false

    /** An open recorder with its effects and the thread that reads it. [call]: one of the call audio mode, with its echo
     * canceller. [device]: the type of microphone it was opened for. */
    private class Microphone(val record: AudioRecord, val call: Boolean, val device: Int, val local: Boolean) {
        // One borrowed read at a time. Closing returns it too, so teardown never waits for a queued callback.
        val returned = if (local) Semaphore(0) else null
        var canceller: AcousticEchoCanceler? = null
        var suppressor: NoiseSuppressor? = null
        var reader: Thread? = null

        @Volatile
        var closed = false
    }

    private val microphones = MicRelay<Microphone>(::hear) { old, by -> thread.handler.post { takenOver(old, by) } }
    // Also owns a recorder already replaced by the relay but whose takenOver message hasn't run yet.
    private val openMics = mutableSetOf<Microphone>()
    private var localMic: Microphone? = null
    private var localDevice: Int? = null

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
        heardNow = now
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

    private fun gainFor(heard: Boolean) = if (heard && !debugMute) 1f else 0f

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

    /** Conversation routing follows outputs. A cable can also change the input chosen by [ownMicrophone]. */
    private val outputs = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>) = changed(addedDevices)

        override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>) = changed(removedDevices)

        private fun changed(devices: Array<out AudioDeviceInfo>) {
            if (devices.any { it.isSource && (it.type == AudioDeviceInfo.TYPE_WIRED_HEADSET || it.type == AudioDeviceInfo.TYPE_USB_HEADSET) }) {
                rerouteLocal()
            }
            if (devices.none { it.isSink }) return
            val before = nextRoute
            if (call.on) call.outputChanged() else decideRoute() // the next `hello` or `set_mode` tells of it
            if (before != nextRoute) rerouteLocal()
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
        }

        override fun reroute() {
            if (!conversation) return
            val next = decideRoute()
            if (fits(next.route)) {
                route = next
                routeAudio()
                // The headset went while its microphone was still awaited: the phone's own one is it now.
                if (microphones.coming != null) listenWith(call = true, microphoneOf(route?.device?.type))
            } else {
                // Its audio objects are built for the other kind. Devices come and go in several steps: act on the last.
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
            thread.handler.removeCallbacks(rebuild)
            Log.d(TAG, "audio route given up: a phone call has the audio")
        }
    })

    /** How the open conversation hears and speaks; null while none is open. */
    @Volatile
    private var route: RouteChoice? = null
    @Volatile
    private var callModeSet = false

    /** Whether the session that is running can go on with [next]: both kinds of call audio share their audio objects. */
    private fun fits(next: AudioRoute): Boolean = route?.route.let { it == next || it?.call == true && next.call }

    private val rebuild = Runnable { rebuildForRoute() }

    /** The conversation goes on with audio objects of the other kind; what she has not said yet is kept. */
    private fun rebuildForRoute() {
        if (!conversation || !sessionActive || !call.on || fits(decideRoute().route)) return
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
    @Volatile var castDelayMs: Long? = null

    /** The conversation that is open goes on, with the microphone and the voice that suit the place where she is heard. */
    fun soundElsewhere(on: Boolean) = thread.run {
        if (elsewhere == on) return@run
        elsewhere = on
        routeAnew()
        synchronized(voice) { audioTrack?.let(::look) }
        lookForHeadset()
    }

    /** He opened this conversation with a touch for one request and has the phone in his hand. */
    private var inHand = false

    /** The route a conversation would take, as far as is known, for those who must not wait for the audio system. */
    @Volatile
    private var nextRoute: AudioRoute? = null

    @Volatile
    private var cancellerAvailable = false

    private val routing = AudioRouting.OnRoutingChangedListener { of ->
        if (of === localMic?.record) {
            val device = of.routedDevice?.id
            if (localDevice != null && device != localDevice) rerouteLocal() else localDevice = device
        } else if (of === microphones.heard?.record || of === audioTrack) tellAudioInUse()
    }
    private var toldAudio: AudioInUse? = null

    /** Names the microphone and the output in use, in the log and to the gateway: the real ones once the system says them. */
    private fun tellAudioInUse(always: Boolean = false) {
        if (!conversation || !sessionActive) return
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
                phoneCall = true
                call.suspend()
            }
            phoneCall && ours -> {
                // The call is over: the system returns either to our own mode request or to a normal phone.
                phoneCall = false
                if (sessionActive && conversation) {
                    val before = route?.route?.call
                    call.enter()
                    if (before != route?.route?.call) { // a headset came or the loudspeaker went during the call
                        stopSession(tell = false, keepVoice = true, keepMicrophone = true)
                        startSession()
                    }
                } else {
                    restoreAudio()
                    route = null
                    if (!localWanted) stopListeningModes()
                }
            }
        }
        if (localWanted) localConditionsChanged(mode != AudioManager.MODE_NORMAL)
    }

    private var modes: AudioManager.OnModeChangedListener? = null

    private fun listenModes() {
        if (Build.VERSION.SDK_INT < 31 || modes != null) return
        val listener = object : AudioManager.OnModeChangedListener {
            override fun onModeChanged(mode: Int) {
                if (modes === this) onAudioModeChanged(mode)
            }
        }
        audioManager.addOnModeChangedListener(thread.executor, listener)
        modes = listener
    }

    private fun stopListeningModes() {
        if (Build.VERSION.SDK_INT < 31) return
        audioManager.removeOnModeChangedListener(modes ?: return)
        modes = null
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
    private var recordingWatch: AudioManager.AudioRecordingCallback? = null

    /** Recorders that were already silenced before Velody recorded: left open somewhere, they must not keep him from
     * being heard. */
    private var leftOpen = emptySet<Int>()

    /** One that starts later counts even if Android silences it: in the call audio mode Velody is what silences it. */
    private fun otherRecorder(configs: List<AudioRecordingConfiguration>): AudioRecordingConfiguration? =
        synchronized(ownSessions) {
            configs.firstOrNull {
                it.clientAudioSessionId !in ownSessions && it.clientAudioSource != HOTWORD_SOURCE &&
                    (localWanted || !it.isClientSilenced || it.clientAudioSessionId !in leftOpen)
            }
        }

    private fun silenced(configs: List<AudioRecordingConfiguration>): Set<Int> =
        configs.filter { it.isClientSilenced }.mapTo(HashSet()) { it.clientAudioSessionId }

    private fun onRecordings(configs: List<AudioRecordingConfiguration>) {
        // Stopped and started again with the same id, it is a new recording.
        leftOpen = leftOpen.filterTo(HashSet()) { id -> configs.any { it.clientAudioSessionId == id } }
        val other = otherRecorder(configs)
        if (localWanted) return localConditionsChanged(other != null)
        if (!conversation) return
        if (other != null && !micHandedOver) {
            micHandedOver = true
            Log.i(TAG, "microphone handed to another app (source ${other.clientAudioSource}, mode $captureMode)")
            stopSession()
            startSilence()
        }
        if (!micHandedOver) return
        thread.handler.removeCallbacks(takeMicBack)
        // One that stays silenced although Velody has let go hears nothing in any case.
        if (other == null || other.isClientSilenced) thread.handler.postDelayed(takeMicBack, HANDOVER_GRACE_MS)
    }

    private fun resumeAfterHandover() {
        if (!conversation || !micHandedOver) return
        val recordings = audioManager.activeRecordingConfigurations
        leftOpen = silenced(recordings)
        if (otherRecorder(recordings) != null) return // its stop calls back
        // While handed over, Velody holds no mode. A ringing call need not have a recorder yet.
        if (audioManager.mode != AudioManager.MODE_NORMAL) {
            thread.handler.postDelayed(takeMicBack, HANDOVER_GRACE_MS)
            return
        }
        micHandedOver = false
        stopSilence()
        Log.i(TAG, "microphone back (mode $captureMode)")
        startSession()
    }

    private fun watch() {
        if (recordingWatch != null) return
        val callback = object : AudioManager.AudioRecordingCallback() {
            override fun onRecordingConfigChanged(configs: MutableList<AudioRecordingConfiguration>) {
                if (recordingWatch === this) onRecordings(configs)
            }
        }
        audioManager.registerAudioRecordingCallback(callback, thread.handler)
        recordingWatch = callback
    }

    private fun endHandover() {
        micHandedOver = false
        thread.handler.removeCallbacks(takeMicBack)
        stopSilence()
        audioManager.unregisterAudioRecordingCallback(recordingWatch ?: return)
        recordingWatch = null
    }

    /** Standby never takes a mode, so even IN_COMMUNICATION belongs to somebody else. */
    private fun localBusy() = audioManager.mode != AudioManager.MODE_NORMAL ||
            otherRecorder(audioManager.activeRecordingConfigurations) != null

    private var ownModeUntil = 0L

    /** The call mode Velody has just left stays for a moment, and it is nobody else's: LOCAL looks again after it. */
    private fun ownModeLeaves(): Boolean {
        if (localMic != null || SystemClock.uptimeMillis() >= ownModeUntil ||
            audioManager.mode != AudioManager.MODE_IN_COMMUNICATION) return false
        if (!thread.handler.hasCallbacks(reopenLocal)) thread.handler.postDelayed(reopenLocal, MODE_MS)
        return true
    }

    private val reopenLocal = Runnable { openLocal() }

    // Android 11 has no mode listener. Recording callbacks alone miss a ringing phone.
    private val pollLocalMode = object : Runnable {
        override fun run() {
            if (!localWanted) return
            localConditionsChanged()
            thread.handler.postDelayed(this, SETTLE_MS)
        }
    }

    private fun localConditionsChanged(interrupted: Boolean = false) {
        if (!interrupted && ownModeLeaves()) return
        val busy = localBusy()
        if (interrupted || busy) {
            thread.handler.removeCallbacks(reopenLocal)
            localMic?.let(::close)
        }
        if (!busy && localMic == null && !thread.handler.hasCallbacks(reopenLocal)) {
            thread.handler.postDelayed(reopenLocal, HANDOVER_GRACE_MS)
        }
    }

    private fun rerouteLocal() {
        if (!localWanted) return
        close(localMic ?: return)
        thread.handler.postDelayed(reopenLocal, SETTLE_MS)
    }

    private fun openLocal() {
        if (!localWanted || localMic != null) return
        try {
            watch()
            listenModes()
            if (Build.VERSION.SDK_INT < 31 && !thread.handler.hasCallbacks(pollLocalMode)) {
                thread.handler.postDelayed(pollLocalMode, SETTLE_MS)
            }
            // Subscribe before the snapshot, both on cold entry and at the end of the grace period.
            if (ownModeLeaves()) return
            if (localBusy() || !localWanted) return
            val ready = onLocalOpening?.invoke() != false
            if (localBusy() || !localWanted) return // he may have stopped it meanwhile
            if (ready && hasMicPermission() && openMicrophone(false, AudioDeviceInfo.TYPE_BUILTIN_MIC, local = true)) return
            if (localBusy()) return
        } catch (_: RuntimeException) {
            // A permission or device can disappear between the checks and opening the recorder.
        }
        failLocal()
    }

    private fun stopLocal() {
        thread.handler.removeCallbacks(reopenLocal)
        thread.handler.removeCallbacks(pollLocalMode)
        if (!phoneCall) stopListeningModes()
        localMic?.let(::close)
    }

    private fun failLocal() {
        stopLocal()
        if (givenUp()) onLocalFailure?.invoke()
    }

    /**
     * While another app has the microphone during a conversation, the gateway gets silence: its
     * conversation clock advances one step per frame and would otherwise stop mid-sentence.
     */
    private fun startSilence() {
        if (!conversation || silenceThread != null) return
        Thread({
            val chunker = AudioMath.Chunker()
            val block = ShortArray(AudioMath.SAMPLE_RATE / 10)
            val self = Thread.currentThread()
            while (micHandedOver && conversation && self === silenceThread) {
                chunker.push(block, 0, block.size) { chunk ->
                    if (micHandedOver && conversation && self === silenceThread) listener?.onCapture(chunk)
                }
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
     * LOCAL uses a single recognition recorder, never the conversation's relay, output or clock.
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
        val next = wanted.updateAndGet { before ->
            when {
                before.mode == mode -> before
                before.mode.conversation && mode.conversation -> Request(mode, before.lifetime)
                else -> Request(mode)
            }
        }
        thread.handler.post { if (wanted.get() === next) switchTo(next, inHand) }
    }

    private fun switchTo(next: Request, inHand: Boolean) {
        val previous = captureMode
        val changed = active.lifetime !== next.lifetime
        if (changed) {
            this.inHand = false
            endHandover()
            if (previous == CaptureMode.LOCAL) stopLocal() else if (previous.conversation) stopSession()
            if (wanted.get() !== next) return
        }
        active = next
        val mode = next.mode
        when {
            mode == CaptureMode.OFF -> return
            mode == CaptureMode.LOCAL -> {
                if (changed) {
                    jitter.clear()
                    openLocal()
                }
                return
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

    fun enqueuePlayback(pcm16le: ByteArray) {
        if (debugDropGatewayPlayback) return // echo test: the injected recording is the only playback
        feedPlayback(pcm16le)
    }

    private fun feedPlayback(pcm16le: ByteArray) {
        // Accept voice while the conversation's session is still opening.
        val request = wanted.get()
        if (!request.mode.conversation) return
        if (micHandedOver) return // nothing plays while another app records
        if (pcm16le.size < 2) return
        val samples = AudioMath.bytesToShorts(pcm16le)
        if (request.lifetime === wanted.get().lifetime) jitter.offer(samples)
    }

    /** Whether the conversation ([mode]) keeps Velody's own voice out of the microphone: with the call audio mode's
     * echo canceller, fed by the voice track, or because she is heard in headphones only. A Bluetooth loudspeaker
     * has neither. The gateway is told this in `hello`; what the session really has follows once it is open. */
    fun echoReference(mode: CaptureMode): Boolean = mode.conversation && (!heardNow || when (nextRoute) {
        null, AudioRoute.LOUDSPEAKER -> false
        AudioRoute.HEADPHONES -> true
        AudioRoute.HEADSET, AudioRoute.PHONE -> !debugNoAec && cancellerAvailable
    })

    /** What `hello` declares: the reference a conversation would have, whichever mode the phone is in now. The gateway
     * may open the conversation itself (a report), so the mode of this moment must not decide it. */
    val declaredEchoReference: Boolean get() = echoReference(CaptureMode.FULL)

    /** Whether the phone's audio mode is being watched for a call taking it and giving it back. */
    internal val hearsAudioModes: Boolean get() = modes != null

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
        if (!conversation || sessionActive || micHandedOver) return
        if (!hasMicPermission()) {
            Log.w(TAG, "RECORD_AUDIO not granted; audio session not started")
            return
        }
        try {
            watch()
            val recordings = audioManager.activeRecordingConfigurations
            if (openMics.isEmpty()) leftOpen = silenced(recordings)
            if (otherRecorder(recordings) != null) return onRecordings(recordings)
            // He speaks already: something listens before the call audio mode is set, which takes half a second.
            if (microphones.heard == null) openMicrophone(call = false, AudioDeviceInfo.TYPE_BUILTIN_MIC)
            if (!conversation) return
            // One call audio mode for the whole conversation (#90), set before the call's audio objects are built so
            // the voice-communication source and its echo canceller get the route from the first sample.
            if (!debugNeverCommunication) call.enter()
            // Without the call audio mode there is no canceller to feed: the microphone is taken unprocessed, and her
            // voice is music to the phone, so it comes out where the music plays and nothing is routed anew.
            val callAudio = route?.route?.call != false
            if (!listenWith(callAudio, if (callAudio) microphoneOf(route?.device?.type) else AudioDeviceInfo.TYPE_BUILTIN_MIC)) {
                givenUp()
                stopSession()
                Log.e(TAG, "no microphone")
                return
            }
            if (!conversation) return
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
            val track = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(if (callAudio) AudioAttributes.USAGE_VOICE_COMMUNICATION else AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build(),
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setSampleRate(AudioMath.SAMPLE_RATE)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build(),
                )
                .setBufferSizeInBytes(maxOf(minTrack, AudioMath.SAMPLE_RATE * 2 * 2 / 5))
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
    private fun givenUp(): Boolean {
        val failed = active
        endHandover() // the recording watch is installed even before the first recorder can fail
        val off = Request(CaptureMode.OFF)
        active = off
        val last = wanted.get()
        return failed.lifetime === last.lifetime && wanted.compareAndSet(last, off)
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
    private fun openMicrophone(call: Boolean, device: Int, local: Boolean = false): Boolean {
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
        val mic = Microphone(record, call, device, local)
        if (local) localMic = mic else openMics.add(mic)
        synchronized(ownSessions) {
            ownSessions.addLast(record.audioSessionId)
            while (ownSessions.size > 8) ownSessions.removeFirst()
        }
        // The phone's own microphone stays it when the call audio mode turns to a headset: Android would move a running
        // recorder there with a hole in the middle of a word.
        if (!call) ownMicrophone()?.let { record.setPreferredDevice(it) }
        if (call) attachEffects(mic)
        record.addOnRoutingChangedListener(routing, thread.handler)
        if (!local) microphones.begin(mic, otherPlace = device != AudioDeviceInfo.TYPE_BUILTIN_MIC)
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
        if (mic.local) {
            localMic = null
            localDevice = null
            mic.returned?.release()
        } else {
            openMics.remove(mic)
            microphones.end(mic)
        }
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
        if (mic.local) onLocalReset?.invoke()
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
        ownModeUntil = SystemClock.uptimeMillis() + MODE_MS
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
        if (!sessionActive && openMics.isEmpty() && audioTrack == null && !call.on) return
        sessionActive = false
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
            while (openMics.isNotEmpty()) close(openMics.first())
            chunker = null
            heardAs = CaptureMode.OFF
        }
        joinThread(playbackThread)
        playbackThread = null
        synchronized(voice) { audioTrack = null } // the signs of [ears] leave it alone from here on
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
        if (tell && wanted.get().mode != CaptureMode.LOCAL) listener?.onAudioInUse(AudioInUse(cancelsEcho = false))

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
            if (mic.closed || !(if (mic.local) localWanted else conversation)) return
            if (debugCapture == null) {
                mic.record.startRecording()
                if (mic.local) check(mic.record.recordingState == AudioRecord.RECORDSTATE_RECORDING)
            }
            while (!mic.closed && (if (mic.local) localWanted else conversation)) {
                val source = debugCapture
                val n = if (source != null) {
                    val block = source()
                    if (block == null || block.isEmpty()) 0 else minOf(block.size, buf.size).also { System.arraycopy(block, 0, buf, 0, it) }
                } else {
                    mic.record.read(buf, 0, buf.size)
                }
                if (n < 0 || mic.closed) break
                if (n == 0) continue
                val returned = mic.returned
                if (returned != null) {
                    // A local read stays local even when a touch arrived while read() was blocked.
                    if (!localWanted) break
                    if (!live) {
                        // The zeros of a recorder being switched on, as below: a detector takes them for a quiet room.
                        sounded += n
                        live = source != null || (0 until n).any { buf[it].toInt() != 0 } || sounded >= AudioMath.SAMPLE_RATE
                        if (!live) continue
                    }
                    thread.handler.post {
                        try {
                            if (localMic === mic && localWanted) onLocalAudio?.invoke(buf, n)
                        } finally {
                            returned.release()
                        }
                    }
                    returned.acquire()
                    continue
                }
                val now = System.nanoTime() / 1_000 * AudioMath.SAMPLE_RATE / 1_000_000
                if (!live && mic === microphones.coming) {
                    // A recorder that is still being switched on gives nothing but zeros, and one for a headset records
                    // with the phone's microphone until the link stands. Of the phone's own a second of zeros is silence.
                    // A link that does not come is not waited for longer: this recorder has the echo canceller.
                    val own = mic.device == AudioDeviceInfo.TYPE_BUILTIN_MIC || System.nanoTime() - opened > LINK_NS
                    val there = own || source != null || mic.record.routedDevice?.type == mic.device
                    if (there) sounded += n else sounded = 0
                    live = there && ((0 until n).any { buf[it].toInt() != 0 } || own && sounded >= AudioMath.SAMPLE_RATE)
                }
                microphones.push(mic, buf, n, now, live)
            }
        } catch (e: Exception) {
            if (!mic.closed) Log.e(TAG, "capture loop failed", e)
        }
        if (!mic.local) microphones.end(mic)
        if (!mic.closed) thread.handler.post {
            if (!mic.local) close(mic)
            else if (localMic === mic && localWanted) {
                if (localBusy()) localConditionsChanged() else failLocal()
            }
        }
    }

    // What follows belongs to the thread of the microphone that is heard; [microphones] lets in one at a time.
    private var heardAs = CaptureMode.OFF
    private var heardLifetime: Any? = null
    private var chunker: AudioMath.Chunker? = null
    private val silence = ShortArray(AudioMath.SAMPLE_RATE / 10) // as long as the longest block

    /** What the microphone records right now is sent, and not silence in its place. */
    @Volatile
    var hears = false
        private set

    /** When the present mode was asked for, and how much was heard since. */
    private val askedAt get() = wanted.get().at
    private var heardSince = 0L

    private fun hear(samples: ShortArray, count: Int) {
        val request = wanted.get()
        if (!request.mode.conversation || request.lifetime !== active.lifetime || micHandedOver) return
        val mode = request.mode // the touch counts at once, the session follows it half a second later
        if (heardLifetime !== request.lifetime) {
            heardLifetime = request.lifetime
            chunker = null
            hearAs(mode)
        } else if (mode != heardAs) {
            hearAs(mode)
        }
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
        if (mode != CaptureMode.MUTED) chunker = null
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
        val chunks = chunker ?: AudioMath.Chunker().also { chunker = it }
        chunks.push(samples, 0, count) { chunk ->
            if (conversation && !micHandedOver) listener?.onCapture(chunk)
        }
    }

    private fun playbackLoop() {
        val out = ShortArray(AudioMath.SAMPLE_RATE * 2 / 50) // 40 ms writes
        val quiet = ShortArray(out.size)
        val self = Thread.currentThread()
        val active = { sessionActive && conversation && playbackThread === self }
        try {
            while (active()) {
                // Only a level that still falls needs a beat; in silence the thread sleeps until she speaks or it ends.
                val silent = voiceLevel == 0f
                val n = if (silent) jitter.take(out, active) else jitter.poll(out, waitMs = 10L)
                if (!active()) break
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
                val rms = AudioMath.rms(out, 0, n)
                val level = voiceSmoother.next(AudioMath.dbLevel(rms))
                voiceLevel = level
                voiceWaveform.push(level)
                emitLevels()
                debugPlaybackTap?.invoke(out, n)
                try {
                    writeVoice(out, quiet, n, active)
                } catch (_: Exception) {
                }
                if (heardNow && rms > HerVoice.VOICED_RMS) herVoice?.played(System.nanoTime() / 1_000_000)
            }
        } catch (e: Exception) {
            Log.e(TAG, "playback loop failed", e)
        }
    }

    /**
     * Her voice goes to the track, or as much silence while she is not heard: the track stays routed and keeps the pace,
     * and nothing of hers is left in it for later. With a headset only, where it plays is looked at before every write.
     */
    private fun writeVoice(samples: ShortArray, quiet: ShortArray, count: Int, active: () -> Boolean) {
        val track = audioTrack ?: return
        if (voiceMode != VoiceMode.HEADSET) {
            synchronized(voice) { setGain(gainFor(heardNow)) } // or a volume that failed stays as it was
            if (track.playState != AudioTrack.PLAYSTATE_PLAYING) track.play() // the headset mode had stopped it
            track.write(if (heardNow) samples else quiet, 0, count)
            return
        }
        var at = 0
        while (at < count && active()) {
            val wrote = synchronized(voice) {
                if (track.playState != AudioTrack.PLAYSTATE_PLAYING) track.play() // or it does not say where it plays
                track.write(if (look(track)) samples else quiet, at, count - at, AudioTrack.WRITE_NON_BLOCKING)
            }
            if (wrote < 0) return
            at += wrote
            if (at < count) Thread.sleep(FULL_WAIT_MS)
        }
    }

    private fun emitLevels() {
        if (captureMode == CaptureMode.LOCAL || wanted.get().mode == CaptureMode.LOCAL) return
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
