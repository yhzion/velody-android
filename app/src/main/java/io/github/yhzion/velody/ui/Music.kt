package io.github.yhzion.velody.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.yhzion.velody.voice.MusicState
import io.github.yhzion.velody.voice.Scene
import io.github.yhzion.velody.voice.Track

/** Approval card for `music.offer`; approve/other call onCardAction with card id "music-offer". */
@Composable
fun MusicOfferCard(
    offer: List<Track>,
    scene: Scene,
    onAction: (String, String) -> Unit,
    modifier: Modifier = Modifier,
    maxListHeight: Dp = 360.dp,
) {
    val accent = argbColor(scene.accent)
    val textColor = argbColor(scene.text)
    CardSurface(accent = accent, modifier = modifier) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(
                Modifier
                    .size(width = 6.dp, height = 30.dp)
                    .clip(RoundedCornerShape(3.dp))
                    .background(accent),
            )
            Spacer(Modifier.width(12.dp))
            Text(
                text = if (offer.size > 1) "이 노래들로 틀어 드릴까요?" else "이 곡을 틀어 드릴까요?",
                color = textColor,
                fontSize = 28.sp,
                lineHeight = 34.sp,
                fontWeight = FontWeight.Bold,
            )
        }
        Spacer(Modifier.height(14.dp))
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = maxListHeight)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            offer.forEach { track ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(
                            text = track.title,
                            color = textColor,
                            fontSize = 22.sp,
                            lineHeight = 28.sp,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            text = track.artist,
                            color = textColor.copy(alpha = 0.72f),
                            fontSize = 20.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    if (track.durationMs > 0) {
                        Spacer(Modifier.width(8.dp))
                        Text(
                            text = formatDurationMs(track.durationMs),
                            color = textColor.copy(alpha = 0.65f),
                            fontSize = 20.sp,
                        )
                    }
                }
            }
        }
        Spacer(Modifier.height(16.dp))
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            VelodyActionButton(
                label = "좋아요, 재생",
                primary = true,
                accent = accent,
                textColor = textColor,
                modifier = Modifier.weight(1f),
                onClick = { onAction("music-offer", "approve") },
            )
            VelodyActionButton(
                label = "다른 곡",
                primary = false,
                accent = accent,
                textColor = textColor,
                modifier = Modifier.weight(1f),
                onClick = { onAction("music-offer", "other") },
            )
        }
    }
}

/** Kinetic lyric typography synced to `music.positionMs`. */
@Composable
fun KineticLyrics(music: MusicState, scene: Scene) {
    val track = music.current ?: return
    if (track.lyrics.isEmpty()) return
    val frame = lyricFrame(track.lyrics, music.positionMs) ?: return
    val textColor = argbColor(scene.text)
    val fontFamily = fontFamilyFor(scene.font)
    val shadow = TextStyle(
        shadow = Shadow(Color.Black.copy(alpha = 0.7f), Offset(0f, 2f), blurRadius = 10f),
    )
    Column(
        modifier = Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        if (frame.currentText.isNotEmpty()) {
            val revealed = frame.revealedChars.coerceIn(0, frame.currentText.length)
            val current = buildAnnotatedString {
                if (revealed > 0) {
                    withStyle(SpanStyle(color = textColor)) {
                        append(frame.currentText.substring(0, revealed))
                    }
                }
                if (revealed < frame.currentText.length) {
                    withStyle(SpanStyle(color = textColor.copy(alpha = 0.22f))) {
                        append(frame.currentText.substring(revealed))
                    }
                }
            }
            Text(
                text = current,
                fontSize = 32.sp,
                lineHeight = 40.sp,
                fontWeight = FontWeight.Bold,
                fontFamily = fontFamily,
                textAlign = TextAlign.Center,
                style = shadow,
            )
        } else if (frame.nextText != null) {
            Text(
                text = frame.nextText,
                color = textColor.copy(alpha = 0.5f),
                fontSize = 24.sp,
                lineHeight = 30.sp,
                fontFamily = fontFamily,
                textAlign = TextAlign.Center,
                style = shadow,
            )
        }
        frame.nextText?.takeIf { frame.currentText.isNotEmpty() && it.isNotBlank() }?.let { next ->
            Spacer(Modifier.height(6.dp))
            Text(
                text = next,
                color = textColor.copy(alpha = 0.45f),
                fontSize = 22.sp,
                lineHeight = 28.sp,
                fontFamily = fontFamily,
                textAlign = TextAlign.Center,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                style = shadow,
            )
        }
    }
}

/** Compact now-playing strip with pause/resume, next and stop controls. */
@Composable
fun NowPlayingStrip(
    music: MusicState,
    scene: Scene,
    onMusic: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val track = music.current ?: return
    val accent = argbColor(scene.accent)
    val textColor = argbColor(scene.text)
    val shape = RoundedCornerShape(22.dp)
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(shape)
            .background(Color(0xCC0B0F1A))
            .border(1.dp, accent.copy(alpha = 0.3f), shape)
            .padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            modifier = Modifier
                .size(34.dp)
                .clip(CircleShape)
                .background(Brush.radialGradient(listOf(accent, accent.copy(alpha = 0.35f)))),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                Modifier
                    .size(8.dp)
                    .clip(CircleShape)
                    .background(Color(0xFF0B0F1A)),
            )
        }
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f)) {
            Text(
                text = track.title,
                color = textColor,
                fontSize = 20.sp,
                lineHeight = 24.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                text = track.artist,
                color = textColor.copy(alpha = 0.72f),
                fontSize = 18.sp,
                lineHeight = 22.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Spacer(Modifier.width(6.dp))
        StripControl(if (music.playing) "일시정지" else "재생", accent) {
            onMusic(if (music.playing) "pause" else "resume")
        }
        StripControl("다음", accent) { onMusic("next") }
        StripControl("그만", accent) { onMusic("stop") }
    }
}

@Composable
private fun StripControl(label: String, accent: Color, onClick: () -> Unit) {
    Box(
        modifier = Modifier
            .clip(RoundedCornerShape(12.dp))
            .clickable(onClick = onClick)
            .padding(horizontal = 7.dp, vertical = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            color = accent,
            fontSize = 18.sp,
            fontWeight = FontWeight.SemiBold,
        )
    }
}
