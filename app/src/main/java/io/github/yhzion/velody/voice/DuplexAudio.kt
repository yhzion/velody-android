package io.github.yhzion.velody.voice

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioRecordingConfiguration
import android.media.AudioTrack
import android.media.MediaRecorder
import android.os.SystemClock
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.util.Log
import androidx.core.content.ContextCompat
import java.util.concurrent.TimeUnit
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
 * their own threads.
 */
class DuplexAudio(private val context: Context) {
    interface Listener {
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

    @Volatile
    private var captureMode = CaptureMode.OFF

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

    @Volatile
    private var commDeadline = 0L
    private var echoCanceler: AcousticEchoCanceler? = null
    private var noiseSuppressor: NoiseSuppressor? = null
    private var captureThread: Thread? = null
    private var playbackThread: Thread? = null
    private var savedAudioMode = AudioManager.MODE_NORMAL
    private var savedSpeakerphone = false
    private var communicationDeviceSet = false
    private var communicationOn = false
    private var holdCommunication = false
    @Volatile
    private var lastPlayedAt = 0L

    /** The remote conversation is on (a reply or report is being spoken): its voice plays even while the microphone stays closed. */
    @Volatile
    private var playbackActive = false
    @Volatile
    private var playbackOnlyTrack: AudioTrack? = null
    @Volatile
    private var playbackOnlyThread: Thread? = null

    @Volatile
    private var sessionDuplex = false

    /** Another app (a voice keyboard such as Typeless) has the microphone; see [recordingWatch]. */
    @Volatile
    private var micHandedOver = false
    private var watching = false

    @Volatile
    private var silenceThread: Thread? = null
    private val ownSessions = ArrayDeque<Int>()
    private val main = Handler(Looper.getMainLooper())
    private val takeMicBack = Runnable { resumeAfterHandover() }

    /**
     * Velody hands the microphone over when another app starts recording. A voice keyboard such as
     * Typeless gives up when another app records or the audio mode is a call, so going quiet is not
     * enough: Velody releases its capture and the voice-communication mode, and takes the microphone
     * back [HANDOVER_GRACE_MS] after the other app is done. A keyboard that gave up on its first try
     * works on the next tap within that time. Wake-word listeners record all the time and are ignored.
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

    @Synchronized
    private fun onRecordings(configs: List<AudioRecordingConfiguration>) {
        val other = otherRecorder(configs)
        if (other != null) {
            main.removeCallbacks(takeMicBack)
            if (micHandedOver || captureMode == CaptureMode.OFF) return
            micHandedOver = true
            Log.i(TAG, "microphone handed to another app (source ${other.clientAudioSource}, mode $captureMode)")
            stopSessionLocked()
            if (captureMode == CaptureMode.FULL) startSilence()
        } else if (micHandedOver) {
            main.removeCallbacks(takeMicBack)
            main.postDelayed(takeMicBack, HANDOVER_GRACE_MS)
        }
    }

    @Synchronized
    private fun resumeAfterHandover() {
        if (!micHandedOver) return
        if (otherRecorder(audioManager.activeRecordingConfigurations) != null) return // its stop calls back
        micHandedOver = false
        stopSilence()
        Log.i(TAG, "microphone back (mode $captureMode)")
        if (captureMode != CaptureMode.OFF) startSessionLocked(captureMode == CaptureMode.FULL)
    }

    private fun watch() {
        if (watching) return
        watching = true
        audioManager.registerAudioRecordingCallback(recordingWatch, main)
    }

    private fun endHandover() {
        micHandedOver = false
        main.removeCallbacks(takeMicBack)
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
        silenceThread = Thread({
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
        }, "velody-silence").apply { start() }
    }

    private fun stopSilence() {
        val t = silenceThread ?: return
        silenceThread = null
        t.interrupt()
    }

    /**
     * OFF releases the microphone and keeps it closed. FULL (a conversation the person started by
     * tapping or long-pressing the orb) opens it with echo cancellation and Velody's voice track.
     * The microphone is never held while Velody is idle.
     */
    @Synchronized
    fun setCaptureMode(mode: CaptureMode) {
        if (mode == captureMode) return
        val previous = captureMode
        captureMode = mode
        if (micHandedOver && mode != CaptureMode.OFF) {
            // Another app has the microphone: the new mode starts when Velody takes it back.
            if (mode == CaptureMode.FULL) startSilence() else stopSilence()
            syncPlaybackOnlyLocked()
            Log.d(TAG, "capture mode $previous -> $mode while the microphone is handed over")
            return
        }
        val duplex = mode == CaptureMode.FULL
        when {
            mode == CaptureMode.OFF -> {
                endHandover()
                stopSessionLocked()
            }
            !sessionActive -> startSessionLocked(duplex)
            sessionDuplex != duplex -> {
                stopSessionLocked()
                startSessionLocked(duplex)
            }
        }
        syncPlaybackOnlyLocked()
        Log.d(TAG, "capture mode $previous -> $mode (active=$sessionActive, duplex=$sessionDuplex)")
    }

