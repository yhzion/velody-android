package io.github.yhzion.velody.ui

import android.os.Build
import android.view.RoundedCorner
import android.view.WindowInsets
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.toRect
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.yhzion.velody.voice.VoiceControllerApi
import kotlin.math.ceil

/** Shorter is a tap, which belongs to what lies under the finger: a deliberate press on a button often lasts 250 ms. */
internal const val HOLD_MS = 300L

private val HELD_COLOR = Color(0xFF9FE8FF)

/**
 * He talks for as long as he holds the screen, wherever he holds it. A finger that lifts, moves or gets company before
 * [HOLD_MS] is a tap, a drag or a pinch for what lies below; from then on nothing below gets this touch any more, so
 * letting go does not press a button or pause the song.
 */
internal fun Modifier.holdToTalk(controller: VoiceControllerApi): Modifier = pointerInput(controller) {
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        val other = withTimeoutOrNull(HOLD_MS) {
            while (true) {
                val finger = awaitPointerEvent(PointerEventPass.Initial).changes.singleOrNull()
                val still = finger != null && finger.pressed &&
                    (finger.position - down.position).getDistance() <= viewConfiguration.touchSlop
                if (!still) break
            }
        }
        if (other != null) return@awaitEachGesture
        controller.onHold()
        try {
            do {
                val touch = awaitPointerEvent(PointerEventPass.Initial)
                touch.changes.forEach { it.consume() }
            } while (touch.changes.any { it.pressed })
        } finally {
            controller.onRelease() // also when the system takes the touch away or the screen goes
        }
    }
}

/** Light along the edge of the screen while he holds it and is really heard; it swells with his voice. */
@Composable
internal fun HeldEdge(controller: VoiceControllerApi, modifier: Modifier = Modifier) {
    val ui = controller.ui.collectAsStateWithLifecycle()
    val hearing by remember(ui) { derivedStateOf { ui.value.hearing } }
    AnimatedVisibility(hearing, modifier, enter = fadeIn(tween(90)), exit = fadeOut(tween(260))) {
        val insets = LocalView.current.rootWindowInsets
        Spacer(
            Modifier.fillMaxSize().testTag("held-edge").drawWithCache {
                val edge = screenEdge(size, insets)
                val border = Path().apply { addRoundRect(edge) }
                val glow = glowAlong(edge, ceil(GLOW_DEPTH.toPx()))
                // Half of a line on the border lies outside of the screen.
                val dark = Stroke(6.dp.toPx() * 2)
                val bright = Stroke(4.dp.toPx() * 2)
                onDrawBehind {
                    val level = ui.value.micLevel // read while drawing: it moves thirty times a second
                    for (part in glow) drawRect(part.brush, part.topLeft, part.size, alpha = 0.5f + 0.5f * level)
                    drawPath(border, Color.Black.copy(alpha = 0.4f), style = dark) // so that it stands out from a bright sky too
                    drawPath(border, HELD_COLOR, style = bright)
                }
            },
        )
    }
}

/** The border of a window of [size]. In a split screen only the corners that are the display's own are round. */
internal fun screenEdge(size: Size, insets: WindowInsets?): RoundRect {
    fun corner(position: Int): CornerRadius =
        CornerRadius(if (Build.VERSION.SDK_INT >= 31) insets?.getRoundedCorner(position)?.radius?.toFloat() ?: 0f else 0f)
    return RoundRect(
        size.toRect(),
        topLeft = corner(RoundedCorner.POSITION_TOP_LEFT),
        topRight = corner(RoundedCorner.POSITION_TOP_RIGHT),
        bottomRight = corner(RoundedCorner.POSITION_BOTTOM_RIGHT),
        bottomLeft = corner(RoundedCorner.POSITION_BOTTOM_LEFT),
    )
}

private val GLOW_DEPTH = 40.dp

/** How bright the glow is from the border (0) to where it ends (1). */
private val GLOW_FALL = listOf(0f to 0.7f, 0.25f to 0.39f, 0.5f to 0.175f, 0.75f to 0.044f, 1f to 0f)

private class GlowPart(val brush: Brush, val topLeft: Offset, val size: Size)

/**
 * The glow reaches [depth] into the screen: a strip along each side, and in each corner a part of a circle that goes on
 * where the strips end, so its inner contour is as round as the corner of the display. The parts meet at whole pixels.
 */
private fun glowAlong(edge: RoundRect, depth: Float): List<GlowPart> {
    val (w, h) = edge.width to edge.height
    val topLeft = ceil(edge.topLeftCornerRadius.x) + depth
    val topRight = ceil(edge.topRightCornerRadius.x) + depth
    val bottomRight = ceil(edge.bottomRightCornerRadius.x) + depth
    val bottomLeft = ceil(edge.bottomLeftCornerRadius.x) + depth

    val inwards = GLOW_FALL.map { (at, alpha) -> at to HELD_COLOR.copy(alpha = alpha) }.toTypedArray()
    fun side(border: Offset, end: Offset, from: Offset, size: Size) =
        GlowPart(Brush.linearGradient(*inwards, start = border, end = end), from, size)

    fun corner(from: Offset, center: Offset, side: Float): GlowPart {
        val outwards = GLOW_FALL.asReversed().map { (at, alpha) -> 1f - at * depth / side to HELD_COLOR.copy(alpha = alpha) }
        return GlowPart(Brush.radialGradient(*outwards.toTypedArray(), center = center, radius = side), from, Size(side, side))
    }
    return listOf(
        side(Offset(0f, 0f), Offset(0f, depth), Offset(topLeft, 0f), Size(w - topLeft - topRight, depth)),
        side(Offset(0f, h), Offset(0f, h - depth), Offset(bottomLeft, h - depth), Size(w - bottomLeft - bottomRight, depth)),
        side(Offset(0f, 0f), Offset(depth, 0f), Offset(0f, topLeft), Size(depth, h - topLeft - bottomLeft)),
        side(Offset(w, 0f), Offset(w - depth, 0f), Offset(w - depth, topRight), Size(depth, h - topRight - bottomRight)),
        corner(Offset(0f, 0f), Offset(topLeft, topLeft), topLeft),
        corner(Offset(w - topRight, 0f), Offset(w - topRight, topRight), topRight),
        corner(Offset(w - bottomRight, h - bottomRight), Offset(w - bottomRight, h - bottomRight), bottomRight),
        corner(Offset(0f, h - bottomLeft), Offset(bottomLeft, h - bottomLeft), bottomLeft),
    )
}
