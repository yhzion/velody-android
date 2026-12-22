package io.github.yhzion.velody.ui.orb

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.onLongClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceState
import kotlin.math.min
import kotlin.math.sin

private const val TWO_PI = 2f * Math.PI.toFloat()
private const val IDLE_FRAME_NANOS = 40_000_000L

/** The body's radius as a part of half the canvas; the rest is room for its glow. */
const val ORB_BODY = 0.66f

// The colours of the page's own resting Velody, so that one can dissolve into the other.
private val BOSS_COLOR = Color(0xFF9FE8FF)
private val BODY_COLOR = Color(0xFFB8A6FF)
private val VOICE_COLOR = Color(0xFFFF9EC7)

/**
 * The orb: a voice-woven sphere with a small expressive face and the tap/continuous cues.
 * It is Velody whenever the generated page is not there to draw it.
 *
 * The boss's voice (micLevel/micWave) lights the outer threads; Velody's voice
 * (voiceLevel/voiceWave) ripples the inner threads and tints the core. While idle the frame
 * loop drops to ~25 fps and the thread paths are drawn from a cached weave.
 */
@Composable
fun Orb(
    state: UiState,
    modifier: Modifier = Modifier,
    onTap: () -> Unit = {},
    onLongPress: () -> Unit = {},
) {
    val field = remember { OrbThreadField() }
    val cache = remember { OrbDrawCache(field) }
    val brushes = remember { OrbBrushes(BOSS_COLOR, BODY_COLOR, VOICE_COLOR) }

    val timeState = remember { mutableFloatStateOf(0f) }
    val fast = rememberUpdatedState(
        state.micLevel > 0.012f || state.voiceLevel > 0.012f ||
                state.state == VoiceState.THINKING || state.state == VoiceState.SPEAKING,
    )
    LaunchedEffect(Unit) {
        var start = 0L
        var lastEmit = 0L
        while (true) {
            withFrameNanos { frame ->
                if (start == 0L) start = frame
                if (fast.value || frame - lastEmit >= IDLE_FRAME_NANOS) {
                    lastEmit = frame
                    timeState.floatValue = (frame - start) / 1_000_000_000f
                }
            }
        }
    }

    val headphoneAlpha by animateFloatAsState(if (state.music.playing) 1f else 0f, tween(500), label = "orb-phone")

    val currentOnTap by rememberUpdatedState(onTap)
    val currentOnLongPress by rememberUpdatedState(onLongPress)
    val gestures = Modifier.pointerInput(Unit) {
        detectTapGestures(
            onTap = { currentOnTap() },
            onLongPress = { currentOnLongPress() },
        )
    }

    // Screen readers and switch access get the same two actions the gestures offer.
    val access = Modifier.semantics {
        role = Role.Button
        contentDescription = "슬라임. 누르면 한 번 묻고 답하고, 길게 누르면 연속 대화를 시작해요"
        onClick {
            currentOnTap()
            true
        }
        onLongClick {
            currentOnLongPress()
            true
        }
    }
    Canvas(modifier.fillMaxSize().then(gestures).then(access)) {
        val minDim = min(size.width, size.height)
        if (minDim <= 0f) return@Canvas
        val t = timeState.floatValue
        val mic = state.micLevel.coerceIn(0f, 1f)
        val voice = state.voiceLevel.coerceIn(0f, 1f)
        val breath = 1f + 0.03f * sin(t * TWO_PI / 3.8f)
        val bodyRadius = minDim / 2f * ORB_BODY * breath * (1f + 0.05f * mic + 0.08f * voice)
        translate(size.width / 2f, size.height / 2f) {
            scale(bodyRadius, bodyRadius, pivot = Offset.Zero) {
                drawOrbUnit(
                    t = t,
                    c0 = BOSS_COLOR,
                    c1 = BODY_COLOR,
                    c2 = VOICE_COLOR,
                    brushes = brushes,
                    cache = cache,
                    field = field,
                    mode = state.mode,
                    voiceState = state.state,
                    micLevel = mic,
                    voiceLevel = voice,
                    micWave = state.micWave,
                    voiceWave = state.voiceWave,
                    headphoneAlpha = headphoneAlpha,
                )
            }
        }
    }
}
