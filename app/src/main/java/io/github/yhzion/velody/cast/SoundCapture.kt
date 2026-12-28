package io.github.yhzion.velody.cast

import android.annotation.SuppressLint
import android.media.*
import android.media.projection.MediaProjection
import android.os.Process
import java.nio.ByteBuffer

internal fun ByteBuffer.bytes() = ByteArray(remaining()).also { get(it) }

/** The capture record never opens a microphone. Only our media mixes into the stereo stream. */
internal class SoundCapture(
    private val projection: MediaProjection,
    private val send: (Kind, Long, ByteArray) -> Boolean,
    private val failed: (Exception) -> Unit,
) {
    @Volatile private var stopped = false
    @Volatile private var repeatConfig = true
    private val thread = Thread(::run, "cast-sound")
    fun start() = thread.start()
    fun config() { repeatConfig = true }
    fun stop() { stopped = true }

    @SuppressLint("MissingPermission")
    private fun run() {
        var record: AudioRecord? = null
        var codec: MediaCodec? = null
        try {
            val capture = AudioPlaybackCaptureConfiguration.Builder(projection)
                .addMatchingUid(Process.myUid()).addMatchingUsage(AudioAttributes.USAGE_MEDIA).build()
            val format = AudioFormat.Builder()
                .setSampleRate(48000).setChannelMask(AudioFormat.CHANNEL_IN_STEREO)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT).build()
            record = AudioRecord.Builder().setAudioFormat(format)
                .setBufferSizeInBytes(40960).setAudioPlaybackCaptureConfig(capture).build()
            codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_AAC)
            codec.configure(MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_AAC, 48000, 2).apply {
                setInteger(MediaFormat.KEY_BIT_RATE, 128000)
                setInteger(MediaFormat.KEY_AAC_PROFILE, MediaCodecInfo.CodecProfileLevel.AACObjectLC)
            }, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            codec.start()
            record.startRecording()
            check(record.recordingState == AudioRecord.RECORDSTATE_RECORDING)
            val info = MediaCodec.BufferInfo()
            val timestamp = AudioTimestamp()
            var config: ByteArray? = null
            var position = 0L
            var base = nowUs()
            var stamped = false
            var last = -1L
            while (!stopped) {
                val input = codec.dequeueInputBuffer(5000)
                if (input >= 0) {
                    val buffer = checkNotNull(codec.getInputBuffer(input))
                    val n = record.read(buffer, minOf(4096, buffer.capacity()), AudioRecord.READ_BLOCKING)
                    check(n > 0 && n % 4 == 0) { "audio capture $n" }
                    if (!stamped && record.getTimestamp(timestamp, AudioTimestamp.TIMEBASE_MONOTONIC) == AudioRecord.SUCCESS) {
                        base = timestamp.nanoTime / 1000 - timestamp.framePosition * 1000000 / 48000
                        stamped = true
                    }
                    last = maxOf(last + 1, base + position * 1000000 / 48000)
                    codec.queueInputBuffer(input, 0, n, last, 0)
                    position += n / 4
                }
                while (true) {
                    val out = codec.dequeueOutputBuffer(info, 0)
                    if (out == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                        config = checkNotNull(codec.outputFormat.getByteBuffer("csd-0")).bytes()
                        repeatConfig = true
                        continue
                    }
                    if (out < 0) break
                    if (info.size > 0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0) {
                        if (repeatConfig && config != null) {
                            repeatConfig = false
                            if (!send(Kind.AUDIO_CONFIG, info.presentationTimeUs, config)) repeatConfig = true  // refused: it goes before the next
                        }
                        send(Kind.AUDIO, info.presentationTimeUs, checkNotNull(codec.getOutputBuffer(out)).bytes())
                    }
                    codec.releaseOutputBuffer(out, false)
                }
            }
        } catch (e: Exception) {
            if (!stopped) failed(e)
        } finally {
            record?.release()
            codec?.release()
        }
    }
}
