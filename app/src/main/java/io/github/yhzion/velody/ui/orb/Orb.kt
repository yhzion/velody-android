package io.github.yhzion.velody.ui.orb

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceState
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

private const val TWO_PI = 2f * Math.PI.toFloat()

private fun orbColor(value: Long): Color = Color(value.toInt())

/**
 * The orb: self-contained visual centerpiece.
 * User's voice (micLevel/micWave) glows in the first color family (outer wave),
 * Velody's voice (voiceLevel/voiceWave) glows in the third color family (inner wave).
 */
@Composable
fun Orb(
    state: UiState,
    modifier: Modifier = Modifier,
    onTap: () -> Unit = {},
    onLongPress: () -> Unit = {},
) {
    val palette = state.scene.orb
    val color0 by animateColorAsState(
        orbColor(palette.getOrElse(0) { 0xFF7CD6F4L }),
        tween(900),
        label = "orb0",
    )
    val color1 by animateColorAsState(
        orbColor(palette.getOrElse(1) { 0xFF9B8CFFL }),
        tween(900),
        label = "orb1",
    )
    val color2 by animateColorAsState(
        orbColor(palette.getOrElse(2) { 0xFFFF9EC7L }),
        tween(900),
        label = "orb2",
    )

    val timeState = remember { mutableFloatStateOf(0f) }
    LaunchedEffect(Unit) {
        var start = 0L
        while (true) {
            withFrameNanos { frame ->
                if (start == 0L) start = frame
                timeState.floatValue = (frame - start) / 1_000_000_000f
            }
        }
    }

    val currentOnTap by rememberUpdatedState(onTap)
    val currentOnLongPress by rememberUpdatedState(onLongPress)
    val gestures = Modifier.pointerInput(Unit) {
        detectTapGestures(
            onTap = { currentOnTap() },
            onLongPress = { currentOnLongPress() },
        )
    }

    val c0 = color0
    val c1 = color1
    val c2 = color2
    val mode = state.mode
    val voiceState = state.state
    val micLevel = state.micLevel
    val voiceLevel = state.voiceLevel
    val micWave = state.micWave
    val voiceWave = state.voiceWave
    val shape = state.scene.orbShape
    val energy = state.scene.energy.toFloat()

    Canvas(modifier.fillMaxSize().then(gestures)) {
        val t = timeState.floatValue
        drawOrb(t, c0, c1, c2, mode, voiceState, micLevel, voiceLevel, micWave, voiceWave, shape, energy)
    }
}

