package io.github.yhzion.velody

import android.annotation.SuppressLint
import android.content.Intent
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Bundle
import android.os.SystemClock
import androidx.activity.ComponentActivity
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.DuplexAudio
import java.io.File
import java.io.FileOutputStream
import kotlin.concurrent.thread

/**
 * Debug-build only: end-to-end loopback test of the phone's voice path.
 *
 * Feeds a 24 kHz 16-bit mono WAV to the app in place of the microphone, holds the screen until the
 * recording is over (tap) or unmutes the microphone (continuous) for a conversation on the real
 * controller, and records what the voice track plays. The track is muted so nothing is heard on the
 * device. Both files live in the app's files dir (push with run-as).
 *
 *   run-as io.github.yhzion.velody.debug sh -c 'cat > files/in.wav'  < in.wav
 *   am start -S -n io.github.yhzion.velody.debug/io.github.yhzion.velody.LoopbackActivity \
 *     --es host HOST --es token TOKEN --es mic_file in.wav --es play_out out.pcm \
 *     --es mode tap|continuous --el lead_ms 6000 --el run_ms 30000 \
 *     --el other_at_ms 4000 --el other_ms 5000
 *   run-as io.github.yhzion.velody.debug cat files/out.pcm > out.pcm
 *
 * Without mic_file the real microphone is used. other_at_ms/other_ms record with a second
 * AudioRecord for other_ms, other_at_ms after the conversation starts, standing in for another app
 * (a voice keyboard such as Typeless) taking the microphone; Velody logs the handover as DuplexAudio.
 */
class LoopbackActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val extra = intent.extras
        val mode = extra?.getString("mode") ?: "tap"
        val host = extra?.getString("host").orEmpty()
        val token = extra?.getString("token").orEmpty()
        if (mode == "resident") {
            require(host.matches(Regex("127\\.0\\.0\\.1:[0-9]{4,5}")) && token.isNotBlank())
            require(extra?.getString("mic_file") == "in.wav" && extra.getString("say_file") == null)
            require(VelodyRuntime.instance == null)
        }
        DuplexAudio.debugMute = extra?.getBoolean("mute", true) ?: true
        DuplexAudio.debugNoAec = extra?.getBoolean("no_aec", false) ?: false
        DuplexAudio.debugNeverCommunication = extra?.getBoolean("never_comm", false) ?: false
        DuplexAudio.debugDropGatewayPlayback = extra?.getString("say_file") != null
        val leadMs = extra?.getLong("lead_ms", 6000L) ?: 6000L
        var holdMs = 5000L
        extra?.getString("mic_file")?.let { name ->
            File(filesDir, name).takeIf { it.isFile }?.let { file ->
                val samples = readWav(file)
                holdMs = leadMs + samples.size / 24 + 500
                DuplexAudio.debugCapture = WavMicSource(samples, leadMs)
            }
        }
        extra?.getString("play_out")?.let { name -> DuplexAudio.debugPlaybackTap = PcmFileTap(File(filesDir, name)) }
        if (mode == "resident") {
            require(DuplexAudio.debugCapture != null)
            getSharedPreferences(io.github.yhzion.velody.voice.VoiceController.PREFS, MODE_PRIVATE).edit()
                .putString("server_host", host).putString("token", token).apply()
        }
        val controller = VelodyRuntime.controller(applicationContext)
        if (host.isNotBlank() && token.isNotBlank()) {
            controller.updateSettings(controller.ui.value.settings.copy(serverHost = host, token = token))
        }
        val runMs = extra?.getLong("run_ms", 30000L) ?: 30000L
        val otherAtMs = extra?.getLong("other_at_ms", -1L) ?: -1L
        val otherMs = extra?.getLong("other_ms", 5000L) ?: 5000L
        val sayFile = extra?.getString("say_file")
        val sayAtMs = extra?.getLong("say_at_ms", -1L) ?: -1L
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        if (mode == "resident") {
            // Start explicitly from the visible settings UI; the fixture never toggles the microphone.
            finish()
            return
        }
        thread(name = "loopback") {
            val deadline = SystemClock.elapsedRealtime() + 20_000
            while (controller.ui.value.connection != Connection.ONLINE && SystemClock.elapsedRealtime() < deadline) {
                SystemClock.sleep(200)
            }
            SystemClock.sleep(1500)
            when (mode) {
                "tap" -> {
                    controller.onHold()
                    thread(name = "loopback-hold") { SystemClock.sleep(holdMs); controller.onRelease() }
                }
                "continuous" -> controller.toggleMute()
            }
            if (otherAtMs >= 0) thread(name = "loopback-other") { SystemClock.sleep(otherAtMs); recordAsAnotherApp(otherMs) }
            if (sayFile != null && sayAtMs >= 0) {
                thread(name = "loopback-say") {
                    SystemClock.sleep(sayAtMs)
                    File(filesDir, sayFile).takeIf { it.isFile }?.let { playAsVelody(readWav(it)) }
                }
            }
            SystemClock.sleep(runMs)
            when (mode) {
                "tap" -> controller.onOrbTap()
                "continuous" -> controller.toggleMute()
            }
            SystemClock.sleep(2500)
            (DuplexAudio.debugPlaybackTap as? PcmFileTap)?.close()
            DuplexAudio.debugPlaybackTap = null
            android.util.Log.i("Loopback", "done mode=$mode connection=${controller.ui.value.connection}")
        }

    }
    /** Pushes a recording through the gateway's playback path as if Velody were saying it. */
    private fun playAsVelody(samples: ShortArray) {
        val chunk = 1920 // 80 ms at 24 kHz
        var i = 0
        while (i < samples.size) {
            val n = minOf(chunk, samples.size - i)
            val buf = java.nio.ByteBuffer.allocate(n * 2).order(java.nio.ByteOrder.LITTLE_ENDIAN)
            for (k in i until i + n) buf.putShort(samples[k])
            DuplexAudio.debugPlayback(buf.array())
            i += n
            SystemClock.sleep(80)
        }
    }

    @SuppressLint("MissingPermission")
    private fun recordAsAnotherApp(durationMs: Long) {
        val mode = (getSystemService(AUDIO_SERVICE) as android.media.AudioManager).mode
        android.util.Log.i("Loopback", "other recorder start mode=$mode")
        if (mode == android.media.AudioManager.MODE_IN_COMMUNICATION) {
            // Typeless refuses to record in this mode ("communication is in progress").
            android.util.Log.i("Loopback", "other recorder blocked")
            return
        }
        val rate = 16000
        val size = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val record = AudioRecord(MediaRecorder.AudioSource.MIC, rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, size)
        android.util.Log.i("Loopback", "other recorder recording session=${record.audioSessionId}")
        record.startRecording()
        val buf = ShortArray(size / 2)
        val end = SystemClock.elapsedRealtime() + durationMs
        while (SystemClock.elapsedRealtime() < end) record.read(buf, 0, buf.size)
        record.stop()
        record.release()
        android.util.Log.i("Loopback", "other recorder stop")
    }

    private fun readWav(file: File): ShortArray {
        val data = file.readBytes()
        require(data.size > 44 && String(data, 0, 4) == "RIFF" && String(data, 8, 4) == "WAVE") { "not a WAV file" }
        var pos = 12
        var samples: ShortArray? = null
        var pcm = false
        while (pos + 8 <= data.size) {
            val id = String(data, pos, 4)
            val size = java.nio.ByteBuffer.wrap(data, pos + 4, 4).order(java.nio.ByteOrder.LITTLE_ENDIAN).int
            require(size in 0..(data.size - pos - 8))
            if (id == "fmt ") {
                require(size >= 16)
                val format = java.nio.ByteBuffer.wrap(data).order(java.nio.ByteOrder.LITTLE_ENDIAN)
                pcm = format.getShort(pos + 8).toInt() == 1 && format.getShort(pos + 22).toInt() == 16
                val rate = java.nio.ByteBuffer.wrap(data, pos + 12, 4).order(java.nio.ByteOrder.LITTLE_ENDIAN).int
                val channels = java.nio.ByteBuffer.wrap(data, pos + 10, 2).order(java.nio.ByteOrder.LITTLE_ENDIAN).short.toInt()
                require(rate == 24_000 && channels == 1) { "need 24 kHz mono WAV, got $rate Hz / $channels ch" }
            } else if (id == "data") {
                require(pcm && size > 0 && size % 2 == 0)
                val buffer = java.nio.ByteBuffer.wrap(data, pos + 8, size).order(java.nio.ByteOrder.LITTLE_ENDIAN)
                val out = ShortArray(size / 2)
                for (i in out.indices) out[i] = buffer.short
                samples = out
            }
            pos += 8 + size + (size and 1)
        }
        return requireNotNull(samples) { "WAV has no data chunk" }
    }
}

