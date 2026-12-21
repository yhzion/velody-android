package io.github.yhzion.velody.ui.orb

import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.lerp
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.VoiceState
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.sin

private const val TWO_PI = 2f * PI.toFloat()
private const val STEPS_OUTLINE = 72

/** Palette-dependent brushes built in unit orb coordinates (radius 1 = sphere). */
internal class OrbBrushes(c0: Color, c1: Color, c2: Color) {
    val aura: Brush = Brush.radialGradient(
        0f to c1.copy(alpha = 0.34f),
        0.32f to c2.copy(alpha = 0.16f),
        0.68f to c0.copy(alpha = 0.05f),
        1f to Color.Transparent,
        center = Offset.Zero,
        radius = 1f,
    )
    val core: Brush = Brush.radialGradient(
        0f to c0.copy(alpha = 0.90f),
        0.30f to c1.copy(alpha = 0.78f),
        0.62f to c2.copy(alpha = 0.58f),
        0.86f to c1.copy(alpha = 0.22f),
        1f to Color.Transparent,
        center = Offset.Zero,
        radius = 1f,
    )
    val bossWash: Brush = Brush.radialGradient(
        0f to c0.copy(alpha = 0.62f),
        0.45f to c0.copy(alpha = 0.22f),
        1f to Color.Transparent,
        center = Offset.Zero,
        radius = 1f,
    )
    val voiceTint: Brush = Brush.radialGradient(
        0f to c2.copy(alpha = 0.88f),
        0.42f to c2.copy(alpha = 0.34f),
        1f to Color.Transparent,
        center = Offset.Zero,
        radius = 1f,
    )
    val sheen: Brush = Brush.radialGradient(
        0f to Color.White.copy(alpha = 0.40f),
        0.5f to Color.White.copy(alpha = 0.12f),
        1f to Color.Transparent,
        center = Offset(-0.30f, -0.34f),
        radius = 0.78f,
    )
}

/** Reusable paths, buffers, and stroke objects so the frame loop allocates nothing. */
internal class OrbDrawCache(field: OrbThreadField) {
    val paths: Array<Path> = Array(ORB_THREAD_RINGS) { Path() }
    val idlePaths: Array<Path> = Array(ORB_THREAD_RINGS) { Path() }
    val outlinePath = Path()
    val hatPath = Path()
    val umbrellaCanopy = Path()
    val umbrellaHandle = Path()
    val ringTone = FloatArray(ORB_THREAD_RINGS) { i -> (sin(i * 1.73f) * 0.5f + 0.5f) }
    val confetti = FloatArray(4)
    val gaze = FloatArray(2)
    private val zeroWave = FloatArray(ORB_WAVE_BINS)

