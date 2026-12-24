package io.github.yhzion.velody.ui

import android.os.Build
import android.view.RoundedCorner
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.yhzion.velody.voice.VoiceControllerApi

/** Shorter is a tap, which belongs to what lies under the finger. */
internal const val HOLD_MS = 250L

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
        val corner = if (Build.VERSION.SDK_INT >= 31) insets?.getRoundedCorner(RoundedCorner.POSITION_TOP_LEFT)?.radius ?: 0 else 0
        Canvas(Modifier.fillMaxSize().testTag("held-edge")) {
            // Half of a line on the border lies outside of the screen.
            fun line(width: Dp, color: Color) =
                drawRoundRect(color, cornerRadius = CornerRadius(corner.toFloat()), style = Stroke(width.toPx() * 2))

            val swell = 1f + ui.value.micLevel // read while drawing: the level moves thirty times a second
            for (width in GLOW) line(width * swell, HELD_COLOR.copy(alpha = 0.13f))
            line(6.dp, Color.Black.copy(alpha = 0.4f)) // so that it stands out from a bright sky too
            line(4.dp, HELD_COLOR)
        }
    }
}

private val GLOW = listOf(28.dp, 20.dp, 13.dp, 8.dp)
