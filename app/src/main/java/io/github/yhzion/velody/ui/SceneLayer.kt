package io.github.yhzion.velody.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.text.TextStyle
import io.github.yhzion.velody.voice.Scene
import java.util.Random
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin
import kotlin.math.sqrt

private data class ParticleSeed(
    val x: Float,
    val y: Float,
    val size: Float,
    val phase: Float,
    val speed: Float,
    val colorIndex: Int,
    val drift: Float,
)

private fun spawnParticles(kind: String, count: Int): List<ParticleSeed> {
    if (count <= 0) return emptyList()
    val rng = Random(kind.hashCode().toLong() * 31L + 7L)
    return List(count) {
        ParticleSeed(
            x = rng.nextFloat(),
            y = rng.nextFloat(),
            size = 0.2f + rng.nextFloat() * 0.8f,
            phase = rng.nextFloat() * 6.2831855f,
            speed = 0.6f + rng.nextFloat() * 0.8f,
            colorIndex = rng.nextInt(5),
            drift = rng.nextFloat() * 2f - 1f,
        )
    }
}

private fun wrap01(value: Float): Float = ((value % 1f) + 1f) % 1f

/**
 * Scene backdrop: animated background gradient, procedural particles, lightning,
 * vignette and the scene caption (with decoration).
 */
@Composable
fun SceneLayer(scene: Scene, modifier: Modifier = Modifier) {
    val bg0 by animateColorAsState(
        argbColor(scene.bg.getOrElse(0) { 0xFF05060AL }),
        tween(900),
        label = "scene-bg0",
    )
    val bg1 by animateColorAsState(
        argbColor(scene.bg.getOrElse(1) { 0xFF0B1020L }),
        tween(900),
        label = "scene-bg1",
    )
    val kind = scene.particles
    val density = scene.density
    val speed = scene.speed.toFloat().coerceIn(0f, 2f)
    val wind = scene.wind.toFloat().coerceIn(-2f, 2f)
    val lightning = scene.lightning || kind == "storm"
    val vignette = scene.vignette.toFloat().coerceIn(0f, 1f)

    val timeState = remember { mutableFloatStateOf(0f) }
    LaunchedEffect(kind, lightning) {
        if (kind == "none" && !lightning) return@LaunchedEffect
        var start = 0L
        while (true) {
            withFrameNanos { frame ->
                if (start == 0L) start = frame
                timeState.floatValue = (frame - start) / 1_000_000_000f
            }
        }
    }
    val palette = listOf(
        argbColor(scene.orb.getOrElse(0) { 0xFF7CD6F4L }),
        argbColor(scene.orb.getOrElse(1) { 0xFF9B8CFFL }),
        argbColor(scene.orb.getOrElse(2) { 0xFFFF9EC7L }),
        argbColor(scene.accent),
        argbColor(scene.text),
    )

    var canvasSize by remember { mutableStateOf(IntSize.Zero) }
    val count = remember(kind, density, canvasSize) {
        particleCount(kind, density, canvasSize.width.toFloat(), canvasSize.height.toFloat())
    }
    val seeds = remember(kind, count) { spawnParticles(kind, count) }

    Box(modifier.fillMaxSize()) {
        Canvas(
            Modifier
                .fillMaxSize()
                .onSizeChanged { canvasSize = it },
        ) {
            val t = timeState.floatValue
            drawRect(brush = Brush.verticalGradient(listOf(bg0, bg1)))

            if (seeds.isNotEmpty()) {
                drawParticles(kind, seeds, t, speed, wind, palette)
            }

            if (lightning) {
                val flash = lightningFlashAlpha(t)
                if (flash > 0.001f) {
                    drawRect(color = Color(0xFFDDE8FF).copy(alpha = flash * 0.42f))
                    drawRect(
                        brush = Brush.radialGradient(
                            colors = listOf(Color.White.copy(alpha = flash * 0.5f), Color.Transparent),
                            center = Offset(size.width * 0.5f, 0f),
                            radius = size.height * 0.7f,
                        ),
                    )
                }
            }

            if (vignette > 0.001f) {
                val radius = sqrt(size.width * size.width + size.height * size.height) / 2f
                drawRect(
                    brush = Brush.radialGradient(
                        colorStops = arrayOf(
                            0.5f to Color.Transparent,
                            1f to Color.Black.copy(alpha = vignette),
                        ),
                        center = center,
                        radius = radius,
                    ),
                )
            }
        }

        scene.caption?.takeIf { it.isNotBlank() }?.let { caption ->
            SceneCaption(
                caption = caption,
                scene = scene,
                modifier = Modifier
                    .align(Alignment.TopCenter)
                    .statusBarsPadding()
                    .padding(top = 22.dp, start = 20.dp, end = 20.dp),
            )
        }
    }
}

