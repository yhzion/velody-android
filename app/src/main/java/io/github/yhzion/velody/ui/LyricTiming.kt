package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.LyricLine

/** One word of a lyric line, the moment it enters (ms after the line starts) and whether it carries the line. */
data class LyricWord(val text: String, val atMs: Long, val stressed: Boolean)

/** How the words of a song move in. Every song gets one, so no two songs look the same. */
enum class LyricMotion { RISE, POP, SLIDE, FLIP }

fun lyricMotionFor(trackId: String): LyricMotion =
    LyricMotion.entries[Math.floorMod(trackId.hashCode(), LyricMotion.entries.size)]

/**
 * The words of line [index], each entering in turn over the first part of the line so they land
 * about when they are sung. Longer words take longer; the longest word of a multi-word line is stressed.
 */
fun lyricWords(lyrics: List<LyricLine>, index: Int, maxSpreadMs: Long = 2_400L): List<LyricWord> {
    val line = lyrics.getOrNull(index) ?: return emptyList()
    val words = line.text.split(' ').filter { it.isNotBlank() }
    if (words.isEmpty()) return emptyList()
    val lineMs = (lyrics.getOrNull(index + 1)?.timeMs ?: (line.timeMs + 4_000L)) - line.timeMs
    val spread = (lineMs * 6 / 10).coerceIn(0L, maxSpreadMs)
    val letters = words.sumOf { it.length }
    val stressed = if (words.size > 1) words.indices.maxBy { words[it].length } else -1
    var before = 0
    return words.mapIndexed { i, word ->
        val at = spread * before / letters
        before += word.length
        LyricWord(word, at, i == stressed)
    }
}

/** Entry progress 0..1 of a word [elapsedMs] after it is due, easing out. */
fun wordEntrance(elapsedMs: Long, durationMs: Long = 420L): Float {
    if (elapsedMs <= 0L) return 0f
    if (elapsedMs >= durationMs) return 1f
    val rest = 1f - elapsedMs.toFloat() / durationMs
    return 1f - rest * rest * rest
}
