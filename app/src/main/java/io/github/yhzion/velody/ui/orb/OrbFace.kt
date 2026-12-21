package io.github.yhzion.velody.ui.orb

import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.sin

private const val BLINK_CYCLE = 60f
private const val BLINK_DURATION = 0.18f
private const val BLINK_COUNT = 14
private const val GAZE_STEP = 1.9f
private const val GAZE_BLEND = 0.25f

private fun hash(n: Int): Float {
    val v = sin((n + 1) * 12.9898f) * 43758.5453f
    return v - floor(v)
}

private fun buildBlinkOnsets(): FloatArray {
    val gaps = FloatArray(BLINK_COUNT)
    var sum = 0f
    for (i in 0 until BLINK_COUNT) {
        val g = 3.2f + 2.6f * hash(i)
        gaps[i] = g
        sum += g
    }
    val scale = BLINK_CYCLE / sum
    val onsets = FloatArray(BLINK_COUNT)
    var t = gaps[0] * scale * 0.5f
    for (i in 0 until BLINK_COUNT) {
        onsets[i] = t
        t += gaps[i] * scale
    }
    return onsets
}

private val BLINK_ONSETS: FloatArray = buildBlinkOnsets()

/** Deterministic blink start times in seconds within a 60 second loop, spacing 3..6 s. */
fun orbBlinkOnsets(): FloatArray = BLINK_ONSETS.copyOf()

/**
 * Eye openness: 1 is fully open, ~0.08 is closed. Blinks last 0.18 s and repeat every 3..6 s.
 */
fun blinkOpenness(t: Float): Float {
    val local = ((t % BLINK_CYCLE) + BLINK_CYCLE) % BLINK_CYCLE
    for (onset in BLINK_ONSETS) {
        val elapsed = local - onset
        if (elapsed >= 0f && elapsed < BLINK_DURATION) {
            val phase = elapsed / BLINK_DURATION
            return 1f - 0.92f * sin(PI.toFloat() * phase)
        }
    }
    return 1f
}

private fun gazeTarget(index: Int, axis: Int): Float = when (axis) {
    0 -> (hash(index * 2 + 11) * 2f - 1f) * 0.55f
    else -> (hash(index * 2 + 12) * 2f - 1f) * 0.38f
}

private fun smooth(x: Float): Float = x * x * (3f - 2f * x)

/**
 * Writes a deterministic saccade gaze offset into [out] (out[0]=x, out[1]=y), each in -1..1.
 * A new target is picked every 1.9 s with a short smooth blend.
 */
fun gazeOffset(t: Float, out: FloatArray) {
    val tt = if (t < 0f) 0f else t
    val index = floor(tt / GAZE_STEP).toInt()
    val local = tt - index * GAZE_STEP
    val w = smooth((local / GAZE_BLEND).coerceIn(0f, 1f))
    val x0 = gazeTarget(index - 1, 0)
    val y0 = gazeTarget(index - 1, 1)
    val x1 = gazeTarget(index, 0)
    val y1 = gazeTarget(index, 1)
    out[0] = x0 + (x1 - x0) * w
    out[1] = y0 + (y1 - y0) * w
}

/**
 * Mouth opening 0..1: closed when not speaking, otherwise scales with [voiceLevel]
 * and flutters slightly with [phase] (seconds).
 */
fun mouthOpening(speaking: Boolean, voiceLevel: Float, phase: Float): Float {
    if (!speaking) return 0f
    val level = voiceLevel.coerceIn(0f, 1f)
    val flutter = 0.86f + 0.14f * sin(phase * 22f)
    return ((0.12f + 0.88f * level) * flutter).coerceIn(0f, 1f)
}

/**
 * Writes one confetti sparkle for [index] at [progress] (0..1) into [out]:
 * out[0]=x, out[1]=y in orb units, out[2]=size, out[3]=alpha.
 */
fun confettiParticle(index: Int, progress: Float, out: FloatArray) {
    val p = progress.coerceIn(0f, 1f)
    val angle = index * 2.399963f + hash(index + 3) * 0.9f
    val speed = 0.45f + 0.55f * hash(index + 17)
    val ease = 1f - (1f - p) * (1f - p)
    val dist = 0.5f + speed * ease * 0.95f
    val sway = sin(p * 6.2831855f + index) * 0.04f
    out[0] = cos(angle) * dist + sway
    out[1] = sin(angle) * dist - 0.12f * p * p
    out[2] = 0.032f + 0.03f * hash(index + 29)
    out[3] = if (p >= 1f) 0f else (1f - p * p) * (0.65f + 0.35f * hash(index + 5))
}
