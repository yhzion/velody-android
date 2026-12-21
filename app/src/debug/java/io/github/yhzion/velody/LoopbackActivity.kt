package io.github.yhzion.velody

import android.content.Intent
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
 * Feeds a 24 kHz 16-bit mono WAV to the app in place of the microphone, starts (or wakes) a
 * conversation on the real controller and records what the voice track plays. The track is muted
 * so nothing is heard on the device. Both files live in the app's files dir (push with run-as).
 *
 *   run-as io.github.yhzion.velody.debug sh -c 'cat > files/in.wav'  < in.wav
 *   am start -S -n io.github.yhzion.velody.debug/io.github.yhzion.velody.LoopbackActivity \
 *     --es host HOST --es token TOKEN --es mic_file in.wav --es play_out out.pcm \
 *     --es mode tap|continuous|idle --el lead_ms 6000 --el run_ms 30000
 *   run-as io.github.yhzion.velody.debug cat files/out.pcm > out.pcm
 */
class LoopbackActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val extra = intent.extras
        val controller = VelodyRuntime.controller(applicationContext)
        DuplexAudio.debugMute = extra?.getBoolean("mute", true) ?: true
        extra?.getString("mic_file")?.let { name ->
            File(filesDir, name).takeIf { it.isFile }?.let { file ->
                DuplexAudio.debugCapture = WavMicSource(readWav(file), extra.getLong("lead_ms", 6000L) ?: 6000L)
            }
        }
        extra?.getString("play_out")?.let { name -> DuplexAudio.debugPlaybackTap = PcmFileTap(File(filesDir, name)) }
        val host = extra?.getString("host").orEmpty()
        val token = extra?.getString("token").orEmpty()
        if (host.isNotBlank() && token.isNotBlank()) {
            controller.updateSettings(controller.ui.value.settings.copy(serverHost = host, token = token))
        }
        val mode = extra?.getString("mode") ?: "tap"
        val runMs = extra?.getLong("run_ms", 30000L) ?: 30000L
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        thread(name = "loopback") {
            val deadline = SystemClock.elapsedRealtime() + 20_000
            while (controller.ui.value.connection != Connection.ONLINE && SystemClock.elapsedRealtime() < deadline) {
                SystemClock.sleep(200)
            }
            SystemClock.sleep(1500)
            when (mode) {
                "tap" -> controller.onOrbTap()
                "continuous" -> controller.onOrbLongPress()
            }
            SystemClock.sleep(runMs)
            when (mode) {
                "tap" -> controller.onOrbTap()
                "continuous" -> controller.onOrbTap()
            }
            SystemClock.sleep(2500)
            (DuplexAudio.debugPlaybackTap as? PcmFileTap)?.close()
            DuplexAudio.debugPlaybackTap = null
            android.util.Log.i("Loopback", "done mode=$mode connection=${controller.ui.value.connection}")
        }
    }

    private fun readWav(file: File): ShortArray {
        val data = file.readBytes()
        require(data.size > 44 && String(data, 0, 4) == "RIFF" && String(data, 8, 4) == "WAVE") { "not a WAV file" }
        var pos = 12
        var samples: ShortArray? = null
        while (pos + 8 <= data.size) {
            val id = String(data, pos, 4)
            val size = java.nio.ByteBuffer.wrap(data, pos + 4, 4).order(java.nio.ByteOrder.LITTLE_ENDIAN).int
            if (id == "fmt ") {
                val rate = java.nio.ByteBuffer.wrap(data, pos + 12, 4).order(java.nio.ByteOrder.LITTLE_ENDIAN).int
                val channels = java.nio.ByteBuffer.wrap(data, pos + 10, 2).order(java.nio.ByteOrder.LITTLE_ENDIAN).short.toInt()
                require(rate == 24_000 && channels == 1) { "need 24 kHz mono WAV, got $rate Hz / $channels ch" }
            } else if (id == "data") {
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
 * (the audio session restarts when the phone switches between wake listening and a conversation).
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
