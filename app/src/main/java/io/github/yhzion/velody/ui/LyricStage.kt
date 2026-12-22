package io.github.yhzion.velody.ui

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameMillis
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.GraphicsLayerScope
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.yhzion.velody.voice.MusicState
import io.github.yhzion.velody.voice.Scene
import kotlin.math.PI
import kotlin.math.sin

/** Height of the stage the sung line plays on. */
val LYRIC_STAGE_HEIGHT = 240.dp

/**
 * Lyrics as motion graphics: the words of the sung line fly in one by one in this song's own
 * motion, the line's key word larger and in the accent colour, and a finished line drifts up and
 * fades as the next one arrives.
 */
@Composable
fun LyricStage(music: MusicState, scene: Scene, modifier: Modifier = Modifier) {
    val track = music.current ?: return
    if (track.lyrics.isEmpty()) return
    // The phone reports the position every 250 ms; the motion needs it on every frame.
    var positionMs by remember(track.id) { mutableLongStateOf(music.positionMs) }
    LaunchedEffect(track.id, music.positionMs, music.playing) {
        val base = music.positionMs
        positionMs = base
        if (!music.playing) return@LaunchedEffect
        val start = withFrameMillis { it }
        while (true) withFrameMillis { now -> positionMs = base + (now - start) }
    }
    val frame = lyricFrame(track.lyrics, positionMs) ?: return
    val motion = remember(track.id) { lyricMotionFor(track.id) }
    val textColor = argbColor(scene.text)
    val accent = argbColor(scene.accent)
    val fontFamily = fontFamilyFor(scene.font)
    val style = TextStyle(shadow = Shadow(Color.Black.copy(alpha = 0.6f), Offset(0f, 3f), blurRadius = 14f))

    Column(modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.fillMaxWidth().height(LYRIC_STAGE_HEIGHT), contentAlignment = Alignment.Center) {
            AnimatedContent(
                targetState = frame.currentIndex,
                transitionSpec = {
                    EnterTransition.None togetherWith
                            (fadeOut(tween(280)) + slideOutVertically(tween(360)) { -it / 2 })
                },
                label = "lyric-line",
            ) { index ->
                val words = remember(track.id, index) { lyricWords(track.lyrics, index) }
                val lineStart = track.lyrics.getOrNull(index)?.timeMs ?: 0L
                FlowRow(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
                    verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically),
                ) {
                    for (word in words) {
                        val entered = wordEntrance(positionMs - lineStart - word.atMs)
                        Text(
                            text = word.text,
                            color = if (word.stressed) accent else textColor,
                            fontSize = if (word.stressed) 44.sp else 34.sp,
                            lineHeight = if (word.stressed) 50.sp else 42.sp,
                            fontWeight = if (word.stressed) FontWeight.Black else FontWeight.Bold,
                            fontFamily = fontFamily,
                            style = style,
                            modifier = Modifier.graphicsLayer { wordMotion(motion, entered) },
                        )
                    }
                }
            }
        }
        frame.nextText?.takeIf { it.isNotBlank() }?.let { next ->
            Text(
                text = next,
                color = textColor.copy(alpha = 0.42f),
                fontSize = 20.sp,
                lineHeight = 26.sp,
                fontFamily = fontFamily,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                style = style,
            )
        }
    }
}

private fun GraphicsLayerScope.wordMotion(motion: LyricMotion, entered: Float) {
    val rest = 1f - entered
    alpha = entered
    when (motion) {
        LyricMotion.RISE -> {
            translationY = rest * 36.dp.toPx()
            scaleX = 0.92f + 0.08f * entered
            scaleY = scaleX
        }

        LyricMotion.POP -> {
            val scale = 0.3f + 0.7f * entered + 0.18f * sin(entered * PI.toFloat())
            scaleX = scale
            scaleY = scale
        }

        LyricMotion.SLIDE -> {
            translationX = -rest * 56.dp.toPx()
            rotationZ = -8f * rest
        }

        LyricMotion.FLIP -> {
            rotationX = 90f * rest
            cameraDistance = 12f * density
        }
    }
}
