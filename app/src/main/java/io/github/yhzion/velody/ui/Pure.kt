package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.Block
import io.github.yhzion.velody.voice.LyricLine
import io.github.yhzion.velody.voice.Settings
import java.util.Locale
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt

// ---- Card progressive reveal timeline ----

const val CARD_STAGGER_MS = 280L
const val CARD_BLOCK_DURATION_MS = 520L
const val LIST_ITEM_STAGGER_MS = 90L
const val LIST_ITEM_DURATION_MS = 320L

/** Number of blocks that have started revealing at [elapsedMs]; block i starts at i * [staggerMs]. */
data class LineChartLabels(val start: String, val range: String, val end: String)

private fun chartNumber(value: Double, fractional: Boolean): String =
    if (fractional) String.format(Locale.ROOT, "%.1f", value) else Math.round(value).toString()

/** Labels under a line chart: first point, min/max, last point, each with its value. */
fun lineChartLabels(points: List<Pair<String, Double>>, unit: String?): LineChartLabels {
    if (points.isEmpty()) return LineChartLabels("", "", "")
    val values = points.map { it.second }
    val fractional = values.all { kotlin.math.abs(it) < 10 } && values.any { it != Math.rint(it) } &&
        (values.max() - values.min()) < 5
    val suffix = unit?.takeIf { it.isNotBlank() } ?: ""
    fun at(p: Pair<String, Double>) = "${p.first} ${chartNumber(p.second, fractional)}$suffix".trim()
    val range = "최저 ${chartNumber(values.min(), fractional)} · 최고 ${chartNumber(values.max(), fractional)}"
    return LineChartLabels(at(points.first()), range, at(points.last()))
}

/**
 * Card layout rows: runs of metrics are packed [perRow] to a row (a glanceable grid),
 * every other block keeps a full-width row. Returns block indices in display order.
 */
fun blockRows(blocks: List<Block>, perRow: Int): List<List<Int>> {
    val rows = mutableListOf<List<Int>>()
    var run = mutableListOf<Int>()
    fun flush() {
        if (run.isNotEmpty()) rows += run.chunked(perRow.coerceAtLeast(1))
        run = mutableListOf()
    }
    blocks.forEachIndexed { index, block ->
        if (block is Block.Metric) run += index else {
            flush()
            rows += listOf(index)
        }
    }
    flush()
    return rows
}

fun visibleBlockCount(blockCount: Int, elapsedMs: Long, staggerMs: Long = CARD_STAGGER_MS): Int {
    if (blockCount <= 0 || elapsedMs < 0L) return 0
    if (staggerMs <= 0L) return blockCount
    return (elapsedMs / staggerMs + 1L).coerceAtMost(blockCount.toLong()).toInt()
}

/** 0..1 reveal progress of block [index] at [elapsedMs] since the card appeared. */
fun blockRevealFraction(
    index: Int,
    elapsedMs: Long,
    staggerMs: Long = CARD_STAGGER_MS,
    durationMs: Long = CARD_BLOCK_DURATION_MS,
): Float {
    if (index < 0) return 0f
    val start = index.toLong() * staggerMs.coerceAtLeast(0L)
    if (elapsedMs < start) return 0f
    if (durationMs <= 0L) return 1f
    return ((elapsedMs - start).toFloat() / durationMs.toFloat()).coerceIn(0f, 1f)
}

/** Time until the last block has fully revealed. */
fun totalRevealMs(
    blockCount: Int,
    staggerMs: Long = CARD_STAGGER_MS,
    durationMs: Long = CARD_BLOCK_DURATION_MS,
): Long {
    if (blockCount <= 0) return 0L
    return (blockCount - 1).toLong() * staggerMs.coerceAtLeast(0L) + durationMs.coerceAtLeast(0L)
}

/** Cascading reveal progress for item [itemIndex] of a list block. */
fun listItemRevealFraction(
    itemIndex: Int,
    blockElapsedMs: Long,
    staggerMs: Long = LIST_ITEM_STAGGER_MS,
    durationMs: Long = LIST_ITEM_DURATION_MS,
): Float {
    if (itemIndex < 0) return 0f
    val start = itemIndex.toLong() * staggerMs.coerceAtLeast(0L)
    if (blockElapsedMs < start) return 0f
    if (durationMs <= 0L) return 1f
    return ((blockElapsedMs - start).toFloat() / durationMs.toFloat()).coerceIn(0f, 1f)
}

