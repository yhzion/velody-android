package io.github.yhzion.velody.samples

import android.Manifest
import android.annotation.SuppressLint
import android.app.AlertDialog
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Color
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.AtomicFile
import android.util.Log
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import io.github.yhzion.velody.VelodyRuntime
import io.github.yhzion.velody.voice.AudioMath
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.WakeState
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.sqrt

/** What he says next, and how. */
internal class Line(val text: String, val how: String = "평소처럼")

private val calls = listOf("평소처럼", "평소처럼", "조금 빠르게", "평소처럼", "천천히", "평소처럼", "작은 소리로", "평소처럼", "조금 크게", "평소처럼")
    .map { Line("하이 벨로디", it) }

/**
 * One uninterrupted recording: [lead] seconds to take his place, then every line for [speak] seconds and a [rest].
 * The times are counted in samples, so a recording can be cut into its lines without any marks.
 */
internal enum class Take(val title: String, val place: String, val lead: Int, val speak: Int, val rest: Int, val lines: List<Line>) {
    HAND("Call · in your hand", "폰을 평소처럼 손에 들고, 얼굴에서 30cm쯤 떨어뜨리세요.", 5, 3, 1, calls),
    DESK("Call · 1 m away", "폰을 책상에 두고, 1m쯤 떨어져 앉으세요.\n팔을 뻗어 닿지 않을 만큼입니다.", 8, 3, 1, calls),
    ROOM("Call · 2 m away", "폰을 세워 두고, 2m쯤 떨어져 서세요.\n큰 걸음으로 세 걸음입니다.", 10, 3, 1, calls),
    SIMILAR("Similar words", "폰을 다시 손에 드세요.\n비슷하지만 다른 말입니다. 화면에 나온 그대로 읽으세요.", 5, 3, 1,
        listOf("하이 멜로디", "벨로디야", "하이 벨로", "안녕 벨로디", "하이 멜로디", "나의 벨로디", "하이 벨로리", "벨로디", "하이 멜로디", "하이 발레리").map { Line(it) }),
    READING("Sentences", "폰을 손에 들거나 책상에 두고, 편한 자세로 앉으세요.\n옆 사람에게 말하듯이 읽으세요.", 5, 6, 1,
        listOf(
            "오늘은 아침부터 비가 와서 우산을 챙겼습니다.",
            "하이라이트 영상은 저녁에 같이 봅시다.",
            "멜로디가 좋아서 하루 종일 그 노래만 들었어요.",
            "벨 소리가 들리면 문을 열어 주세요.",
            "내일 오후 세 시에 회의가 있습니다.",
            "하이킹하기 좋은 날씨네요.",
            "라디오에서 오래된 노래가 나오고 있어요.",
            "집에 가는 길에 우유하고 빵을 사 왔어요.",
            "어제 본 영화는 생각보다 재미있었습니다.",
            "하얀 벨벳 의자에 잠깐 앉았습니다.",
            "커피 한 잔 마시고 다시 시작합시다.",
            "이 문장까지 읽으면 거의 다 끝났습니다.",
        ).map { Line(it) }),
    QUIET("Quiet room", "폰을 책상에 두세요.\n15초 동안 아무 말도 하지 마세요. 방의 소리만 담습니다.", 3, 15, 0, listOf(Line("쉿", "말하지 마세요")));

    val samples get() = (lead + lines.size * (speak + rest)) * AudioMath.SAMPLE_RATE

    /** [line] is -1 while he takes his place; [left] whole seconds remain of this moment. */
    class Moment(val line: Int, val speaking: Boolean, val left: Int)

    fun at(sample: Int): Moment {
        val second = sample / AudioMath.SAMPLE_RATE
        if (second < lead) return Moment(-1, false, lead - second)
        val line = minOf((second - lead) / (speak + rest), lines.lastIndex)
        val into = second - lead - line * (speak + rest)
        return if (into < speak) Moment(line, true, speak - into) else Moment(line, false, speak + rest - into)
    }

    /** In how many lines something stands out of the room: he learns at once that he was too far away or too late. */
    fun heard(pcm: ShortArray): Int {
        val block = AudioMath.SAMPLE_RATE / 10
        val levels = List(pcm.size / block) { b ->
            sqrt((b * block until (b + 1) * block).sumOf { pcm[it].toDouble() * pcm[it] } / block)
        }
        val room = levels.sorted()[levels.size / 10]
        return lines.indices.count { i ->
            val from = (lead + i * (speak + rest)) * 10
            levels.subList(from, from + (speak + rest) * 10).max() > maxOf(LEAST_RMS, room * 3)
        }
    }

    fun file(context: Context) = File(folder(context), "${name.lowercase()}.wav")

    companion object {
        private const val LEAST_RMS = 100.0 // quieter than this is no speech to the wake detector either

        fun folder(context: Context) = File(context.noBackupFilesDir, "samples")
    }
}