    val threadStroke = Stroke(width = 0.013f, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val threadBold = Stroke(width = 0.020f, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val innerStroke = Stroke(width = 0.015f, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val innerBold = Stroke(width = 0.024f, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val rimStroke = Stroke(width = 0.018f)
    val thinStroke = Stroke(width = 0.020f)
    val haloWideStroke = Stroke(width = 0.080f)
    val haloThinStroke = Stroke(width = 0.026f)
    val arcStroke = Stroke(width = 0.034f, cap = StrokeCap.Round)
    val lashStroke = Stroke(width = 0.026f, cap = StrokeCap.Round)
    val smileStroke = Stroke(width = 0.028f, cap = StrokeCap.Round)
    val propStroke = Stroke(width = 0.030f, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val propBold = Stroke(width = 0.052f, cap = StrokeCap.Round, join = StrokeJoin.Round)
    val bandStroke = Stroke(width = 0.10f, cap = StrokeCap.Round)
    val cupStroke = Stroke(width = 0.024f)

    init {
        field.compute(0f, 0f, zeroWave, 0f, zeroWave, OrbSilhouette.SPHERE, 0f)
        fillPaths(idlePaths, field.xy, field.ringStarts, field.ringSamples)
        buildUmbrellaPaths()
    }

    private fun fillPaths(
        dest: Array<Path>,
        xy: FloatArray,
        starts: IntArray,
        samples: IntArray,
    ) {
        for (ring in 0 until ORB_THREAD_RINGS) {
            val path = dest[ring]
            path.reset()
            val start = starts[ring]
            val count = samples[ring]
            for (s in 0 until count) {
                val i = start + s
                val x = xy[2 * i]
                val y = xy[2 * i + 1]
                if (s == 0) path.moveTo(x, y) else path.lineTo(x, y)
            }
            path.close()
        }
    }

    /** Rebuilds the active thread paths from the field's current projected points. */
    fun updatePaths(field: OrbThreadField) {
        fillPaths(paths, field.xy, field.ringStarts, field.ringSamples)
    }

    /** Rebuilds the silhouette outline path for the current morph weight. */
    fun updateOutline(silhouette: OrbSilhouette, weight: Float) {
        outlinePath.reset()
        for (i in 0..STEPS_OUTLINE) {
            val theta = i.toFloat() / STEPS_OUTLINE * TWO_PI
            val r = 1f + weight * (silhouetteRadius(silhouette, theta) - 1f)
            val x = cos(theta) * r
            val y = sin(theta) * r
            if (i == 0) outlinePath.moveTo(x, y) else outlinePath.lineTo(x, y)
        }
        outlinePath.close()
    }

    private fun buildUmbrellaPaths() {
        umbrellaCanopy.reset()
        val cx = 0.30f
        val cy = -0.62f
        val rx = 0.80f
        val ry = 0.78f
        for (i in 0..16) {
            val a = PI.toFloat() + i / 16f * PI.toFloat()
            val x = cx + rx * cos(a)
            val y = cy + ry * sin(a)
            if (i == 0) umbrellaCanopy.moveTo(x, y) else umbrellaCanopy.lineTo(x, y)
        }
        umbrellaCanopy.lineTo(cx + rx, cy + 0.02f)
        umbrellaCanopy.quadraticTo(cx + rx * 0.66f, cy - 0.10f, cx + rx * 0.33f, cy + 0.02f)
        umbrellaCanopy.quadraticTo(cx, cy - 0.10f, cx - rx * 0.33f, cy + 0.02f)
        umbrellaCanopy.quadraticTo(cx - rx * 0.66f, cy - 0.10f, cx - rx, cy + 0.02f)
        umbrellaCanopy.close()

        umbrellaHandle.reset()
        umbrellaHandle.moveTo(cx, cy - 0.74f)
        umbrellaHandle.lineTo(cx, 0.58f)
        umbrellaHandle.quadraticTo(cx, 0.74f, cx - 0.14f, 0.74f)
        umbrellaHandle.quadraticTo(cx - 0.26f, 0.74f, cx - 0.26f, 0.60f)
    }
}

/** Draws a soft aura glow behind the orb, scaled with the voices. */
internal fun DrawScope.drawOrbAura(
    brushes: OrbBrushes,
    mic: Float,
    voice: Float,
    activity: Float,
    c0: Color,
    c1: Color,
    c2: Color,
) {
    val auraScale = 1.55f + 0.25f * mic + 0.38f * voice
    scale(auraScale, auraScale, pivot = Offset.Zero) {
        drawCircle(brush = brushes.aura, radius = 1f, center = Offset.Zero, alpha = 0.65f + 0.35f * activity)
    }
}

/**
 * Draws the full orb in unit coordinates (sphere radius 1 centered at the origin).
 * Call inside a translate(center) + scale(baseR) transform.
 */
internal fun DrawScope.drawOrbUnit(
    t: Float,
    c0: Color,
    c1: Color,
    c2: Color,
    brushes: OrbBrushes,
    cache: OrbDrawCache,
    field: OrbThreadField,
    mode: Mode,
    voiceState: VoiceState,
    micLevel: Float,
    voiceLevel: Float,
    micWave: FloatArray,
    voiceWave: FloatArray,
    silhouette: OrbSilhouette,
    morphWeight: Float,
    burstProgress: Float,
    hatAlpha: Float,
    umbrellaAlpha: Float,
    headphoneAlpha: Float,
    storm: Boolean,
) {
    val mic = micLevel.coerceIn(0f, 1f)
    val voice = voiceLevel.coerceIn(0f, 1f)
    val activity = max(mic, voice)
    val thinking = voiceState == VoiceState.THINKING
    val listening = voiceState == VoiceState.LISTENING || mic > 0.02f
    val speaking = voiceState == VoiceState.SPEAKING || voice > 0.03f

    drawOrbAura(brushes, mic, voice, activity, c0, c1, c2)

    if (morphWeight > 0.001f) {
        cache.updateOutline(silhouette, morphWeight)
        drawPath(cache.outlinePath, brush = brushes.core)
    } else {
        drawCircle(brush = brushes.core, radius = 1f, center = Offset.Zero)
    }
    if (mic > 0.01f) {
        if (morphWeight > 0.001f) {
            drawPath(cache.outlinePath, brush = brushes.bossWash, alpha = (mic * 0.62f).coerceIn(0f, 1f))
        } else {
            translate(-0.16f, -0.10f) {
                scale(0.90f + 0.16f * mic, 0.90f + 0.16f * mic, pivot = Offset.Zero) {
                    drawCircle(
                        brush = brushes.bossWash,
                        radius = 1f,
                        center = Offset.Zero,
                        alpha = (mic * 0.62f).coerceIn(0f, 1f)
                    )
                }
            }
        }
    }
    if (voice > 0.01f) {
        if (morphWeight > 0.001f) {
            drawPath(cache.outlinePath, brush = brushes.voiceTint, alpha = (voice * 0.78f).coerceIn(0f, 1f))
        } else {
            translate(0.03f, 0.06f) {
                scale(0.88f + 0.18f * voice, 0.88f + 0.18f * voice, pivot = Offset.Zero) {
                    drawCircle(
                        brush = brushes.voiceTint,
                        radius = 1f,
                        center = Offset.Zero,
                        alpha = (voice * 0.78f).coerceIn(0f, 1f)
                    )
                }
            }
        }
    }
    drawCircle(brush = brushes.sheen, radius = 1f, center = Offset.Zero, alpha = 0.80f + 0.20f * activity)

    val live = mic > 0.008f || voice > 0.008f || morphWeight > 0.001f || thinking
    if (live) {
        val spinPhase = if (thinking) t * 1.8f else t
        field.compute(spinPhase, mic, micWave, voice, voiceWave, silhouette, morphWeight)
        cache.updatePaths(field)
        drawThreads(cache, cache.paths, t, mic, voice, c0, c1, c2)
    } else {
        val sway = 2.4f * sin(t * 0.45f)
        rotate(degrees = sway, pivot = Offset.Zero) {
            drawThreads(cache, cache.idlePaths, t, mic, voice, c0, c1, c2)
        }
    }

    if (morphWeight < 0.02f) {
        val rimColor = lerp(c0, c2, voice * 0.6f)
        drawCircle(
            color = rimColor,
            radius = 1f,
            center = Offset.Zero,
            alpha = 0.20f + 0.32f * activity,
            style = cache.rimStroke
        )
    }

    drawFace(t, cache, c0, c1, c2, mic, voice, listening, thinking, speaking, morphWeight)
    if (thinking) drawThinking(t, cache, c0, c1, c2)
    if (hatAlpha > 0.01f) drawSantaHat(cache, c0, c1, morphWeight, hatAlpha)
    if (umbrellaAlpha > 0.01f) drawUmbrella(t, cache, c0, c1, storm, umbrellaAlpha)
    if (headphoneAlpha > 0.01f) drawHeadphones(t, cache, c0, c1, headphoneAlpha)
    drawModeCue(t, cache, c0, c1, mode)
    if (burstProgress in 0f..1f) drawConfetti(cache, c0, c1, c2, burstProgress)
}

private fun DrawScope.drawThreads(
    cache: OrbDrawCache,
    paths: Array<Path>,
    t: Float,
    mic: Float,
    voice: Float,
    c0: Color,
    c1: Color,
    c2: Color,
) {
    val innerColor = lerp(c2, Color.White, 0.15f + 0.45f * voice)
    val innerStroke = if (voice > 0.03f) cache.innerBold else cache.innerStroke
    for (ring in ORB_OUTER_RINGS until ORB_THREAD_RINGS) {
        val tone = cache.ringTone[ring]
        val shimmer = 0.5f + 0.5f * sin(t * 1.7f + tone * 7.3f)
        val alpha = (0.12f + 0.08f * shimmer + voice * (0.70f + 0.26f * shimmer)).coerceIn(0f, 1f)
        drawPath(paths[ring], color = innerColor, alpha = alpha, style = innerStroke)
    }
    val voiceDim = 1f - 0.55f * voice * (1f - mic)
    val outerStroke = if (mic > 0.04f) cache.threadBold else cache.threadStroke
    for (ring in 0 until ORB_OUTER_RINGS) {
        val tone = cache.ringTone[ring]
        val shimmer = 0.5f + 0.5f * sin(t * 1.1f + tone * 6.28f)
        val idleColor = lerp(c1, c0, 0.30f + 0.18f * shimmer)
        val color = if (mic > 0.005f) lerp(idleColor, c0, (mic * 0.95f).coerceIn(0f, 1f)) else idleColor
        val idleAlpha = 0.24f + 0.13f * shimmer
        val bossAlpha = 0.30f + 0.66f * mic * (0.72f + 0.28f * shimmer)
        val alpha = ((idleAlpha + (bossAlpha - idleAlpha) * mic) * voiceDim).coerceIn(0f, 1f)
        drawPath(paths[ring], color = color, alpha = alpha, style = outerStroke)
    }
}

private fun DrawScope.drawFace(
    t: Float,
    cache: OrbDrawCache,
    c0: Color,
    c1: Color,
    c2: Color,
    mic: Float,
    voice: Float,
    listening: Boolean,
    thinking: Boolean,
    speaking: Boolean,
    morphWeight: Float,
) {
    val faceScale = 1f - 0.52f * morphWeight
    val faceY = -0.46f * morphWeight
    translate(0f, faceY) {
        scale(faceScale, faceScale, pivot = Offset.Zero) {
            val gaze = cache.gaze
            gazeOffset(t, gaze)
            var gx = gaze[0] * 0.034f
            var gy = gaze[1] * 0.026f
            if (thinking) {
                gx = -0.052f + gx * 0.25f
                gy = -0.055f + gy * 0.25f
            }
            val open = blinkOpenness(t)
            val eyeWidth = 0.082f * (if (listening) 1.08f else 1f)
            val eyeHeight = 0.104f * (if (listening) 1.22f else 1f) * open
            val eyeY = -0.11f
            val ink = Color(0xFF0B1120)
            for (side in 0..1) {
                val sign = if (side == 0) -1f else 1f
                drawCircle(
                    color = c2,
                    alpha = 0.16f,
                    radius = 0.060f,
                    center = Offset(sign * 0.285f, 0.065f),
                )
            }
            for (side in 0..1) {
                val sign = if (side == 0) -1f else 1f
                val ex = sign * 0.20f + gx
                val ey = eyeY + gy
                if (open < 0.28f) {
                    drawLine(
                        color = ink.copy(alpha = 0.88f),
                        start = Offset(ex - 0.060f, ey),
                        end = Offset(ex + 0.060f, ey),
                        strokeWidth = cache.lashStroke.width,
                        cap = StrokeCap.Round,
                    )
                } else {
                    drawOval(
                        color = ink.copy(alpha = 0.90f),
                        topLeft = Offset(ex - eyeWidth, ey - eyeHeight),
                        size = Size(eyeWidth * 2f, eyeHeight * 2f),
                    )
                    drawCircle(
                        color = Color.White.copy(alpha = 0.80f),
                        radius = 0.020f + 0.008f * open,
                        center = Offset(ex - eyeWidth * 0.34f, ey - eyeHeight * 0.40f),
                    )
                }
            }
            val mouthY = 0.20f
            if (speaking) {
                val amount = mouthOpening(true, voice, t)
                if (amount > 0.05f) {
                    val mw = 0.062f + 0.028f * amount
                    val mh = 0.016f + 0.135f * amount
                    drawOval(
                        color = ink.copy(alpha = 0.88f),
                        topLeft = Offset(-mw, mouthY - mh),
                        size = Size(mw * 2f, mh * 2f),
                    )
                    drawOval(
                        color = c2.copy(alpha = 0.55f),
                        topLeft = Offset(-mw * 0.55f, mouthY + mh * 0.18f),
                        size = Size(mw * 1.10f, mh * 0.58f),
                    )
                } else {
                    val smileW = 0.100f
                    drawArc(
                        color = ink.copy(alpha = 0.82f),
                        startAngle = 25f,
                        sweepAngle = 130f,
                        useCenter = false,
                        topLeft = Offset(-smileW, mouthY - smileW * 0.62f),
                        size = Size(smileW * 2f, smileW * 1.25f),
                        style = cache.smileStroke,
                    )
                }
            } else {
                val smileW = if (listening) 0.120f else 0.095f
                drawArc(
                    color = ink.copy(alpha = 0.82f),
                    startAngle = 25f,
                    sweepAngle = 130f,
                    useCenter = false,
                    topLeft = Offset(-smileW, mouthY - smileW * 0.62f),
                    size = Size(smileW * 2f, smileW * 1.25f),
                    style = cache.smileStroke,
                )
            }
        }
    }
}

private fun DrawScope.drawThinking(t: Float, cache: OrbDrawCache, c0: Color, c1: Color, c2: Color) {
    for (k in 0..2) {
        val sweep = 78f - k * 14f
        val startAngle = (t * (95f + k * 42f) + k * 120f) % 360f
        val r = 1.16f + 0.10f * k
        val color = when (k) {
            0 -> c0
            1 -> c1
            else -> c2
        }
        drawArc(
            color = color,
            alpha = 0.78f - 0.12f * k,
            startAngle = startAngle,
            sweepAngle = sweep,
            useCenter = false,
            topLeft = Offset(-r, -r),
            size = Size(2f * r, 2f * r),
            style = cache.arcStroke,
        )
    }
    val pulse = 0.5f + 0.5f * sin(t * 3.2f)
    drawCircle(color = c2, alpha = 0.34f, radius = 0.13f + 0.03f * pulse, center = Offset(0.58f, -0.58f))
    drawCircle(color = c0, alpha = 0.92f, radius = 0.072f + 0.022f * pulse, center = Offset(0.58f, -0.58f))
    drawCircle(color = c1, alpha = 0.78f, radius = 0.046f, center = Offset(0.47f, -0.36f))
    drawCircle(color = c2, alpha = 0.66f, radius = 0.030f, center = Offset(0.38f, -0.19f))
}

private fun DrawScope.drawSantaHat(
    cache: OrbDrawCache,
    c0: Color,
    c1: Color,
    morphWeight: Float,
    alpha: Float,
) {
    val baseY = -0.93f + 0.05f * morphWeight
    val path = cache.hatPath
    path.reset()
    path.moveTo(-0.34f, baseY + 0.02f)
    path.quadraticTo(-0.26f, baseY - 0.42f, 0.14f, baseY - 0.46f)
    path.quadraticTo(0.24f, baseY - 0.47f, 0.30f, baseY - 0.45f)
    path.quadraticTo(0.34f, baseY - 0.28f, 0.34f, baseY + 0.02f)
    path.close()
    drawPath(path, color = c0, alpha = alpha)
    drawPath(path, color = Color.White, alpha = 0.16f * alpha, style = cache.rimStroke)
    drawOval(
        color = Color.White,
        alpha = 0.94f * alpha,
        topLeft = Offset(-0.37f, baseY - 0.08f),
        size = Size(0.74f, 0.18f),
    )
    drawCircle(color = Color.White, alpha = 0.95f * alpha, radius = 0.095f, center = Offset(0.31f, baseY - 0.47f))
    drawCircle(color = c1, alpha = 0.55f * alpha, radius = 0.045f, center = Offset(0.29f, baseY - 0.49f))
}

private fun DrawScope.drawUmbrella(
    t: Float,
    cache: OrbDrawCache,
    c0: Color,
    c1: Color,
    storm: Boolean,
    alpha: Float,
) {
    val sway = if (storm) 7f + 5f * sin(t * 2.4f) else 2.5f + 2.0f * sin(t * 1.3f)
    rotate(degrees = sway, pivot = Offset(0.30f, 0.45f)) {
        drawPath(cache.umbrellaCanopy, color = c1, alpha = 0.52f * alpha)
        drawPath(cache.umbrellaCanopy, color = c0, alpha = 0.90f * alpha, style = cache.propStroke)
        drawLine(
            color = c0,
            alpha = 0.45f * alpha,
            start = Offset(0.30f, -1.36f),
            end = Offset(-0.12f, -0.60f),
            strokeWidth = 0.018f,
            cap = StrokeCap.Round,
        )
        drawLine(
            color = c0,
            alpha = 0.45f * alpha,
            start = Offset(0.30f, -1.36f),
            end = Offset(0.72f, -0.60f),
            strokeWidth = 0.018f,
            cap = StrokeCap.Round,
        )
        drawLine(
            color = c0,
            alpha = 0.45f * alpha,
            start = Offset(0.30f, -1.36f),
            end = Offset(0.30f, -0.60f),
            strokeWidth = 0.018f,
            cap = StrokeCap.Round,
        )
        drawPath(cache.umbrellaHandle, color = c1, alpha = 0.95f * alpha, style = cache.propBold)
        drawPath(cache.umbrellaHandle, color = Color.White, alpha = 0.25f * alpha, style = cache.thinStroke)
    }
}

private fun DrawScope.drawHeadphones(
    t: Float,
    cache: OrbDrawCache,
    c0: Color,
    c1: Color,
    alpha: Float,
) {
    rotate(degrees = sin(t * 4.2f) * 1.2f, pivot = Offset.Zero) {
        drawArc(
            color = c1,
            alpha = 0.92f * alpha,
            startAngle = 190f,
            sweepAngle = 160f,
            useCenter = false,
            topLeft = Offset(-1.12f, -1.12f),
            size = Size(2.24f, 2.24f),
            style = cache.bandStroke,
        )
        drawArc(
            color = c0,
            alpha = 0.55f * alpha,
            startAngle = 195f,
            sweepAngle = 150f,
            useCenter = false,
            topLeft = Offset(-1.10f, -1.10f),
            size = Size(2.20f, 2.20f),
            style = cache.arcStroke,
        )
        for (side in 0..1) {
            val sign = if (side == 0) -1f else 1f
            val cx = sign * 1.02f
            val cy = 0.06f
            drawRoundRect(
                color = c1,
                alpha = 0.95f * alpha,
                topLeft = Offset(cx - 0.17f, cy - 0.28f),
                size = Size(0.34f, 0.56f),
                cornerRadius = CornerRadius(0.12f, 0.12f),
            )
            drawRoundRect(
                color = c0,
                alpha = 0.70f * alpha,
                topLeft = Offset(cx - 0.11f, cy - 0.20f),
                size = Size(0.22f, 0.40f),
                cornerRadius = CornerRadius(0.09f, 0.09f),
            )
            drawRoundRect(
                color = Color(0xFF0B1120),
                alpha = 0.35f * alpha,
                topLeft = Offset(cx - 0.17f, cy - 0.28f),
                size = Size(0.34f, 0.56f),
                cornerRadius = CornerRadius(0.12f, 0.12f),
                style = cache.cupStroke,
            )
        }
    }
}

private fun DrawScope.drawModeCue(t: Float, cache: OrbDrawCache, c0: Color, c1: Color, mode: Mode) {
    when (mode) {
        Mode.CONTINUOUS -> {
            drawCircle(color = c1, alpha = 0.34f, radius = 1.18f, center = Offset.Zero, style = cache.haloWideStroke)
            drawCircle(color = c1, alpha = 0.86f, radius = 1.18f, center = Offset.Zero, style = cache.haloThinStroke)
        }

        Mode.TAP -> {
            val pulse = (t % 1.8f) / 1.8f
            drawCircle(
                color = c0,
                alpha = (1f - pulse) * 0.75f,
                radius = 1.12f + 0.42f * pulse,
                center = Offset.Zero,
                style = cache.thinStroke
            )
        }

        Mode.IDLE -> {
            drawCircle(color = c0, alpha = 0.14f, radius = 1.10f, center = Offset.Zero, style = cache.thinStroke)
        }
    }
}

private fun DrawScope.drawConfetti(cache: OrbDrawCache, c0: Color, c1: Color, c2: Color, progress: Float) {
    val out = cache.confetti
    for (i in 0 until 24) {
        confettiParticle(i, progress, out)
        val alpha = out[3]
        if (alpha <= 0.005f) continue
        val color = when (i % 3) {
            0 -> c0
            1 -> c1
            else -> c2
        }
        val x = out[0]
        val y = out[1]
        val size = out[2]
        if (i % 3 == 0) {
            drawLine(
                color = color,
                alpha = alpha,
                start = Offset(x - size * 1.7f, y),
                end = Offset(x + size * 1.7f, y),
                strokeWidth = 0.014f,
                cap = StrokeCap.Round
            )
            drawLine(
                color = color,
                alpha = alpha,
                start = Offset(x, y - size * 1.7f),
                end = Offset(x, y + size * 1.7f),
                strokeWidth = 0.014f,
                cap = StrokeCap.Round
            )
        } else {
            drawCircle(color = color, alpha = alpha, radius = size, center = Offset(x, y))
        }
    }
}