// ---- Chart interpolation ----

fun interpolateValues(values: List<Double>, progress: Float): List<Double> {
    val p = progress.coerceIn(0f, 1f).toDouble()
    return values.map { it * p }
}

/**
 * Normalized polyline points for a line chart, drawn up to [progress] (0..1).
 * X is spread evenly across the inner width, Y maps the data range to the inner height
 * (minimum at bottom, maximum at top, flat data centered).
 */
fun lineChartPoints(
    values: List<Double>,
    progress: Float,
    width: Float,
    height: Float,
    padding: Float = 0f,
): List<Pair<Float, Float>> {
    if (values.isEmpty() || width <= 0f || height <= 0f) return emptyList()
    val p = progress.coerceIn(0f, 1f)
    if (p <= 0f) return emptyList()
    val pad = padding.coerceIn(0f, min(width, height) / 2f)
    val innerW = (width - 2f * pad).coerceAtLeast(0f)
    val innerH = (height - 2f * pad).coerceAtLeast(0f)
    val minV = values.minOrNull() ?: 0.0
    val maxV = values.maxOrNull() ?: 0.0
    fun point(i: Int): Pair<Float, Float> {
        val x = pad + if (values.size == 1) innerW / 2f else innerW * i.toFloat() / (values.size - 1).toFloat()
        val normalized = if (maxV - minV <= 1e-9) 0.5f else ((values[i] - minV) / (maxV - minV)).toFloat()
        val y = pad + innerH * (1f - normalized)
        return x to y
    }
    if (values.size == 1) return listOf(point(0))
    val scaled = p * (values.size - 1).toFloat()
    val fullSegments = scaled.toInt().coerceAtMost(values.size - 1)
    val result = ArrayList<Pair<Float, Float>>(fullSegments + 2)
    for (i in 0..fullSegments) result.add(point(i))
    val fraction = scaled - fullSegments
    if (fullSegments < values.size - 1 && fraction > 0.0001f) {
        val a = point(fullSegments)
        val b = point(fullSegments + 1)
        result.add(
            (a.first + (b.first - a.first) * fraction) to (a.second + (b.second - a.second) * fraction)
        )
    }
    return result
}

private val COUNT_UP_PATTERN = Regex("^([^0-9+-]*)([+-]?[0-9][0-9,]*(?:\\.[0-9]+)?)(.*)$")

/** Animates the numeric part of a metric string from zero to its final value. */
fun countUpDisplay(value: String, progress: Float): String {
    val p = progress.coerceIn(0f, 1f)
    if (p >= 1f) return value
    val match = COUNT_UP_PATTERN.matchEntire(value) ?: return value
    val prefix = match.groupValues[1]
    val raw = match.groupValues[2]
    val suffix = match.groupValues[3]
    val negative = raw.startsWith("-")
    val unsigned = raw.removePrefix("-").removePrefix("+")
    val decimals = unsigned.substringAfter('.', "").length
    val numeric = unsigned.replace(",", "").toDoubleOrNull() ?: return value
    val scaled = numeric * p
    val formatted = String.format(Locale.US, "%.${decimals}f", scaled)
    val grouped = if (unsigned.contains(',')) groupWithCommas(formatted) else formatted
    val sign = if (negative && scaled > 0.0) "-" else ""
    return prefix + sign + grouped + suffix
}

private fun groupWithCommas(formatted: String): String {
    val parts = formatted.split(".")
    val integer = parts[0].reversed().chunked(3).joinToString(",").reversed()
    return if (parts.size > 1) "$integer.${parts[1]}" else integer
}

// ---- Lyrics ----

/** Index of the last lyric line whose timestamp is <= [positionMs], or -1 before the first line. */
fun lyricLineIndex(lyrics: List<LyricLine>, positionMs: Long): Int {
    var result = -1
    for (i in lyrics.indices) {
        if (lyrics[i].timeMs <= positionMs) result = i
    }
    return result
}

