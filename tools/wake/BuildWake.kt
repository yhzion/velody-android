package io.github.yhzion.velody.voice

import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder

// Compile this file and WakeDetector.kt together. Run from the repository root with an empty
// output directory as the only argument. eSpeak NG 1.52 and SoX produce synthetic speech only.
// Avoid voices with a `breath` setting: their noise is seeded by the clock and the output changes.
private fun speech(text: String, variant: String, rate: Int, pitch: Int): ByteArray {
    val commands = listOf(
        ProcessBuilder("espeak-ng", "-v", "ko$variant", "-s", "$rate", "-p", "$pitch", "--stdout", text),
        ProcessBuilder("sox", "-D", "-t", "wav", "-", "-c", "1", "-r", "24000", "-b", "16", "-t", "s16", "-"),
    )
    val stages = ProcessBuilder.startPipeline(commands.onEach { it.redirectError(ProcessBuilder.Redirect.INHERIT) })
    val pcm = stages.last().inputStream.use { it.readBytes() }
    check(stages.all { it.waitFor() == 0 } && pcm.isNotEmpty() && pcm.size % 2 == 0)
    return pcm
}

private fun ByteArray.samples(): ShortArray {
    val input = ByteBuffer.wrap(this).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer()
    return ShortArray(input.remaining()).also { input.get(it) }
}

fun main(args: Array<String>) {
    val dest = File(args.single())
    require(dest.mkdirs() || dest.listFiles()?.isEmpty() == true)
    val call = "하이 벨로디"
    val near = listOf("헤이 벨로디", "하이 멜로디", "하이 벨로리", "하이 벨로", "하이 벨로이드", "벨로디", "하이 벨로디아")
    val confusers = near + listOf("안녕 벨로디", "하이", "멜로디", "벨로디야", "나의 벨로디", "하이 벨", "아이 벨로디",
        "하이 벨로니", "하이 빅스비", "하이 시리", "하이 구글", "하이 친구들", "하이 베이비")
    val positives = mutableListOf<ShortArray>()
    val negatives = sortedMapOf<String, ShortArray>()
    val voices = listOf("", "+belinda", "+m3", "+m2", "+linda", "+m7", "+f1", "+m4", "+steph")
    for ((i, voice) in voices.withIndex()) {
        for (rate in listOf(140, 177, 215)) positives.add(speech(call, voice, rate, 50).samples())
        for ((j, text) in confusers.withIndex()) for (rate in listOf(148, 188)) {
            negatives["$i-$j-$rate"] = speech(text, voice, rate, 50).samples()
        }
    }
    val data = WakeDetector.compile(positives, negatives.values.toList())
    File(dest, "wake-ko.bin").writeBytes(data)
    for ((name, phrase) in mapOf("call" to call, "near" to "하이 멜로디", "other" to "지금 몇 시야")) {
        File(dest, "$name.pcm").writeBytes(speech(phrase, "", 156, 40))
    }

    val detector = WakeDetector.load(data)
    val examples = listOf(call) + near + listOf("오늘 날씨 어때", "지금 몇 시야", "서울 가는 버스", "음악 틀어 줘", "집으로 길 안내해 줘",
        "다시 얘기해 줘", "그만", "아니 취소", "하이", "안녕 벨로디", "하이 빅스비", "하이 시리", "아침이야", "오케이 구글", "벨로디야",
        "안녕", "서울은 흐림", "하이 웰컴", "취소해 줘", "비가 와요", "기차표를 찾아 줘", "아침 알람", "하이 벨로니")
    val trials = listOf(Triple("+f4",164,39), Triple("+m5",179,48), Triple("+anika",175,54), Triple("+m1",165,40),
        Triple("",182,53), Triple("+m3",188,58), Triple("+shelby",177,45), Triple("+m2",161,45), Triple("+m6",184,41), Triple("+f1",192,51))
    // Only voices and phrases that were not used above say anything about other people.
    val missed = mutableListOf<String>()
    var falseStarts = 0
    var newFalseStarts = 0
    for ((voice, rate, pitch) in trials) for (text in examples) {
        detector.reset()
        val clip = ShortArray(173) + speech(text, voice, rate, pitch).samples() + ShortArray(12_000)
        val chunk = ShortArray(2113)
        var hits = 0
        for (offset in clip.indices step chunk.size) {
            val size = minOf(chunk.size, clip.size - offset)
            clip.copyInto(chunk, 0, offset, offset + size)
            if (detector.accept(chunk, size)) hits++
        }
        if (text == call) { if (hits != 1) missed.add(voice) }
        else {
            falseStarts += hits
            if (voice !in voices && text !in confusers) newFalseStarts += hits
        }
    }
    val (known, new) = trials.map { it.first }.partition { it in voices }
    println("Calls recognised: new voices ${new.count { it !in missed }}/${new.size}, trained voices ${known.count { it !in missed }}/${known.size}; missed $missed")
    println("False activations: $falseStarts/${trials.size * (examples.size - 1)}, " +
        "of these with new voice and new phrase $newFalseStarts/${new.size * examples.count { it != call && it !in confusers }}")
}