    fun micWave(): FloatArray = micWaveform.snapshot()
    fun voiceWave(): FloatArray = voiceWaveform.snapshot()

    fun enqueuePlayback(pcm16le: ByteArray) {
        if (debugDropGatewayPlayback) return // echo test: the injected recording is the only playback
        if (!playbackActive) return // an idle phone keeps its speaker for other apps
        feedPlayback(pcm16le)
    }

    private fun feedPlayback(pcm16le: ByteArray) {
        if (pcm16le.size < 2) return
        if (captureMode != CaptureMode.FULL) {
            // The microphone is closed (a report or announcement from idle): the output-only track plays the voice.
            jitter.offer(AudioMath.bytesToShorts(pcm16le))
            return
        }
        if (micHandedOver) return // nothing plays while another app records
        val samples = AudioMath.bytesToShorts(pcm16le)
        if (AudioMath.rms(samples, 0, samples.size) > SPEECH_RMS) {
            // The gateway streams silence between answers too: only audible voice needs the call mode.
            lastPlayedAt = SystemClock.elapsedRealtime()
            if (!debugNeverCommunication) {
                if (!communicationOn) commDeadline = lastPlayedAt + 900L
                enterCommunication()
            }
        }
        jitter.offer(samples)
    }

    /**
     * The call audio mode, which gives echo cancellation and call routing, is held only while Velody
     * speaks. A voice keyboard such as Typeless refuses to record in that mode ("communication is in
     * progress"), so while Velody listens the phone stays in its normal mode and such an app can
     * start, at which point Velody hands the microphone over (see [recordingWatch]).
     */
    @Synchronized
    private fun enterCommunication() {
        if (!sessionDuplex || communicationOn) return
        communicationOn = true
        savedAudioMode = audioManager.mode
        @Suppress("DEPRECATION")
        savedSpeakerphone = audioManager.isSpeakerphoneOn
        audioManager.mode = AudioManager.MODE_IN_COMMUNICATION
        routeAudio()
        Log.d(TAG, "communication mode on")
    }

    @Synchronized
    private fun leaveCommunication() {
        // A headset keeps the call mode (and its SCO/route) for the whole conversation; switching it
        // off would tear the headset down and capture from the phone while listening. On the phone's
        // own speaker the mode is held only while Velody speaks, so a voice keyboard can record.
        if (holdCommunication || debugAlwaysCommunication) return
        if (!communicationOn) return
        communicationOn = false
        restoreAudio()
        Log.d(TAG, "communication mode off")
    }

    /**
     * Whether the remote conversation is on. While it is, the remote's voice is played: through the duplex session
     * when the microphone is open, and through an output-only track while the microphone is closed (a report or an
     * announcement from idle).
     */
    @Synchronized
    fun setPlaybackActive(active: Boolean) {
        if (playbackActive == active) return
        playbackActive = active
        if (!active && !sessionActive) jitter.clear()
        syncPlaybackOnlyLocked()
    }

