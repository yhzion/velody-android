package io.github.yhzion.velody.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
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