/** 0..1 reveal progress for the characters of line [index] at [positionMs]. */
fun lyricRevealFraction(
    lyrics: List<LyricLine>,
    index: Int,
    positionMs: Long,
    maxRevealMs: Long = 3_000L,
): Float {
    if (index !in lyrics.indices) return 0f
    val start = lyrics[index].timeMs
    if (positionMs <= start) return 0f
    val nextStart = lyrics.getOrNull(index + 1)?.timeMs
    val maxWindow = maxRevealMs.coerceAtLeast(1L)
    val window = if (nextStart != null && nextStart > start) min(nextStart - start, maxWindow) else maxWindow
    return ((positionMs - start).toFloat() / window.toFloat()).coerceIn(0f, 1f)
}

fun revealedCharCount(textLength: Int, fraction: Float): Int {
    if (textLength <= 0) return 0
    return (textLength * fraction.coerceIn(0f, 1f)).toInt().coerceIn(0, textLength)
}

data class LyricFrame(
    val currentIndex: Int,
    val currentText: String,
    val nextText: String?,
    val revealFraction: Float,
    val revealedChars: Int,
)

/** What the kinetic lyric view should show at [positionMs]. Null when the track has no lyrics. */
fun lyricFrame(lyrics: List<LyricLine>, positionMs: Long, maxRevealMs: Long = 3_000L): LyricFrame? {
    if (lyrics.isEmpty()) return null
    val index = lyricLineIndex(lyrics, positionMs)
    if (index < 0) {
        return LyricFrame(-1, "", lyrics.first().text, 0f, 0)
    }
    val reveal = lyricRevealFraction(lyrics, index, positionMs, maxRevealMs)
    val text = lyrics[index].text
    return LyricFrame(
        currentIndex = index,
        currentText = text,
        nextText = lyrics.getOrNull(index + 1)?.text,
        revealFraction = reveal,
        revealedChars = revealedCharCount(text.length, reveal),
    )
}

// ---- Scene particles ----

const val PARTICLE_REFERENCE_AREA: Float = 1080f * 2400f

private fun particleBaseCount(kind: String): Int = when (kind) {
    "snow" -> 160
    "rain" -> 190
    "storm" -> 240
    "stars" -> 180
    "confetti" -> 120
    "leaves" -> 70
    "fireflies" -> 48
    else -> 0
}

/** Number of particles to spawn for a scene kind, density and canvas size in pixels. */
fun particleCount(kind: String, density: Double, width: Float, height: Float): Int {
    val base = particleBaseCount(kind)
    if (base <= 0) return 0
    val d = density.coerceIn(0.0, 1.0)
    if (d <= 0.0) return 0
    if (width <= 0f || height <= 0f) return 0
    val areaScale = ((width * height) / PARTICLE_REFERENCE_AREA).coerceIn(0.4f, 2.5f)
    return (base * d * areaScale).roundToInt().coerceAtLeast(1)
}

/** Deterministic lightning flash brightness (0..1) for [timeSec]. */
fun lightningFlashAlpha(timeSec: Float): Float {
    val period = 6.3f
    val t = ((timeSec % period) + period) % period
    return when {
        t < 0.05f -> (1f - t / 0.05f).coerceIn(0f, 1f)
        t in 0.09f..0.15f -> (0.7f * (1f - (t - 0.09f) / 0.06f)).coerceIn(0f, 1f)
        else -> 0f
    }
}

// ---- Orb layout ----

data class OrbLayout(val centerX: Float, val centerY: Float, val radius: Float)

/**
 * Orb geometry in pixels. [cardsFraction] 0 = centered and large (talking),
 * 1 = glided up and shrunken to make room for briefing cards.
 */
fun orbLayout(width: Float, height: Float, cardsFraction: Float): OrbLayout {
    if (width <= 0f || height <= 0f) return OrbLayout(0f, 0f, 0f)
    val f = cardsFraction.coerceIn(0f, 1f)
    val minDim = min(width, height)
    val idleRadius = minDim * 0.21f
    val compactRadius = minDim * 0.11f
    val idleCenterY = height * 0.45f
    val compactCenterY = height * 0.16f
    val radius = idleRadius + (compactRadius - idleRadius) * f
    val centerY = idleCenterY + (compactCenterY - idleCenterY) * f
    val maxRadius = min(width / 2f, height / 2f)
    return OrbLayout(width / 2f, centerY, min(radius, maxRadius))
}