    /** An output-only track plays the remote's voice while no duplex session is open. */
    private fun syncPlaybackOnlyLocked() {
        if (sessionActive || captureMode == CaptureMode.FULL) {
            stopPlaybackOnlyLocked()
        } else if (playbackActive) {
            startPlaybackOnlyLocked()
        } else {
            stopPlaybackOnlyLocked()
        }
    }

    private fun startPlaybackOnlyLocked() {
        if (playbackOnlyTrack != null) return
        try {
            val minTrack = AudioTrack.getMinBufferSize(
                AudioMath.SAMPLE_RATE,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            val track = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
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
            if (debugMute) track.setVolume(0f)
            track.play()
            playbackOnlyTrack = track
            playbackOnlyThread =
                Thread({ audioThread("velody-playback-only") { playbackOnlyLoop() } }, "velody-playback-only").apply { start() }
        } catch (e: Exception) {
            Log.e(TAG, "playback session start failed", e)
            stopPlaybackOnlyLocked()
        }
    }

    private fun stopPlaybackOnlyLocked() {
        val track = playbackOnlyTrack
        val thread = playbackOnlyThread
        playbackOnlyTrack = null
        playbackOnlyThread = null
        if (track == null && thread == null) return
        try {
            track?.pause()
            track?.flush()
        } catch (_: Exception) {
        }
        jitter.wake()
        if (thread != null && thread !== Thread.currentThread()) joinThread(thread)
        try {
            track?.stop()
            track?.release()
        } catch (_: Exception) {
        }
        voiceLevel = 0f
        voiceSmoother.reset()
        voiceWaveform.reset()
        emitLevels()
    }

    private fun playbackOnlyLoop() {
        val out = ShortArray(AudioMath.SAMPLE_RATE * 2 / 50) // 40 ms writes
        val thread = Thread.currentThread()
        try {
            while (playbackOnlyThread === thread && playbackOnlyTrack != null) {
                val n = jitter.poll(out, waitMs = 10L)
                if (n <= 0) {
                    if (voiceLevel > 0f) {
                        val decayed = voiceSmoother.next(0f)
                        voiceLevel = if (decayed < 0.01f) 0f else decayed
                        if (voiceLevel == 0f) voiceSmoother.reset()
                        emitLevels()
                    }
                    continue
                }
                val level = voiceSmoother.next(AudioMath.dbLevel(AudioMath.rms(out, 0, n)))
                voiceLevel = level
                voiceWaveform.push(level)
                emitLevels()
                debugPlaybackTap?.invoke(out, n)
                try {
                    playbackOnlyTrack?.write(out, 0, n)
                } catch (_: Exception) {
                }
            }
        } catch (e: Exception) {
            Log.e(TAG, "playback loop failed", e)
        }
    }

    fun flushPlayback() {
        jitter.clear()
    }

    @Synchronized
    fun release() {
        captureMode = CaptureMode.OFF
        playbackActive = false
        endHandover()
        stopSessionLocked()
        stopPlaybackOnlyLocked()
    }

    private fun hasMicPermission(): Boolean =
        ContextCompat.checkSelfPermission(appContext, Manifest.permission.RECORD_AUDIO) ==
                PackageManager.PERMISSION_GRANTED

    @SuppressLint("MissingPermission")
    private fun startSessionLocked(duplex: Boolean) {
        if (sessionActive) return
        if (!hasMicPermission()) {
            Log.w(TAG, "RECORD_AUDIO not granted; audio session not started")
            return
        }
        try {
            stopPlaybackOnlyLocked()
            sessionDuplex = duplex
            // On a headset the call mode and its route stay for the whole conversation, as before,
            // so they are set before the audio objects are built. On the speaker it is entered when
            // Velody starts speaking (see enterCommunication).
            if (duplex) {
                holdCommunication = hasHeadsetTarget() || debugAlwaysCommunication
                if (holdCommunication) enterCommunication()
            }
            val minRec = AudioRecord.getMinBufferSize(
                AudioMath.SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            val recBufferBytes = maxOf(minRec, AudioMath.SAMPLE_RATE * 2 * 2 / 5)
            // Not privacy sensitive: that would keep the microphone from every other app. Velody hands
            // it over to an app that starts recording instead (see recordingWatch).
            val record = AudioRecord.Builder()
                .setAudioSource(if (duplex) MediaRecorder.AudioSource.VOICE_COMMUNICATION else MediaRecorder.AudioSource.VOICE_RECOGNITION)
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
                if (duplex) leaveCommunication()
                captureMode = CaptureMode.OFF
                Log.e(TAG, "AudioRecord not initialized")
                syncPlaybackOnlyLocked()
                return
            }
            audioRecord = record
            synchronized(ownSessions) {
                ownSessions.addLast(record.audioSessionId)
                while (ownSessions.size > 8) ownSessions.removeFirst()
            }
            watch()
            if (duplex) attachEffects(record.audioSessionId)
            micSmoother.reset()
            voiceSmoother.reset()
            micWaveform.reset()
            voiceWaveform.reset()
            sessionActive = true
            captureThread =
                Thread({ audioThread("velody-capture") { captureLoop() } }, "velody-capture").apply { start() }

            if (!duplex) return

            val minTrack = AudioTrack.getMinBufferSize(
                AudioMath.SAMPLE_RATE,
                AudioFormat.CHANNEL_OUT_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            val track = AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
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
            if (debugMute) track.setVolume(0f)
            track.play()
            playbackThread =
                Thread({ audioThread("velody-playback") { playbackLoop() } }, "velody-playback").apply { start() }
        } catch (e: Exception) {
            Log.e(TAG, "audio session start failed", e)
            captureMode = CaptureMode.OFF
            stopSessionLocked()
        }
    }

    private fun attachEffects(sessionId: Int) {
        try {
            if (!debugNoAec && AcousticEchoCanceler.isAvailable()) {
                echoCanceler = AcousticEchoCanceler.create(sessionId)?.apply { enabled = true }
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

    private fun hasHeadsetTarget(): Boolean {
        val devices = try {
            audioManager.availableCommunicationDevices
        } catch (_: Exception) {
            emptyList()
        }
        return devices.any {
            it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO ||
                it.type == AudioDeviceInfo.TYPE_BLE_HEADSET ||
                it.type == AudioDeviceInfo.TYPE_WIRED_HEADSET ||
                it.type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES ||
                it.type == AudioDeviceInfo.TYPE_USB_HEADSET
        }
    }

    @SuppressLint("MissingPermission")
    private fun routeAudio() {
        val headsetTypes = setOf(
            AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
            AudioDeviceInfo.TYPE_WIRED_HEADSET,
            AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
            AudioDeviceInfo.TYPE_USB_HEADSET,
        )
        if (Build.VERSION.SDK_INT >= 31) {
            val devices = try {
                audioManager.availableCommunicationDevices
            } catch (_: Exception) {
                emptyList()
            }
            val preferredTypes = listOf(
                AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
                AudioDeviceInfo.TYPE_BLE_HEADSET,
                AudioDeviceInfo.TYPE_WIRED_HEADSET,
                AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
                AudioDeviceInfo.TYPE_USB_HEADSET,
            )
            val headset = preferredTypes.firstNotNullOfOrNull { type -> devices.firstOrNull { it.type == type } }
            val speaker = devices.firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER }
            val target = headset ?: speaker
            if (target != null) {
                communicationDeviceSet = trySetCommunicationDevice(target)
                if (!communicationDeviceSet && headset != null && speaker != null) {
                    communicationDeviceSet = trySetCommunicationDevice(speaker)
                }
            }
        } else {
            @Suppress("DEPRECATION")
            val outputs = try {
                audioManager.getDevices(AudioManager.GET_DEVICES_OUTPUTS).toList()
            } catch (_: Exception) {
                emptyList()
            }
            val hasHeadset = outputs.any { it.type in headsetTypes }
            @Suppress("DEPRECATION")
            audioManager.isSpeakerphoneOn = !hasHeadset
            communicationDeviceSet = true
        }
    }

    private fun trySetCommunicationDevice(device: AudioDeviceInfo): Boolean = try {
        audioManager.setCommunicationDevice(device)
    } catch (e: Exception) {
        Log.w(TAG, "setCommunicationDevice failed", e)
        false
    }

    private fun restoreAudio() {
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
                audioManager.isSpeakerphoneOn = savedSpeakerphone
            } catch (_: Exception) {
            }
        }
        communicationDeviceSet = false
        try {
            audioManager.mode = savedAudioMode
        } catch (_: Exception) {
        }
    }

    @Synchronized
    private fun stopSessionLocked() {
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
        if (sessionDuplex || captureMode == CaptureMode.OFF) jitter.clear()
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
        if (sessionDuplex) {
            holdCommunication = false
            leaveCommunication()
        }
        sessionDuplex = false

        micLevel = 0f
        voiceLevel = 0f
        micSmoother.reset()
        voiceSmoother.reset()
        micWaveform.reset()
        voiceWaveform.reset()
        emitLevels()
        syncPlaybackOnlyLocked()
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
                    CaptureMode.FULL -> chunker.push(buf, 0, n) { chunk -> l?.onCapture(chunk) }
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
                // The system applies the call mode a few hundred ms after it is set; echo cancellation
                // only covers playback started once it is in effect, so hold the first frames until then.
                if (communicationOn && audioManager.mode != AudioManager.MODE_IN_COMMUNICATION &&
                    SystemClock.elapsedRealtime() < commDeadline
                ) {
                    Thread.sleep(10)
                    continue
                }
                val n = jitter.poll(out, waitMs = 10L)
                if (!sessionActive) break
                if (n <= 0) {
                    if (voiceLevel > 0f) {
                        val decayed = voiceSmoother.next(0f)
                        voiceLevel = if (decayed < 0.01f) 0f else decayed
                        if (voiceLevel == 0f) voiceSmoother.reset()
                        emitLevels()
                    }
                    // Poll stops playback on an underrun and can keep one trailing frame queued,
                    // so "not started" is the silence signal rather than an empty backlog.
                    if (communicationOn && !jitter.isStarted() &&
                        SystemClock.elapsedRealtime() - lastPlayedAt > 1_200L
                    ) leaveCommunication()
                    continue
                }
                val rms = AudioMath.rms(out, 0, n)
                if (rms > SPEECH_RMS) lastPlayedAt = SystemClock.elapsedRealtime()
                val level = voiceSmoother.next(AudioMath.dbLevel(rms))
                voiceLevel = level
                voiceWaveform.push(level)
                emitLevels()
                debugPlaybackTap?.invoke(out, n)
                try {
                    audioTrack?.write(out, 0, n)
                } catch (_: Exception) {
                }
            }
        } catch (e: Exception) {
            Log.e(TAG, "playback loop failed", e)
        }
    }

    private fun emitLevels() {
        listener?.onLevels(micLevel, micWaveform.snapshot(), voiceLevel, voiceWaveform.snapshot())
    }

    companion object {
        private const val TAG = "DuplexAudio"
        /** MediaRecorder.AudioSource.HOTWORD, a system API: always-on wake-word listeners record with it. */
        private const val HOTWORD_SOURCE = 1999

        /** How long Velody waits after another app stops recording before it takes the microphone back. */
        private const val HANDOVER_GRACE_MS = 8_000L
        /** Playback RMS above which a frame counts as Velody's voice rather than streamed silence. */
        private const val SPEECH_RMS = 0.01f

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

        /** Echo-test switches (debug builds only): drop the gateway's own playback frames, hold the
         * call audio mode for the whole conversation, or disable echo cancellation. */
        @Volatile
        var debugDropGatewayPlayback: Boolean = false

        @Volatile
        var debugAlwaysCommunication: Boolean = false

        @Volatile
        var debugNoAec: Boolean = false

        @Volatile
        var debugNeverCommunication: Boolean = false
    }
}
