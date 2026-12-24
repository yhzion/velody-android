package io.github.yhzion.velody.voice

import android.Manifest
import android.annotation.SuppressLint
import android.bluetooth.BluetoothManager
import android.content.Context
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
import android.os.Process
import android.util.Log
import androidx.core.content.ContextCompat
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
                val oldest = queue.removeFirst()
                val excess = queuedSamples - maxBacklogSamples
                if (oldest.size <= excess) {
                    queuedSamples -= oldest.size
                } else {
                    queue.addFirst(oldest.copyOfRange(excess, oldest.size))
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
        var copied = 0
        while (copied < out.size && queue.isNotEmpty()) {
            val head = queue.first()
            val take = minOf(head.size, out.size - copied)
            System.arraycopy(head, 0, out, copied, take)
            copied += take
            // Always drop the consumed head; only an unconsumed suffix goes back to the front.
            queue.removeFirst()
            if (take < head.size) queue.addFirst(head.copyOfRange(take, head.size))
        }
        queuedSamples -= copied
        if (queuedSamples <= 0) {
            queuedSamples = 0
            started = false
            receivedFrames = 0
        }
        copied
    }

    fun clear() {
        lock.withLock {
            queue.clear()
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
 * Full-duplex voice audio: 24 kHz mono PCM16 capture with platform AEC/NS/AGC and a
 * voice-communication AudioTrack fed from [PcmJitterBuffer]. Capture and playback run on
 * their own threads; everything that opens, routes and closes the audio runs on [thread], so no caller waits for it.
 */
internal class DuplexAudio(private val context: Context, private val thread: AudioThread) {
    interface Listener {
        /** An audio session began or ended, or its sound moved: what is really in use now. */
        fun onAudioInUse(now: AudioInUse) {}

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
    private val gate = EnergyGate()

    @Volatile
    var listener: Listener? = null

    /** The mode [thread] is in, or on its way to. */
    @Volatile
    private var captureMode = CaptureMode.OFF

    /** The mode that was asked for last; [thread] follows. */
    private val wanted = AtomicReference(CaptureMode.OFF)

    @Volatile
    private var sessionActive = false

    @Volatile
    private var audioRecord: AudioRecord? = null

    @Volatile
    private var audioTrack: AudioTrack? = null

    @Volatile
    var micLevel: Float = 0f
        private set

    @Volatile
    var voiceLevel: Float = 0f
        private set

    /** Only an output that comes or goes moves the sound; a microphone changes nothing. */
    private val outputs = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(addedDevices: Array<out AudioDeviceInfo>) = changed(addedDevices)

        override fun onAudioDevicesRemoved(removedDevices: Array<out AudioDeviceInfo>) = changed(removedDevices)

        private fun changed(devices: Array<out AudioDeviceInfo>) {
            if (devices.none { it.isSink }) return
            if (call.on) call.outputChanged() else decideRoute() // the next `hello` or `set_mode` tells of it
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
            val next = decideRoute()
            if (fits(next.route)) {
                route = next
                routeAudio()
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
    private var callModeSet = false

    /** Whether the session that is running can go on with [next]: both kinds of call audio share their audio objects. */
    private fun fits(next: AudioRoute): Boolean = route?.route.let { it == next || it?.call == true && next.call }

    private val rebuild = Runnable { rebuildForRoute() }

    /** The conversation goes on with audio objects of the other kind; what she has not said yet is kept. */
    private fun rebuildForRoute() {
        if (!sessionActive || !sessionDuplex || !call.on || fits(decideRoute().route)) return
        stopSession(tell = false, keepVoice = true)
        startSession(true)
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
        return chooseRoute(calls.map(::soundDevice), bluetoothMusic()?.let(::soundDevice)).also { nextRoute = it.route }
    }

    /** The route a conversation would take, as far as is known, for those who must not wait for the audio system. */
    @Volatile
    private var nextRoute: AudioRoute? = null

    @Volatile
    private var cancellerAvailable = false

    private val routing = AudioRouting.OnRoutingChangedListener { of ->
        if (of === audioRecord || of === audioTrack) tellAudioInUse()
    }
    private var toldAudio: AudioInUse? = null

    /** Names the microphone and the output in use, in the log and to the gateway: the real ones once the system says them. */
    private fun tellAudioInUse(always: Boolean = false) {
        val planned = route?.device?.type
        val mic = audioRecord?.routedDevice?.type ?: microphoneOf(planned)
        val output = audioTrack?.routedDevice?.type ?: planned ?: bluetoothMusic()?.type ?: AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
        val now = AudioInUse(cancelsEcho, deviceName(mic), deviceName(output))
        if (now == toldAudio && !always) return
        toldAudio = now
        Log.i(TAG, "audio in use: microphone ${now.mic}, sound ${now.output}, route ${route?.route}, echo cancelled ${now.cancelsEcho}")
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
                if (sessionActive && sessionDuplex && captureMode == CaptureMode.FULL) {
                    val before = route?.route?.call
                    call.enter()
                    if (before != route?.route?.call) { // a headset came or the loudspeaker went during the call
                        stopSession(tell = false, keepVoice = true)
                        startSession(true)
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

    private var echoCanceler: AcousticEchoCanceler? = null
    private var noiseSuppressor: NoiseSuppressor? = null
    @Volatile
    private var captureThread: Thread? = null

    @Volatile
    private var playbackThread: Thread? = null
    private var communicationDeviceSet = false

    @Volatile
    private var sessionDuplex = false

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
            Log.i(TAG, "microphone handed to another app (source ${other.clientAudioSource}, mode $captureMode)")
            stopSession()
            if (captureMode == CaptureMode.FULL) startSilence()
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
        if (captureMode != CaptureMode.OFF) startSession(captureMode == CaptureMode.FULL)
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
            while (micHandedOver && captureMode == CaptureMode.FULL && Thread.currentThread() === silenceThread) {
                val l = listener
                chunker.push(block, 0, block.size) { chunk -> l?.onCapture(chunk) }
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
     * OFF releases the microphone. GATED (idle, waiting for "헤이 벨로디") records with the
     * plain recognition source and leaves the phone's audio mode alone, so music and videos
     * keep playing normally. FULL (a conversation) switches to the voice-communication
     * session with echo cancellation and Velody's voice track, except with a Bluetooth loudspeaker
     * (see [AudioRoute]): there the phone's audio mode stays alone as well.
     *
     * Returns at once. An opening that is no longer wanted when its turn comes is left out; a closing never is, because
     * the gateway is told of it.
     */
    fun setCaptureMode(mode: CaptureMode) {
        wanted.set(mode)
        thread.run { if (mode == CaptureMode.OFF || mode == wanted.get()) switchTo(mode) }
    }

    private fun switchTo(mode: CaptureMode) {
        if (mode == captureMode) return
        val previous = captureMode
        captureMode = mode
        if (micHandedOver && mode != CaptureMode.OFF) {
            // Another app has the microphone: the new mode starts when Velody takes it back.
            if (mode == CaptureMode.FULL) startSilence() else stopSilence()
            Log.d(TAG, "capture mode $previous -> $mode while the microphone is handed over")
            return
        }
        val duplex = mode == CaptureMode.FULL
        when {
            mode == CaptureMode.OFF -> {
                endHandover()
                stopSession()
            }
            !sessionActive -> startSession(duplex)
            sessionDuplex != duplex -> {
                stopSession(tell = false) // the next session tells what it has; nothing reports "none" in between
                startSession(duplex)
            }

            else -> gate.reset()
        }
        Log.d(TAG, "capture mode $previous -> $mode (active=$sessionActive, duplex=$sessionDuplex)")
    }

    /** Noise floor of the last two seconds (RMS 0..1); null while no capture session is active. */
    val micNoiseFloor: Float?
        get() = if (sessionActive) gate.noiseFloorLevel else null

    fun micWave(): FloatArray = micWaveform.snapshot()
    fun voiceWave(): FloatArray = voiceWaveform.snapshot()

    fun enqueuePlayback(pcm16le: ByteArray) {
        if (debugDropGatewayPlayback) return // echo test: the injected recording is the only playback
        feedPlayback(pcm16le)
    }

    private fun feedPlayback(pcm16le: ByteArray) {
        // Accept voice while the conversation's session is still opening.
        if (wanted.get() != CaptureMode.FULL) return
        if (micHandedOver) return // nothing plays while another app records
        if (pcm16le.size < 2) return
        val samples = AudioMath.bytesToShorts(pcm16le)
        jitter.offer(samples)
    }

    /** Whether the conversation ([mode]) keeps Velody's own voice out of the microphone: with the call audio mode's
     * echo canceller, fed by the voice track, or because she is heard in headphones only. A Bluetooth loudspeaker
     * has neither. The gateway is told this in `hello`; what the session really has follows once it is open. */
    fun echoReference(mode: CaptureMode): Boolean = mode == CaptureMode.FULL && when (nextRoute) {
        null, AudioRoute.LOUDSPEAKER -> false
        AudioRoute.HEADPHONES -> true
        AudioRoute.HEADSET, AudioRoute.PHONE -> !debugNoAec && cancellerAvailable
    }

    /** What `hello` declares: the reference a conversation would have, whichever mode the phone is in now. The gateway
     * may open the conversation itself (a wake call, a report), so the mode of this moment must not decide it. */
    val declaredEchoReference: Boolean get() = echoReference(CaptureMode.FULL)

    /** Whether the phone's audio mode is being watched for a call taking it and giving it back. */
    internal val hearsAudioModes: Boolean get() = modesHeard

    /** Whether the phone is in the call audio mode for Velody right now (not while a phone call has the audio). */
    internal val inCallMode: Boolean get() = call.on && route?.route?.call == true

    /** Whether the live session really keeps her voice out: its echo canceller was attached for it, or none is needed. */
    val cancelsEcho: Boolean
        get() = sessionActive && sessionDuplex && (echoCanceler != null || route?.route == AudioRoute.HEADPHONES)

    fun flushPlayback() {
        jitter.clear()
    }

    private fun hasMicPermission(): Boolean =
        ContextCompat.checkSelfPermission(appContext, Manifest.permission.RECORD_AUDIO) ==
                PackageManager.PERMISSION_GRANTED

    @SuppressLint("MissingPermission")
    private fun startSession(duplex: Boolean) {
        if (sessionActive) return
        if (!hasMicPermission()) {
            Log.w(TAG, "RECORD_AUDIO not granted; audio session not started")
            return
        }
        try {
            sessionDuplex = duplex
            // One call audio mode for the whole conversation (#90), set before the audio objects are built so
            // the voice-communication source and its echo canceller get the route from the first sample.
            if (duplex && !debugNeverCommunication) call.enter()
            // Without the call audio mode there is no canceller to feed: the microphone is taken unprocessed, and her
            // voice is music to the phone, so it comes out where the music plays and nothing is routed anew.
            val callAudio = duplex && route?.route?.call != false
            val minRec = AudioRecord.getMinBufferSize(
                AudioMath.SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            val recBufferBytes = maxOf(minRec, AudioMath.SAMPLE_RATE * 2 * 2 / 5)
            // Not privacy sensitive: that would keep the microphone from every other app. Velody hands
            // it over to an app that starts recording instead (see recordingWatch).
            val record = AudioRecord.Builder()
                .setAudioSource(if (callAudio) MediaRecorder.AudioSource.VOICE_COMMUNICATION else MediaRecorder.AudioSource.VOICE_RECOGNITION)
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
            if (record.state != AudioRecord.STATE_INITIALIZED) {
                record.release()
                call.leave()
                givenUp()
                Log.e(TAG, "AudioRecord not initialized")
                return
            }
            audioRecord = record
            synchronized(ownSessions) {
                ownSessions.addLast(record.audioSessionId)
                while (ownSessions.size > 8) ownSessions.removeFirst()
            }
            watch()
            if (callAudio) attachEffects(record.audioSessionId)
            record.addOnRoutingChangedListener(routing, thread.handler)
            gate.reset()
            micSmoother.reset()
            voiceSmoother.reset()
            micWaveform.reset()
            voiceWaveform.reset()
            uplink = if (duplex) Uplink(open = route?.route == AudioRoute.LOUDSPEAKER) else null
            sessionActive = true
            tellAudioInUse(always = true)  // what this session's audio really has
            // Each loop goes on only while it is the session's own thread: it is named before it starts.
            Thread({ audioThread("velody-capture") { captureLoop() } }, "velody-capture").also { captureThread = it }.start()

            if (!duplex) return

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
            audioTrack = track
            herVoice = HerVoice(track.bufferSizeInFrames * 1000L / AudioMath.SAMPLE_RATE)
            track.addOnRoutingChangedListener(routing, thread.handler)
            if (debugMute) track.setVolume(0f)
            track.play()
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

    private fun attachEffects(sessionId: Int) {
        try {
            if (!debugNoAec && AcousticEchoCanceler.isAvailable()) {
                // It counts only once it is really switched on: a canceller that cannot be is no reference.
                echoCanceler = AcousticEchoCanceler.create(sessionId)?.takeIf { it.setEnabled(true) == AudioEffect.SUCCESS }
            }
        } catch (e: Exception) {
            Log.w(TAG, "AEC unavailable", e)
        }
        try {
            if (NoiseSuppressor.isAvailable()) {
                noiseSuppressor = NoiseSuppressor.create(sessionId)?.apply { enabled = true }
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
        if (Build.VERSION.SDK_INT >= 31) {
            // Already there: a device change that leaves the route as it is asks nothing of the system.
            val device = target.device?.info ?: return
            if (audioManager.communicationDevice?.type == device.type) return
            communicationDeviceSet = trySetCommunicationDevice(device)
            if (!communicationDeviceSet && target.route == AudioRoute.HEADSET) {
                audioManager.availableCommunicationDevices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
                    ?.let { communicationDeviceSet = trySetCommunicationDevice(it) }
            }
        } else {
            val speaker = target.route == AudioRoute.PHONE
            @Suppress("DEPRECATION")
            if (audioManager.isSpeakerphoneOn != speaker) {
                audioManager.isSpeakerphoneOn = speaker
                communicationDeviceSet = true
            }
        }
    }

    private fun trySetCommunicationDevice(device: AudioDeviceInfo): Boolean = try {
        audioManager.setCommunicationDevice(device)
    } catch (e: Exception) {
        Log.w(TAG, "setCommunicationDevice failed", e)
        false
    }

    private fun restoreAudio() {
        if (!callModeSet) return
        callModeSet = false
        Log.d(TAG, "call audio mode off")
        // Always back to a normal phone: a mode saved while another app (a ringing call) had the audio would be
        // put back over it otherwise.
        if (Build.VERSION.SDK_INT >= 31) {
            if (communicationDeviceSet) {
                try {
                    audioManager.clearCommunicationDevice()
                } catch (_: Exception) {
                }
            }
        } else {
            @Suppress("DEPRECATION")
            try {
                audioManager.isSpeakerphoneOn = false
            } catch (_: Exception) {
            }
        }
        communicationDeviceSet = false
        try {
            audioManager.mode = AudioManager.MODE_NORMAL
        } catch (_: Exception) {
        }
    }

    private fun stopSession(tell: Boolean = true, keepVoice: Boolean = false) {
        if (!sessionActive && audioRecord == null && audioTrack == null) return
        sessionActive = false
        val rec = audioRecord
        val track = audioTrack
        try {
            rec?.stop()
        } catch (_: Exception) {
        }
        try {
            track?.pause()
            track?.flush()
        } catch (_: Exception) {
        }
        if (!keepVoice && (sessionDuplex || captureMode == CaptureMode.OFF)) jitter.clear()
        jitter.wake()
        joinThread(captureThread)
        joinThread(playbackThread)
        captureThread = null
        playbackThread = null

        releaseEffect(echoCanceler)
        releaseEffect(noiseSuppressor)
        echoCanceler = null
        noiseSuppressor = null
        try {
            rec?.release()
        } catch (_: Exception) {
        }
        try {
            track?.stop()
            track?.release()
        } catch (_: Exception) {
        }
        audioRecord = null
        audioTrack = null
        uplink = null
        herVoice = null
        call.leave()
        toldAudio = null
        if (tell) listener?.onAudioInUse(AudioInUse(cancelsEcho = false))
        sessionDuplex = false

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

    @SuppressLint("MissingPermission")
    private fun captureLoop() {
        val buf = ShortArray(AudioMath.SAMPLE_RATE / 10) // 100 ms reads
        var chunker = AudioMath.Chunker()
        var lastMode: CaptureMode? = null
        try {
            if (debugCapture == null) audioRecord?.startRecording()
        } catch (e: Exception) {
            Log.e(TAG, "startRecording failed", e)
            return
        }
        try {
            // A restarted session owns the new thread; an old one that was still blocked exits here.
            while (sessionActive && captureMode != CaptureMode.OFF && Thread.currentThread() === captureThread) {
                val mode = captureMode
                if (mode != lastMode) {
                    chunker = AudioMath.Chunker()
                    if (mode == CaptureMode.GATED) gate.reset()
                    lastMode = mode
                }
                val source = debugCapture
                val n = if (source != null) {
                    val block = source()
                    if (block == null || block.isEmpty()) 0 else minOf(block.size, buf.size).also { System.arraycopy(block, 0, buf, 0, it) }
                } else try {
                    audioRecord?.read(buf, 0, buf.size) ?: -1
                } catch (_: Exception) {
                    -1
                }
                if (n <= 0) {
                    if (n < 0) break else continue
                }
                val level = micSmoother.next(AudioMath.dbLevel(AudioMath.rms(buf, 0, n)))
                micLevel = level
                micWaveform.push(level)
                emitLevels()

                val l = listener
                when (mode) {
                    CaptureMode.FULL -> {
                        val end = System.nanoTime() / 1_000_000
                        val hers = herVoice?.sounds(end - n * 1000L / AudioMath.SAMPLE_RATE, end) == true
                        uplink?.push(buf, n, musicLoudness(), hers) { samples, count ->
                            chunker.push(samples, 0, count) { chunk -> l?.onCapture(chunk) }
                        }
                    }
                    CaptureMode.GATED -> {
                        val frames = gate.process(buf, 0, n)
                        for (frame in frames) chunker.push(frame) { chunk -> l?.onCapture(chunk) }
                    }

                    CaptureMode.OFF -> Unit
                }
            }
        } catch (e: Exception) {
            Log.e(TAG, "capture loop failed", e)
        }
    }

    private fun playbackLoop() {
        val out = ShortArray(AudioMath.SAMPLE_RATE * 2 / 50) // 40 ms writes
        try {
            while (sessionActive && Thread.currentThread() === playbackThread) {
                val n = jitter.poll(out, waitMs = 10L)
                if (!sessionActive) break
                if (n <= 0) {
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
                    audioTrack?.write(out, 0, n)
                } catch (_: Exception) {
                }
                if (rms > HerVoice.VOICED_RMS) herVoice?.played(System.nanoTime() / 1_000_000)
            }
        } catch (e: Exception) {
            Log.e(TAG, "playback loop failed", e)
        }
    }

    private fun emitLevels() {
        listener?.onLevels(micLevel, micWaveform.snapshot(), voiceLevel, voiceWaveform.snapshot())
    }

    init {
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