private fun DrawScope.drawParticles(
    kind: String,
    seeds: List<ParticleSeed>,
    t: Float,
    speed: Float,
    wind: Float,
    palette: List<Color>,
) {
    val w = size.width
    val h = size.height
    val unit = min(w, h) / 1080f
    when (kind) {
        "snow" -> {
            val fall = 0.045f + speed * 0.075f
            seeds.forEach { s ->
                val y = wrap01(s.y + t * fall * s.speed) * h
                val x = wrap01(
                    s.x + sin(t * 0.35f * s.speed + s.phase) * 0.014f + wind * t * 0.012f * s.drift
                ) * w
                drawCircle(
                    color = Color.White.copy(alpha = 0.35f + 0.5f * s.size),
                    radius = (1.4f + s.size * 2.6f) * unit,
                    center = Offset(x, y),
                )
            }
        }

        "rain", "storm" -> {
            val storm = kind == "storm"
            val fall = if (storm) 0.72f + speed * 0.65f else 0.5f + speed * 0.5f
            val slant = if (storm) wind * 0.5f + 0.35f else wind * 0.45f
            seeds.forEach { s ->
                val y = wrap01(s.y + t * fall * s.speed) * h
                val x = wrap01(s.x + wind * t * 0.02f * s.drift + slant * (y / h) * 0.2f) * w
                val length = (14f + s.size * 22f) * unit * (0.75f + speed * 0.6f)
                val color = if (storm) {
                    Color(0xFFD9E4FF).copy(alpha = 0.28f + 0.3f * s.size)
                } else {
                    Color(0xFFCFE4FF).copy(alpha = 0.3f + 0.35f * s.size)
                }
                drawLine(
                    color = color,
                    start = Offset(x, y),
                    end = Offset(x + length * slant * 0.45f, y + length),
                    strokeWidth = max(1f, (1.2f + s.size * 1.6f) * unit),
                    cap = StrokeCap.Round,
                )
            }
        }

        "stars" -> {
            seeds.forEach { s ->
                val twinkle = 0.35f + 0.65f * abs(sin(t * (0.4f + speed * 0.6f) * s.speed + s.phase))
                val x = wrap01(s.x + wind * t * 0.002f * s.drift) * w
                val y = s.y * h
                val base = if (s.colorIndex % 2 == 0) Color.White else palette[4]
                drawCircle(
                    color = base.copy(alpha = twinkle),
                    radius = (0.7f + s.size * 1.6f) * unit,
                    center = Offset(x, y),
                )
            }
        }

        "confetti" -> {
            val colors = listOf(palette[0], palette[1], palette[2], palette[3], Color(0xFFFFD166))
            val fall = 0.12f + speed * 0.18f
            seeds.forEach { s ->
                val y = wrap01(s.y + t * fall * s.speed) * h
                val x = wrap01(
                    s.x + sin(t * 0.9f * s.speed + s.phase) * 0.035f + wind * t * 0.03f * s.drift
                ) * w
                val bw = (5f + s.size * 6f) * unit
                val bh = (2.5f + s.size * 2.5f) * unit
                val spin = t * 90f * s.speed * (if (s.drift >= 0f) 1f else -1f) + s.phase * 57f
                rotate(degrees = spin, pivot = Offset(x, y)) {
                    drawRect(
                        color = colors[s.colorIndex % colors.size].copy(alpha = 0.85f),
                        topLeft = Offset(x - bw / 2f, y - bh / 2f),
                        size = Size(bw, bh),
                    )
                }
            }
        }

        "leaves" -> {
            val colors = listOf(Color(0xFFE2A04B), Color(0xFFB7C46A), Color(0xFFD97A54), palette[3])
            val fall = 0.07f + speed * 0.1f
            seeds.forEach { s ->
                val y = wrap01(s.y + t * fall * s.speed) * h
                val x = wrap01(
                    s.x + sin(t * 0.55f * s.speed + s.phase) * 0.05f + wind * t * 0.03f * s.drift
                ) * w
                val lw = (10f + s.size * 10f) * unit
                val lh = lw * 0.45f
                val angle = sin(t * 1.2f * s.speed + s.phase) * 65f + (if (s.drift >= 0f) 25f else -25f)
                rotate(degrees = angle, pivot = Offset(x, y)) {
                    drawOval(
                        color = colors[s.colorIndex % colors.size].copy(alpha = 0.8f),
                        topLeft = Offset(x - lw / 2f, y - lh / 2f),
                        size = Size(lw, lh),
                    )
                }
            }
        }

        "fireflies" -> {
            val glow = Color(0xFFFFE28A)
            seeds.forEach { s ->
                val x = wrap01(
                    s.x + sin(t * 0.22f * s.speed + s.phase) * 0.045f + wind * t * 0.015f * s.drift
                ) * w
                val y = wrap01(s.y + cos(t * 0.18f * s.speed + s.phase * 1.7f) * 0.035f) * h
                val pulse = (sin(t * (0.8f + speed) * s.speed + s.phase) + 1f) * 0.5f
                val core = (1.6f + s.size * 2.2f) * unit
                val color = if (s.colorIndex % 3 == 0) palette[3] else glow
                drawCircle(
                    color = color.copy(alpha = 0.16f * pulse),
                    radius = core * 4.5f,
                    center = Offset(x, y),
                )
                drawCircle(
                    color = color.copy(alpha = 0.3f + 0.65f * pulse),
                    radius = core,
                    center = Offset(x, y),
                )
            }
        }

        else -> Unit
    }
}

