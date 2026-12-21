package io.github.yhzion.velody.ui.orb

import androidx.compose.animation.core.animateFloatAsState

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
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
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceState
import kotlin.math.min
import kotlin.math.sin

private const val TWO_PI = 2f * Math.PI.toFloat()
private const val IDLE_FRAME_NANOS = 40_000_000L
private const val BURST_SECONDS = 1.3f

private fun orbColor(value: Long): Color = Color(value.toInt())

/**
 * The orb: a voice-woven sphere with a small expressive face, shape-shifting props
 * and the tap/continuous interaction cues.
 *
 * The boss's voice (micLevel/micWave) lights the outer threads in the first palette
 * colour; Velody's voice (voiceLevel/voiceWave) ripples the inner threads and tints the
 * core in the third palette colour. While idle the frame loop drops to ~25 fps and the
 * thread paths are drawn from a cached weave with a single animated phase.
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

    val field = remember { OrbThreadField() }
    val cache = remember { OrbDrawCache(field) }
    val brushes = remember(color0, color1, color2) { OrbBrushes(color0, color1, color2) }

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
                val fastNow = fast.value
                if (fastNow || frame - lastEmit >= IDLE_FRAME_NANOS) {
                    lastEmit = frame
                    timeState.floatValue = (frame - start) / 1_000_000_000f
                }
            }
        }
    }

    val theme = state.scene.theme
    val decoration = state.scene.decoration
    val particles = state.scene.particles
    val storm = theme == "storm"
    val snowTheme = theme == "christmas" || decoration == "santa_hat"
    val rainTheme = theme == "rain" || theme == "storm"

    val initialQuiet = remember { theme == "default" && decoration == "none" }
    val lastKey = remember { mutableStateOf(if (initialQuiet) theme + "|" + decoration else "") }
    val morphStart = remember { mutableFloatStateOf(-100f) }
    val burstStart = remember { mutableFloatStateOf(-100f) }
    val morphSilhouette = remember { mutableStateOf(silhouetteFor(theme, decoration)) }
    LaunchedEffect(theme, decoration) {
        val key = theme + "|" + decoration
        if (key != lastKey.value) {
            lastKey.value = key
            morphSilhouette.value = silhouetteFor(theme, decoration)
            val now = timeState.floatValue
            morphStart.floatValue = now
            burstStart.floatValue = now
        }
    }

    val hatAlpha by animateFloatAsState(if (snowTheme) 1f else 0f, tween(500), label = "orb-hat")
    val umbrellaAlpha by animateFloatAsState(if (rainTheme) 1f else 0f, tween(500), label = "orb-umbrella")
    val phoneAlpha by animateFloatAsState(if (state.music.playing) 1f else 0f, tween(500), label = "orb-phone")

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
    val energy = state.scene.energy.toFloat()

    // Screen readers and switch access get the same two actions the gestures offer.
    val access = Modifier.semantics {
        role = Role.Button
        contentDescription = "벨로디. 누르면 한 번 묻고 답하고, 길게 누르면 연속 대화를 시작해요"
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
        val mic = micLevel.coerceIn(0f, 1f)
        val voice = voiceLevel.coerceIn(0f, 1f)
        val breath = 1f + 0.03f * sin(t * TWO_PI / 3.8f)
        val baseR = minDim / 2f * 0.66f * breath * (1f + 0.05f * mic + 0.08f * voice + 0.02f * energy)
        val weight = morphWeight(t - morphStart.floatValue)
        val silhouette = morphSilhouette.value
        val burstElapsed = t - burstStart.floatValue
        val burstProgress = when {
            particles == "confetti" -> (t % 1.4f) / 1.4f
            burstElapsed in 0f..BURST_SECONDS -> burstElapsed / BURST_SECONDS
            else -> -1f
        }
        translate(size.width / 2f, size.height / 2f) {
            scale(baseR, baseR, pivot = Offset.Zero) {
                drawOrbUnit(
                    t = t,
                    c0 = c0,
                    c1 = c1,
                    c2 = c2,
                    brushes = brushes,
                    cache = cache,
                    field = field,
                    mode = mode,
                    voiceState = voiceState,
                    micLevel = mic,
                    voiceLevel = voice,
                    micWave = micWave,
                    voiceWave = voiceWave,
                    silhouette = silhouette,
                    morphWeight = weight,
                    burstProgress = burstProgress,
                    hatAlpha = hatAlpha,
                    umbrellaAlpha = umbrellaAlpha,
                    headphoneAlpha = phoneAlpha,
                    storm = storm,
                )
            }
        }
    }
}
