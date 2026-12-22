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
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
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
    private val voiceSmoother = AudioMath.LevelSmoother()
    private val micWaveform = AudioMath.WaveformHistory()
    private val voiceWaveform = AudioMath.WaveformHistory()

    /** Another app has the microphone now: this stream let go of it and opens it again when that app is done. */
    @Volatile
    private var yielded = false
    private val recordingThread = HandlerThread("velody-mic-watch").apply { start() }
    private val recordingHandler = Handler(recordingThread.looper)
    private val recordingCallback = object : AudioManager.AudioRecordingCallback() {
        override fun onRecordingConfigChanged(configurations: List<AudioRecordingConfiguration>) {
            onRecordings(configurations)
        }
    }

    init {
        // Android silences a recording that another app takes the microphone from; watching the recordings lets this
        // stream release the microphone, so a dictation app can use it while a conversation is on.
        try {
            audioManager.registerAudioRecordingCallback(recordingCallback, recordingHandler)
        } catch (e: Exception) {
            Log.w(TAG, "microphone watch not registered", e)
        }
    }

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

    private var echoCanceler: AcousticEchoCanceler? = null
    private var noiseSuppressor: NoiseSuppressor? = null
    private var captureThread: Thread? = null
    private var playbackThread: Thread? = null
    private var savedAudioMode = AudioManager.MODE_NORMAL
    private var savedSpeakerphone = false
    private var communicationDeviceSet = false

    @Volatile
    private var sessionDuplex = false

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
        val duplex = mode == CaptureMode.FULL
        when {
            mode == CaptureMode.OFF -> {
                yielded = false
                stopSessionLocked()
            }
            !sessionActive -> startSessionLocked(duplex)
            sessionDuplex != duplex -> {
                stopSessionLocked()
                startSessionLocked(duplex)
            }
        }
        Log.d(TAG, "capture mode $previous -> $mode (active=$sessionActive, duplex=$sessionDuplex)")
    }

    fun micWave(): FloatArray = micWaveform.snapshot()
    fun voiceWave(): FloatArray = voiceWaveform.snapshot()

    fun enqueuePlayback(pcm16le: ByteArray) {
        // Voice for a conversation is played; an idle phone keeps its speaker for other apps.
        if (captureMode != CaptureMode.FULL) return
        if (pcm16le.size < 2) return
        jitter.offer(AudioMath.bytesToShorts(pcm16le))
    }

    fun flushPlayback() {
        jitter.clear()
    }

    @Synchronized
    fun release() {
        captureMode = CaptureMode.OFF
        stopSessionLocked()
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
            sessionDuplex = duplex
            if (duplex) {
                savedAudioMode = audioManager.mode
                @Suppress("DEPRECATION")
                savedSpeakerphone = audioManager.isSpeakerphoneOn
                audioManager.mode = AudioManager.MODE_IN_COMMUNICATION
                routeAudio()
            }

            val minRec = AudioRecord.getMinBufferSize(
                AudioMath.SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
            )
            val recBufferBytes = maxOf(minRec, AudioMath.SAMPLE_RATE * 2 * 2 / 5)
            val record = AudioRecord(
                if (duplex) MediaRecorder.AudioSource.VOICE_COMMUNICATION else MediaRecorder.AudioSource.VOICE_RECOGNITION,
                AudioMath.SAMPLE_RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT,
                recBufferBytes,
            )
            if (record.state != AudioRecord.STATE_INITIALIZED) {
                record.release()
                if (duplex) restoreAudio()
                captureMode = CaptureMode.OFF
                Log.e(TAG, "AudioRecord not initialized")
                return
            }
            audioRecord = record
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
            if (AcousticEchoCanceler.isAvailable()) {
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
        if (sessionDuplex) restoreAudio()
        sessionDuplex = false

        micLevel = 0f
        voiceLevel = 0f
        micSmoother.reset()
        voiceSmoother.reset()
        micWaveform.reset()
        voiceWaveform.reset()
        emitLevels()
    }

    /**
     * Watches who records. Another app holding the microphone (a dictation keyboard, say) silences this stream:
     * the stream then releases the microphone until no app records, and opens it again for the conversation that
     * is still on. A silence with no other recording app beside it (a privacy switch, a call) leaves the stream
     * where it is, so the stream is not stopped and started again on every change.
     */
    @Synchronized
    private fun onRecordings(configurations: List<AudioRecordingConfiguration>) {
        if (captureMode == CaptureMode.OFF) {
            yielded = false
            return
        }
        val mine = audioRecord?.audioSessionId
        val ours = if (mine == null) null else configurations.firstOrNull { it.clientAudioSessionId == mine }
        val other = configurations.any { it.clientAudioSessionId != mine }
        if (ours?.isClientSilenced == true && other) {
            if (!yielded) {
                yielded = true
                Log.d(TAG, "microphone yielded to another app")
                stopSessionLocked()
            }
            return
        }
        if (yielded && configurations.isEmpty()) {
            yielded = false
            Log.d(TAG, "microphone open again after another app")
            if (!sessionActive) startSessionLocked(captureMode == CaptureMode.FULL)
        }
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
                val level = voiceSmoother.next(AudioMath.dbLevel(AudioMath.rms(out, 0, n)))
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
    }
}
