package io.github.yhzion.velody.voice

import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Random
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import java.util.concurrent.Future

// How well is the call recognised in voices the built-in data does not know, before and after teaching them?
// Compile with WakeDetector.kt and OwnVoice.kt. Arguments: wake-ko.bin, the noise level (15 is a quiet room, 60 a
// loud one) and eSpeak NG variants without a `breath` setting that BuildWake.kt does not use. Synthetic speech varies
// only in speed and pitch, so real voices will do worse.
private const val CALL = "하이 벨로디"
private val near = listOf("헤이 벨로디", "하이 멜로디", "하이 벨로리", "하이 벨로", "하이 벨로이드", "벨로디", "하이 벨로디아", "안녕 벨로디",
    "아이 벨로디", "벨로디야", "나의 벨로디")
private val other = listOf("오늘 날씨 어때", "지금 몇 시야", "서울 가는 버스", "음악 틀어 줘", "다시 얘기해 줘", "하이 빅스비", "하이 시리",
    "오케이 구글", "취소해 줘", "비가 와요", "아침 알람", "하이 친구들")
private val lesson = listOf(165 to 45, 175 to 52, 185 to 48, 170 to 55, 180 to 42)

private fun say(text: String, variant: String, rate: Int, pitch: Int): ShortArray {
    val stages = ProcessBuilder.startPipeline(listOf(
        ProcessBuilder("espeak-ng", "-v", "ko+$variant", "-s", "$rate", "-p", "$pitch", "--stdout", text),
        ProcessBuilder("sox", "-D", "-t", "wav", "-", "-c", "1", "-r", "24000", "-b", "16", "-t", "s16", "-"),
    ).onEach { it.redirectError(ProcessBuilder.Redirect.DISCARD) })
    val bytes = stages.last().inputStream.use { it.readBytes() }
    check(stages.all { it.waitFor() == 0 } && bytes.isNotEmpty()) { "$variant cannot say $text" }
    val input = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer()
    return ShortArray(input.remaining()).also { input.get(it) }
}

private fun room(speech: ShortArray, noise: Int, seed: Long): ShortArray {
    val random = Random(seed)
    val clip = ShortArray(24_000) + speech + ShortArray(12_000)
    for (i in clip.indices) clip[i] = (clip[i] * 0.6 + random.nextGaussian() * noise).toInt().coerceIn(-32768, 32767).toShort()
    return clip
}

private inline fun reads(clip: ShortArray, use: (ShortArray) -> Unit) {
    for (start in clip.indices step 2400) use(clip.copyOfRange(start, minOf(start + 2400, clip.size)))
}

private fun WakeDetector.hears(clip: ShortArray): Boolean {
    reset()
    var hit = false
    reads(clip) { if (accept(it, it.size)) hit = true }
    return hit
}

fun main(args: Array<String>) {
    val data = File(args[0]).readBytes()
    val noise = args[1].toInt()
    val voices = args.drop(2)
    val random = Random(7)
    val pool = Executors.newFixedThreadPool(Runtime.getRuntime().availableProcessors())
    fun clip(text: String, voice: String, rate: Int, pitch: Int): Future<ShortArray> {
        val seed = random.nextLong()
        return pool.submit(Callable { room(say(text, voice, rate, pitch), noise, seed) })
    }
    val spoken = voices.associateWith { voice ->
        lesson.map { (rate, pitch) -> clip(CALL, voice, rate, pitch) } to mapOf(
            "call" to listOf(150, 162, 172, 182, 195, 208).flatMap { rate -> listOf(40, 58).map { clip(CALL, voice, rate, it) } },
            "similar" to near.flatMap { text -> listOf(160 to 46, 178 to 50, 192 to 54).map { (r, p) -> clip(text, voice, r, p) } },
            "other" to other.flatMap { text -> listOf(165 to 47, 185 to 53).map { (r, p) -> clip(text, voice, r, p) } },
        )
    }
    val accepted = sortedMapOf<String, IntArray>()
    val refused = mutableListOf<String>()
    for ((voice, clips) in spoken) {
        val plain = WakeDetector.load(data)
        val teaching = OwnVoice.Lesson(WakeDetector.load(data))
        var done = false
        for (call in clips.first) reads(call.get()) { if (teaching.hear(it, it.size) == OwnVoice.Lesson.Heard.DONE) done = true }
        if (!done) refused.add(voice)
        val taught = WakeDetector.load(data).also { if (done) it.own = OwnVoice.read(teaching.result().toBytes()) }
        for ((kind, list) in clips.second) for (future in list) {
            val count = accepted.getOrPut(kind) { IntArray(3) }
            count[0]++
            if (plain.hears(future.get())) count[1]++
            if (taught.hears(future.get())) count[2]++
        }
    }
    pool.shutdown()
    println("${voices.size} voices, noise $noise; lesson not finished: $refused")
    for ((kind, n) in accepted) println("%-8s built-in %4d/%d (%.1f %%), taught %4d/%d (%.1f %%)"
        .format(kind, n[1], n[0], 100.0 * n[1] / n[0], n[2], n[0], 100.0 * n[2] / n[0]))
}