/**
 * Plays a recording into the capture path in real time: [leadMs] of silence, the recording, then silence.
 * The block is chosen from the clock, so it stays right even when the capture thread is restarted
 * (the audio session restarts when a headset comes or goes).
 */
class WavMicSource(private val samples: ShortArray, leadMs: Long) : () -> ShortArray? {
    private val block = 2400 // 100 ms at 24 kHz
    private val start = SystemClock.elapsedRealtime() + leadMs
    private val silence = ShortArray(block)

    override fun invoke(): ShortArray {
        val index = ((SystemClock.elapsedRealtime() - start) / 100).toInt() // negative during the lead
        val until = start + (index + 1) * 100 // this block's 100 ms slot ends here
        val wait = until - SystemClock.elapsedRealtime()
        if (wait > 0) SystemClock.sleep(wait)
        if (index < 0) return silence
        val offset = index * block
        if (offset >= samples.size) return silence
        val out = ShortArray(block)
        val take = minOf(block, samples.size - offset)
        System.arraycopy(samples, offset, out, 0, take)
        return out
    }
}

/** Appends everything the voice track plays (PCM16 mono 24 kHz) to a file. */
class PcmFileTap(private val file: File) : (ShortArray, Int) -> Unit {
    private val out = FileOutputStream(file)
    private val bytes = ByteArray(1920 * 2)

    override fun invoke(samples: ShortArray, n: Int) {
        for (i in 0 until n) {
            bytes[i * 2] = (samples[i].toInt() and 0xFF).toByte()
            bytes[i * 2 + 1] = ((samples[i].toInt() shr 8) and 0xFF).toByte()
        }
        out.write(bytes, 0, n * 2)
    }

    fun close() = out.close()
}