internal fun wav(pcm: ShortArray): ByteArray {
    val rate = AudioMath.SAMPLE_RATE
    val out = ByteBuffer.allocate(44 + pcm.size * 2).order(ByteOrder.LITTLE_ENDIAN)
    out.put("RIFF".toByteArray()).putInt(36 + pcm.size * 2).put("WAVEfmt ".toByteArray()).putInt(16)
    out.putShort(1).putShort(1).putInt(rate).putInt(rate * 2).putShort(2).putShort(16)
    out.put("data".toByteArray()).putInt(pcm.size * 2)
    out.asShortBuffer().put(pcm)
    return out.array()
}

/** Records one take as wake standby hears it: same source, rate and microphone. Everything stays in memory until it is whole. */
internal class SampleRecorder(
    private val context: Context,
    private val take: Take,
    private val progress: (Int) -> Unit,
    private val done: (ShortArray?) -> Unit,
) {
    private val main = Handler(Looper.getMainLooper())
    @Volatile private var wanted = true

    fun start() = Thread({ run() }, "velody-samples").start()

    /** Neither callback comes after this. */
    fun stop() {
        wanted = false
    }

    private fun run() {
        val pcm = ShortArray(take.samples)
        val audio = context.getSystemService(AudioManager::class.java)
        var record: AudioRecord? = null
        val whole = try {
            record = open()
            record.startRecording()
            check(record.recordingState == AudioRecord.RECORDSTATE_RECORDING)
            var count = 0
            while (wanted && count < pcm.size) {
                val read = record.read(pcm, count, minOf(AudioMath.SAMPLE_RATE / 10, pcm.size - count))
                check(read > 0) { "read $read" }
                val session = record.audioSessionId
                check(audio.activeRecordingConfigurations.none { it.clientAudioSessionId == session && it.isClientSilenced }) {
                    "another app has the microphone"
                }
                count += read
                val now = count
                main.post { if (wanted) progress(now) }
            }
            true
        } catch (e: RuntimeException) {
            Log.w("Samples", "recording failed", e)
            false
        } finally {
            record?.release()
        }
        main.post { if (wanted) done(pcm.takeIf { whole }) }
    }

    @SuppressLint("MissingPermission") // asked for before; a refusal is a failed recording
    private fun open(): AudioRecord {
        val rate = AudioMath.SAMPLE_RATE
        val least = AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val record = AudioRecord.Builder()
            .setAudioSource(MediaRecorder.AudioSource.VOICE_RECOGNITION)
            .setAudioFormat(AudioFormat.Builder().setSampleRate(rate).setChannelMask(AudioFormat.CHANNEL_IN_MONO)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
            .setBufferSizeInBytes(maxOf(least, rate * 2 * 2 / 5))
            .setPrivacySensitive(false)
            .build()
        context.getSystemService(AudioManager::class.java).getDevices(AudioManager.GET_DEVICES_INPUTS)
            .firstOrNull { it.type == AudioDeviceInfo.TYPE_BUILTIN_MIC }?.let { record.preferredDevice = it }
        return record
    }
}

/**
 * Debug builds only: guides him through the recordings by which wake word detectors are compared on his real voice.
 * It records after a tap and while it is in front. Nothing is sent; the files leave the phone only over adb.
 */
class SamplesActivity : ComponentActivity() {
    private var take = Take.HAND
    private var recorder: SampleRecorder? = null
    private var message = ""

    private lateinit var screen: View
    private lateinit var step: TextView
    private lateinit var small: TextView
    private lateinit var big: TextView
    private lateinit var note: TextView
    private lateinit var go: Button
    private lateinit var back: Button
    private lateinit var next: Button
    private lateinit var clear: Button

    private val permission = registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) record() else say("마이크 권한이 있어야 녹음할 수 있습니다.")
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val gap = (resources.displayMetrics.density * 20).toInt()
        fun text(size: Float) = TextView(this).apply {
            textSize = size
            gravity = Gravity.CENTER
            setTextColor(Color.WHITE)
            setPadding(0, gap / 2, 0, gap / 2)
        }
        step = text(18f)
        small = text(24f)
        big = text(52f)
        note = text(18f)
        go = Button(this).apply { textSize = 24f; setOnClickListener { if (recorder != null) cancel() else ask() } }
        back = Button(this).apply { text = "Back"; setOnClickListener { move(-1) } }
        next = Button(this).apply { text = "Next"; setOnClickListener { move(1) } }
        clear = Button(this).apply { text = "Delete all recordings"; setOnClickListener { confirmClear() } }
        val steps = LinearLayout(this).apply {
            gravity = Gravity.CENTER
            addView(back)
            addView(next)
        }
        val column = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
            for (view in listOf(step, small, big, note, go, steps, clear)) {
                addView(view, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
            }
        }
        screen = ScrollView(this).apply {
            isFillViewport = true
            addView(column)
        }
        ViewCompat.setOnApplyWindowInsetsListener(screen) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            view.setPadding(bars.left + gap, bars.top + gap, bars.right + gap, bars.bottom + gap)
            insets
        }
        setContentView(screen)
        take = Take.entries.firstOrNull { !it.file(this).exists() } ?: Take.HAND
        show()
    }

    override fun onPause() {
        if (recorder != null) cancel()
        super.onPause()
    }

    private fun ask() {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) record()
        else permission.launch(Manifest.permission.RECORD_AUDIO)
    }

    private fun record() {
        // One of them at a time: what he says here is no call and no conversation.
        VelodyRuntime.instance?.let { if (it.ui.value.mode != Mode.IDLE || it.ui.value.wake != WakeState.OFF) it.mute() }
        message = ""
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        recorder = SampleRecorder(applicationContext, take, ::prompt, ::finished).also { it.start() }
        show()
        prompt(0)
    }

    private fun cancel() {
        release()
        say("멈췄습니다. 이번 녹음은 저장하지 않았습니다.")
    }

    private fun release() {
        recorder?.stop()
        recorder = null
        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
    }

    private fun finished(pcm: ShortArray?) {
        release()
        if (pcm == null) return say("녹음하지 못했습니다. 다른 앱이 마이크를 쓰고 있지 않은지 확인하고 다시 눌러 주세요.")
        if (!store(pcm)) return say("저장하지 못했습니다. 다시 녹음해 주세요.")
        val heard = take.heard(pcm)
        if (take != Take.QUIET && heard < take.lines.size) {
            return say("저장했습니다. 다만 ${take.lines.size}개 중 ${heard}개만 또렷하게 들렸습니다. 다시 녹음하시면 더 좋습니다.")
        }
        val missing = Take.entries.firstOrNull { !it.file(this).exists() }
            ?: return say("모두 끝났습니다. 고맙습니다.\n대화창에 녹음이 끝났다고 알려 주세요.")
        take = missing
        say("저장했습니다. 다음 단계입니다.")
    }

    private fun store(pcm: ShortArray): Boolean {
        Take.folder(this).mkdirs()
        val file = AtomicFile(take.file(this))
        return try {
            val out = file.startWrite()
            try {
                out.write(wav(pcm))
                file.finishWrite(out)
                true
            } catch (_: IOException) {
                file.failWrite(out)
                false
            }
        } catch (_: IOException) {
            false
        }
    }

    private fun move(by: Int) {
        take = Take.entries[take.ordinal + by]
        say("")
    }

    private fun confirmClear() {
        AlertDialog.Builder(this).setMessage("녹음을 모두 지울까요?")
            .setPositiveButton("Delete") { _, _ ->
                Take.folder(this).deleteRecursively()
                take = Take.HAND
                say("모두 지웠습니다.")
            }
            .setNegativeButton("Cancel", null).show()
    }

    private fun say(text: String) {
        message = text
        show()
    }

    /** The guide of a step, before and after its recording. */
    private fun show() {
        val recording = recorder != null
        val kept = take.file(this).exists()
        step.text = getString(io.github.yhzion.velody.R.string.samples_step, take.ordinal + 1, Take.entries.size, take.title)
        go.text = if (recording) "Stop" else if (kept) "Record again" else "Start"
        back.isEnabled = take.ordinal > 0
        next.isEnabled = take.ordinal < Take.entries.lastIndex
        for (view in listOf(back, next, clear)) view.visibility = if (recording) View.INVISIBLE else View.VISIBLE
        clear.isEnabled = Take.entries.any { it.file(this).exists() }
        if (recording) return
        screen.setBackgroundColor(RESTING)
        small.text = take.place
        big.text = if (take == Take.QUIET) "" else take.lines.first().text
        big.textSize = sizeOf(take)
        note.text = listOf(
            message,
            if (kept) "✓ 이 단계는 녹음되어 있습니다." else "",
            if (take == Take.QUIET) "" else "초록색일 때 읽고, 어두워지면 쉬세요. ${take.lines.size}번 나옵니다.",
        ).filter { it.isNotEmpty() }.joinToString("\n\n")
    }

    /** What he does now; large and in one colour, to be read from across the room. */
    private fun prompt(samples: Int) {
        val now = take.at(minOf(samples, take.samples - 1))
        screen.setBackgroundColor(if (now.speaking) SPEAKING else RESTING)
        big.textSize = sizeOf(take)
        if (now.line < 0) {
            small.text = take.place
            big.text = now.left.toString()
            note.text = "자리를 잡으세요."
            return
        }
        val line = take.lines[now.line]
        small.text = if (now.speaking) line.how else "쉬세요"
        big.text = if (now.speaking) line.text else take.lines.getOrNull(now.line + 1)?.text ?: "끝"
        note.text = if (take == Take.QUIET) now.left.toString() else "${now.line + 1} / ${take.lines.size}"
    }

    private fun sizeOf(take: Take) = if (take == Take.READING) 38f else 60f

    private companion object {
        val SPEAKING = Color.rgb(0x0E, 0x6B, 0x3A)
        val RESTING = Color.rgb(0x10, 0x14, 0x26)
    }
}