private fun DrawScope.drawOrb(
    t: Float,
    c0: Color,
    c1: Color,
    c2: Color,
    mode: Mode,
    voiceState: VoiceState,
    micLevel: Float,
    voiceLevel: Float,
    micWave: FloatArray,
    voiceWave: FloatArray,
    shape: String,
    energy: Float,
) {
    val center = Offset(size.width / 2f, size.height / 2f)
    val half = min(size.width, size.height) / 2f
    if (half <= 0f) return
    val mic = micLevel.coerceIn(0f, 1f)
    val voice = voiceLevel.coerceIn(0f, 1f)
    val energyClamped = energy.coerceIn(0f, 1f)
    val thinking = voiceState == VoiceState.THINKING
    val activity = max(mic, voice)
    val breath = 1f + 0.035f * sin(t * TWO_PI / 3.8f)
    val baseR = half * 0.62f * breath * (1f + 0.05f * mic + 0.08f * voice + 0.03f * energyClamped)

    // Soft outer aura.
    val glowRadius = baseR * (1.55f + 0.3f * mic + 0.42f * voice)
    drawCircle(
        brush = Brush.radialGradient(
            colors = listOf(
                c1.copy(alpha = 0.22f + 0.22f * activity),
                c2.copy(alpha = 0.08f + 0.16f * voice),
                Color.Transparent,
            ),
            center = center,
            radius = glowRadius,
        ),
        radius = glowRadius,
        center = center,
    )

    // User voice color wash (first family, shifted up-left).
    if (mic > 0.01f) {
        val userRadius = baseR * (1.05f + 0.2f * mic)
        drawCircle(
            brush = Brush.radialGradient(
                colors = listOf(c0.copy(alpha = 0.5f * mic), Color.Transparent),
                center = center + Offset(-baseR * 0.28f, -baseR * 0.12f),
                radius = userRadius,
            ),
            radius = userRadius,
            center = center,
        )
    }

    // Velody voice color wash (third family, shifted down-right).
    if (voice > 0.01f) {
        val velodyRadius = baseR * (1.0f + 0.18f * voice)
        drawCircle(
            brush = Brush.radialGradient(
                colors = listOf(c2.copy(alpha = 0.55f * voice), Color.Transparent),
                center = center + Offset(baseR * 0.26f, baseR * 0.18f),
                radius = velodyRadius,
            ),
            radius = velodyRadius,
            center = center,
        )
    }

    val coreRadius = if (shape == "swarm") baseR * 0.72f else baseR
    val phase = t * if (thinking) 2.6f else 1f
    val orbPath = buildOrbPath(center, coreRadius, phase, shape, energyClamped, activity)

    drawPath(
        path = orbPath,
        brush = Brush.radialGradient(
            colors = listOf(
                c0.copy(alpha = 0.97f),
                c1.copy(alpha = 0.93f),
                c2.copy(alpha = 0.9f),
            ),
            center = center - Offset(baseR * 0.28f, baseR * 0.32f),
            radius = baseR * 1.7f,
        ),
    )

    // Inner sheen.
    val sheenRadius = baseR * 0.58f
    drawCircle(
        brush = Brush.radialGradient(
            colors = listOf(Color.White.copy(alpha = 0.34f), Color.Transparent),
            center = center - Offset(baseR * 0.28f, baseR * 0.34f),
            radius = sheenRadius,
        ),
        radius = sheenRadius,
        center = center,
    )

    // Rim light.
    drawPath(
        path = orbPath,
        color = c0.copy(alpha = 0.45f + 0.35f * activity),
        style = Stroke(width = max(1.5f, baseR * 0.022f), join = StrokeJoin.Round),
    )

    // Swarm satellites.
    if (shape == "swarm") {
        for (i in 0 until 12) {
            val fi = i.toFloat()
            val angle = fi / 12f * TWO_PI + t * 0.5f
            val orbit = baseR * (0.82f + 0.22f * sin(fi * 1.7f + t * 1.1f))
            val position = center + Offset(cos(angle) * orbit, sin(angle) * orbit * 0.85f)
            val dotRadius = baseR * 0.085f * (0.65f + 0.35f * sin(t * 2.2f + fi))
            drawCircle(
                color = (if (i % 2 == 0) c0 else c2).copy(alpha = 0.72f),
                radius = dotRadius.coerceAtLeast(1f),
                center = position,
            )
        }
    }

    // User's voice: outer spikes in the first color family.
    val micBins = micWave
    if (mic > 0.015f || micBins.any { it > 0.05f }) {
        val bins = if (micBins.isEmpty()) 32 else micBins.size
        val ringRadius = baseR * 1.06f
        for (i in 0 until bins) {
            val bin = micBins.getOrElse(i) { 0f }.coerceIn(0f, 1f)
            val angle = -PI.toFloat() / 2f + i.toFloat() / bins.toFloat() * TWO_PI
            val wave = bin * (0.35f + 0.65f * mic)
            val length = baseR * (0.03f + 0.24f * wave)
            val direction = Offset(cos(angle), sin(angle))
            drawLine(
                color = c0.copy(alpha = (0.25f + 0.65f * max(mic, bin)).coerceIn(0f, 1f)),
                start = center + direction * (ringRadius + baseR * 0.015f),
                end = center + direction * (ringRadius + length),
                strokeWidth = max(1.5f, baseR * 0.022f),
                cap = StrokeCap.Round,
            )
        }
    }

    // Velody's voice: inner ripples in the third color family.
    val voiceBins = voiceWave
    if (voice > 0.015f || voiceBins.any { it > 0.05f }) {
        val bins = if (voiceBins.isEmpty()) 32 else voiceBins.size
        val ringRadius = baseR * 0.92f
        for (i in 0 until bins) {
            val bin = voiceBins.getOrElse(i) { 0f }.coerceIn(0f, 1f)
            val angle = PI.toFloat() / 2f + i.toFloat() / bins.toFloat() * TWO_PI
            val wave = bin * (0.35f + 0.65f * voice)
            val length = baseR * (0.035f + 0.22f * wave)
            val direction = Offset(cos(angle), sin(angle))
            drawLine(
                color = c2.copy(alpha = (0.3f + 0.65f * max(voice, bin)).coerceIn(0f, 1f)),
                start = center + direction * (ringRadius - baseR * 0.01f),
                end = center + direction * (ringRadius - length),
                strokeWidth = max(1.5f, baseR * 0.024f),
                cap = StrokeCap.Round,
            )
        }
    }

    // THINKING: swirling arcs.
    if (thinking) {
        val arcColors = listOf(c0, c1, c2)
        for (k in 0 until 3) {
            val sweep = 78f - k * 14f
            val startAngle = (t * (95f + k * 42f) + k * 120f) % 360f
            val ringRadius = baseR * (1.14f + 0.11f * k)
            drawArc(
                color = arcColors[k].copy(alpha = 0.78f - 0.12f * k),
                startAngle = startAngle,
                sweepAngle = sweep,
                useCenter = false,
                topLeft = Offset(center.x - ringRadius, center.y - ringRadius),
                size = Size(ringRadius * 2f, ringRadius * 2f),
                style = Stroke(width = max(1.5f, baseR * 0.04f), cap = StrokeCap.Round),
            )
        }
    }

    // Mode ring: tap = single expanding ring pulse, continuous = steady halo.
    when (mode) {
        Mode.CONTINUOUS -> {
            val haloRadius = baseR * 1.13f
            drawCircle(
                color = c1.copy(alpha = 0.22f),
                radius = haloRadius,
                center = center,
                style = Stroke(width = max(2f, baseR * 0.085f)),
            )
            drawCircle(
                color = c1.copy(alpha = 0.7f),
                radius = haloRadius,
                center = center,
                style = Stroke(width = max(1.5f, baseR * 0.028f)),
            )
        }

        Mode.TAP -> {
            val pulse = (t % 1.8f) / 1.8f
            val ringRadius = baseR * (1.12f + 0.42f * pulse)
            drawCircle(
                color = c0.copy(alpha = (1f - pulse) * 0.75f),
                radius = ringRadius,
                center = center,
                style = Stroke(width = max(1.5f, baseR * 0.02f)),
            )
        }

        Mode.IDLE -> {
            drawCircle(
                color = c0.copy(alpha = 0.14f),
                radius = baseR * 1.1f,
                center = center,
                style = Stroke(width = max(1f, baseR * 0.015f)),
            )
        }
    }
}