@Composable
private fun SceneCaption(caption: String, scene: Scene, modifier: Modifier = Modifier) {
    val accent by animateColorAsState(argbColor(scene.accent), tween(900), label = "caption-accent")
    val textColor by animateColorAsState(argbColor(scene.text), tween(900), label = "caption-text")
    val fontFamily = fontFamilyFor(scene.font)
    val santa = scene.decoration == "santa_hat"
    val shadow = when (scene.decoration) {
        "glow" -> Shadow(accent.copy(alpha = 0.9f), Offset.Zero, blurRadius = 18f)
        "neon" -> Shadow(accent, Offset.Zero, blurRadius = 20f)
        else -> Shadow(Color.Black.copy(alpha = 0.55f), Offset(0f, 2f), blurRadius = 8f)
    }
    Box(modifier = modifier, contentAlignment = Alignment.TopCenter) {
        Text(
            text = caption,
            color = if (scene.decoration == "neon") accent else textColor.copy(alpha = 0.92f),
            fontSize = 26.sp,
            fontFamily = fontFamily,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
            style = TextStyle(shadow = shadow),
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = if (santa) 16.dp else 0.dp),
        )
        if (santa) {
            SantaHat(Modifier.size(width = 38.dp, height = 30.dp))
        }
    }
}

@Composable
private fun SantaHat(modifier: Modifier = Modifier) {
    Canvas(modifier) {
        val w = size.width
        val h = size.height
        val red = Color(0xFFD9363E)
        val redDark = Color(0xFFB3212A)
        val white = Color(0xFFF7F7FA)
        val brimHeight = h * 0.24f
        val brimTop = h - brimHeight

        val cone = Path().apply {
            moveTo(w * 0.16f, brimTop + 1f)
            cubicTo(w * 0.28f, h * 0.34f, w * 0.46f, h * 0.04f, w * 0.78f, h * 0.12f)
            cubicTo(w * 0.66f, h * 0.28f, w * 0.7f, h * 0.55f, w * 0.84f, brimTop + 1f)
            close()
        }
        drawPath(cone, red)

        val shade = Path().apply {
            moveTo(w * 0.16f, brimTop + 1f)
            cubicTo(w * 0.28f, h * 0.4f, w * 0.36f, h * 0.2f, w * 0.46f, h * 0.16f)
            lineTo(w * 0.42f, brimTop + 1f)
            close()
        }
        drawPath(shade, redDark.copy(alpha = 0.6f))

        drawRoundRect(
            color = white,
            topLeft = Offset(w * 0.1f, brimTop),
            size = Size(w * 0.8f, brimHeight),
            cornerRadius = CornerRadius(brimHeight / 2f, brimHeight / 2f),
        )
        drawCircle(color = white, radius = h * 0.13f, center = Offset(w * 0.82f, h * 0.12f))
    }
}