// ---- HUD text, captions, durations ----

fun formatClock(hour: Int, minute: Int): String {
    val h = ((hour % 24) + 24) % 24
    val m = ((minute % 60) + 60) % 60
    return String.format(Locale.US, "%02d:%02d", h, m)
}

fun formatBattery(percent: Int, charging: Boolean): String {
    val pct = percent.coerceIn(0, 100)
    return if (charging) "충전 중 ${pct}%" else "${pct}%"
}

fun captionAlpha(ageMs: Long, holdMs: Long = 6_000L, fadeMs: Long = 1_200L): Float {
    if (ageMs <= holdMs) return 1f
    if (fadeMs <= 0L) return 0f
    val remaining = (ageMs - holdMs).toFloat() / fadeMs.toFloat()
    return (1f - remaining).coerceIn(0f, 1f)
}

fun formatDurationMs(ms: Long): String {
    val totalSeconds = if (ms <= 0L) 0L else ms / 1_000L
    val minutes = totalSeconds / 60L
    val seconds = totalSeconds % 60L
    return String.format(Locale.US, "%d:%02d", minutes, seconds)
}

/** Keeps the newest characters of a growing transcript so the tail stays visible. */
fun rollingTail(text: String, maxChars: Int = 220): String {
    if (maxChars <= 0) return ""
    if (text.length <= maxChars) return text
    if (maxChars == 1) return "…"
    return "…" + text.takeLast(maxChars - 1)
}

// ---- Colors ----

fun parseHexColorOrNull(hex: String?): Long? {
    val s = hex?.trim()?.removePrefix("#") ?: return null
    if (s.isEmpty()) return null
    if (!s.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) return null
    return when (s.length) {
        6 -> s.toLong(16) or 0xFF000000L
        8 -> s.toLong(16)
        else -> null
    }
}

fun parseHexColor(hex: String?, fallback: Long): Long = parseHexColorOrNull(hex) ?: fallback

fun lerpArgb(from: Long, to: Long, t: Float): Long {
    val f = t.coerceIn(0f, 1f).toDouble()
    fun channel(v: Long, shift: Int): Long = (v shr shift) and 0xFFL
    fun mix(shift: Int): Long {
        val a = channel(from, shift)
        val b = channel(to, shift)
        val value = (a + (b - a) * f + 0.5).toLong().coerceIn(0L, 255L)
        return value shl shift
    }
    return mix(24) or mix(16) or mix(8) or mix(0)
}

fun withAlpha(argb: Long, alpha: Float): Long {
    val a = (alpha.coerceIn(0f, 1f) * 255f + 0.5f).toLong().coerceIn(0L, 255L)
    return (argb and 0x00FFFFFFL) or (a shl 24)
}

fun relativeLuminance(argb: Long): Double {
    fun linear(channel: Long): Double {
        val s = channel / 255.0
        return if (s <= 0.04045) s / 12.92 else ((s + 0.055) / 1.055).pow(2.4)
    }
    return 0.2126 * linear((argb shr 16) and 0xFFL) +
            0.7152 * linear((argb shr 8) and 0xFFL) +
            0.0722 * linear(argb and 0xFFL)
}

/** Dark ink on bright accents, white on dark accents (WCAG contrast crossover). */
fun contrastTextOn(argb: Long): Long = if (relativeLuminance(argb) > 0.179) 0xFF0A0A0AL else 0xFFFFFFFFL

// ---- Provisioning via intent extras ----

/**
 * First-run provisioning through intent extras (`adb shell am start ... --es host --es token`).
 * Once a token is saved, extras are ignored: the activity is exported, so another app could
 * otherwise point a provisioned phone at its own gateway (the saved token rides along in the
 * URL). Changing the gateway later goes through the settings screen.
 */
fun mergeProvisioning(settings: Settings, host: String?, token: String?): Settings {
    val cleanHost = host?.trim().orEmpty()
    val cleanToken = token?.trim().orEmpty()
    if (cleanHost.isEmpty() && cleanToken.isEmpty()) return settings
    if (settings.token.isNotBlank()) return settings
    return settings.copy(
        serverHost = if (cleanHost.isNotEmpty()) cleanHost else settings.serverHost,
        token = if (cleanToken.isNotEmpty()) cleanToken else settings.token,
    )
}