private fun buildOrbPath(
    center: Offset,
    radius: Float,
    phase: Float,
    shape: String,
    energy: Float,
    activity: Float,
): Path {
    val path = Path()
    val steps = 96
    val blob = shape == "blob"
    val ribbon = shape == "ribbon"
    val distortion = (when {
        blob -> 0.16f
        ribbon -> 0.08f
        else -> 0.07f
    }) * (0.65f + 0.7f * activity) + energy * 0.04f
    val fineScale = 0.018f * (0.4f + activity) * (if (shape == "sphere" || blob) 1f else 0.5f)
    for (i in 0..steps) {
        val theta = i.toFloat() / steps.toFloat() * TWO_PI
        val noise = sin(theta * 2f + phase * 0.7f) * 0.45f +
                sin(theta * 3f - phase * 0.95f + 1.3f) * 0.32f +
                sin(theta * 5f + phase * 1.35f + 0.4f) * 0.23f
        val fine = sin(theta * 9f - phase * 2.1f) * 0.5f + sin(theta * 13f + phase * 1.7f + 2.1f) * 0.5f
        val radial = 1f + noise * distortion + fine * fineScale
        var rx = radius * radial
        var ry = radius * (1f + noise * distortion * 0.9f)
        if (ribbon) {
            rx *= 1.32f
            ry *= 0.64f
        }
        val angle = if (ribbon) theta + sin(theta * 2f + phase * 0.8f) * 0.12f else theta
        val x = center.x + cos(angle) * rx
        val y = center.y + sin(angle) * ry
        if (i == 0) path.moveTo(x, y) else path.lineTo(x, y)
    }
    path.close()
    return path
}
