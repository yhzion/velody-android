package io.github.yhzion.velody.ui

import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.SpanStyle
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import io.github.yhzion.velody.voice.Block
import io.github.yhzion.velody.voice.Card
import io.github.yhzion.velody.voice.CardAction
import io.github.yhzion.velody.voice.Scene
import java.util.Locale
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.roundToInt
import kotlinx.coroutines.launch

@Composable
fun CardSurface(
    accent: Color,
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        modifier = modifier
            .clip(RoundedCornerShape(26.dp))
            .background(Color(0xE60B0F1A))
            .border(1.dp, accent.copy(alpha = 0.4f), RoundedCornerShape(26.dp))
            .padding(22.dp),
        content = content,
    )
}

@Composable
internal fun VelodyActionButton(
    label: String,
    primary: Boolean,
    accent: Color,
    textColor: Color,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val accentArgb = accent.toArgb().toLong() and 0xFFFFFFFFL
    val foreground = if (primary) argbColor(contrastTextOn(accentArgb)) else textColor
    val shape = RoundedCornerShape(18.dp)
    Box(
        modifier = modifier
            .clip(shape)
            .background(if (primary) accent else Color.White.copy(alpha = 0.06f))
            .then(if (primary) Modifier else Modifier.border(1.5.dp, accent.copy(alpha = 0.65f), shape))
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 14.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = label,
            color = foreground,
            fontSize = 20.sp,
            lineHeight = 25.sp,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * The active briefing card. Blocks reveal progressively; horizontal swipe dismisses.
 */
@Composable
fun ActiveCard(
    card: Card,
    scene: Scene,
    onAction: (String, String) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val accent = argbColor(parseHexColor(card.accent, scene.accent))
    val textColor = argbColor(scene.text)

    val elapsedState = remember(card.id) { mutableLongStateOf(0L) }
    val blockCount = card.blocks.size
    LaunchedEffect(card.id, blockCount) {
        if (blockCount <= 0) return@LaunchedEffect
        val base = elapsedState.longValue
        val total = totalCardRevealMs(
            card.blocks,
            CARD_STAGGER_MS,
            CARD_BLOCK_DURATION_MS,
            LIST_ITEM_STAGGER_MS,
            LIST_ITEM_DURATION_MS,
        )
        if (base >= total) return@LaunchedEffect
        var start = 0L
        while (true) {
            var done = false
            withFrameNanos { frame ->
                if (start == 0L) start = frame
                val elapsed = base + (frame - start) / 1_000_000L
                elapsedState.longValue = elapsed
                done = elapsed >= total
            }
            if (done) break
        }
    }

    val density = LocalDensity.current
    val thresholdPx = with(density) { 96.dp.toPx() }
    var cardWidthPx by remember(card.id) { mutableIntStateOf(0) }
    var offsetX by remember(card.id) { mutableFloatStateOf(0f) }
    var settling by remember(card.id) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val currentOnDismiss by rememberUpdatedState(onDismiss)
    val currentOnAction by rememberUpdatedState(onAction)

    val dragModifier = Modifier.pointerInput(card.id, thresholdPx) {
        detectHorizontalDragGestures(
            onDragEnd = {
                scope.launch {
                    val limit = max(cardWidthPx.toFloat(), thresholdPx * 3f)
                    if (abs(offsetX) > thresholdPx) {
                        settling = true
                        val target = if (offsetX > 0f) limit else -limit
                        animate(initialValue = offsetX, targetValue = target, animationSpec = tween(180)) { value, _ ->
                            offsetX = value
                        }
                        currentOnDismiss()
                    } else {
                        settling = true
                        animate(initialValue = offsetX, targetValue = 0f, animationSpec = tween(220)) { value, _ ->
                            offsetX = value
                        }
                        settling = false
                    }
                }
            },
            onDragCancel = {
                scope.launch {
                    settling = true
                    animate(initialValue = offsetX, targetValue = 0f, animationSpec = tween(220)) { value, _ ->
                        offsetX = value
                    }
                    settling = false
                }
            },
            onHorizontalDrag = { change, dragAmount ->
                if (!settling) {
                    change.consume()
                    val limit = max(cardWidthPx.toFloat(), thresholdPx * 2f)
                    offsetX = (offsetX + dragAmount).coerceIn(-limit, limit)
                }
            },
        )
    }

    val widthForMotion = max(cardWidthPx.toFloat(), 1f)
    val rotation = (offsetX / widthForMotion) * 6f
    val dragAlpha = (1f - abs(offsetX) / (widthForMotion * 2f)).coerceIn(0.35f, 1f)

    Box(
        modifier = modifier
            .fillMaxWidth()
            .onSizeChanged { cardWidthPx = it.width }
            .graphicsLayer {
                translationX = offsetX
                rotationZ = rotation
                alpha = dragAlpha
            }
            .then(dragModifier),
    ) {
        CardSurface(accent = accent, modifier = Modifier.fillMaxWidth()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(
                    Modifier
                        .size(width = 6.dp, height = 30.dp)
                        .clip(RoundedCornerShape(3.dp))
                        .background(accent),
                )
                Spacer(Modifier.width(12.dp))
                Text(
                    text = card.title,
                    color = textColor,
                    fontSize = 30.sp,
                    lineHeight = 36.sp,
                    fontWeight = FontWeight.Bold,
                    modifier = Modifier.weight(1f),
                )
                Box(
                    Modifier
                        .size(44.dp)
                        .clip(CircleShape)
                        .clickable { currentOnDismiss() }
                        .semantics {
                            contentDescription = "카드 닫기"
                            role = Role.Button
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Canvas(Modifier.size(16.dp)) {
                        val ink = textColor.copy(alpha = 0.6f)
                        val stroke = 2.dp.toPx()
                        drawLine(ink, Offset.Zero, Offset(size.width, size.height), stroke, StrokeCap.Round)
                        drawLine(ink, Offset(size.width, 0f), Offset(0f, size.height), stroke, StrokeCap.Round)
                    }
                }
            }
            card.subtitle?.takeIf { it.isNotBlank() }?.let { subtitle ->
                Spacer(Modifier.height(6.dp))
                Text(
                    text = subtitle,
                    color = textColor.copy(alpha = 0.76f),
                    fontSize = 20.sp,
                    lineHeight = 27.sp,
                )
            }
            Spacer(Modifier.height(16.dp))

            val perRow = if (cardWidthPx > 0 && with(LocalDensity.current) { cardWidthPx.toDp() } >= 640.dp) 4 else 2
            val rows = remember(card.blocks, perRow) { blockRows(card.blocks, perRow) }
            Column(Modifier.fillMaxWidth()) {
                val elapsed = elapsedState.longValue
                val visible = visibleBlockCount(card.blocks.size, elapsed, CARD_STAGGER_MS)
                for (row in rows) {
                    if (row.first() >= visible) break
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                        for (index in row) {
                            val fraction = if (index < visible) {
                                blockRevealFraction(index, elapsed, CARD_STAGGER_MS, CARD_BLOCK_DURATION_MS)
                            } else {
                                0f
                            }
                            Box(
                                Modifier
                                    .weight(1f)
                                    .graphicsLayer {
                                        alpha = fraction
                                        translationY = (1f - fraction) * 18.dp.toPx()
                                    },
                            ) {
                                BlockContent(
                                    block = card.blocks[index],
                                    fraction = fraction,
                                    blockElapsedMs = elapsed - index * CARD_STAGGER_MS,
                                    accent = accent,
                                    textColor = textColor,
                                    scene = scene,
                                    onAction = { actionId -> currentOnAction(card.id, actionId) },
                                )
                            }
                        }
                        if (row.size < perRow && card.blocks[row.first()] is Block.Metric) {
                            repeat(perRow - row.size) { Spacer(Modifier.weight(1f)) }
                        }
                    }
                    Spacer(Modifier.height(14.dp))
                }
            }
        }
    }
}

@Composable
private fun BlockContent(
    block: Block,
    fraction: Float,
    blockElapsedMs: Long,
    accent: Color,
    textColor: Color,
    scene: Scene,
    onAction: (String) -> Unit,
) {
    when (block) {
        is Block.Text -> BlockText(block, textColor)
        is Block.Metric -> BlockMetric(block, fraction, textColor)
        is Block.BarChart -> BlockBarChart(block, fraction, accent, textColor)
        is Block.LineChart -> BlockLineChart(block, fraction, accent, textColor)
        is Block.ListBlock -> BlockList(block, blockElapsedMs, accent, textColor)
        is Block.Actions -> BlockActions(block, accent, textColor, onAction)
        is Block.Progress -> BlockProgress(block, fraction, accent, textColor)
    }
}

@Composable
private fun BlockText(block: Block.Text, textColor: Color) {
    val fontSize = when (block.size) {
        "l" -> 25.sp
        "s" -> 20.sp
        else -> 22.sp
    }
    val lineHeight = when (block.size) {
        "l" -> 34.sp
        "s" -> 27.sp
        else -> 30.sp
    }
    Text(
        text = block.text,
        color = textColor,
        fontSize = fontSize,
        lineHeight = lineHeight,
    )
}

@Composable
private fun BlockMetric(block: Block.Metric, fraction: Float, textColor: Color) {
    Column(Modifier.fillMaxWidth()) {
        Text(
            text = block.label,
            color = textColor.copy(alpha = 0.78f),
            fontSize = 20.sp,
            lineHeight = 26.sp,
        )
        Spacer(Modifier.height(4.dp))
        Row(verticalAlignment = Alignment.Bottom) {
            val unit = block.unit?.takeIf { it.isNotBlank() }
            val value = buildAnnotatedString {
                append(countUpDisplay(block.value, fraction))
                if (unit != null) {
                    withStyle(
                        SpanStyle(
                            fontSize = 22.sp,
                            color = textColor.copy(alpha = 0.8f)
                        )
                    ) { append("\u00A0$unit") }
                }
            }
            // One autosizing line: long values ("3.2 m/s") shrink to fit instead of being clipped.
            BasicText(
                text = value,
                style = LocalTextStyle.current.copy(
                    color = textColor, fontSize = 48.sp, lineHeight = 52.sp, fontWeight = FontWeight.Bold,
                ),
                maxLines = 1,
                autoSize = TextAutoSize.StepBased(minFontSize = 18.sp, maxFontSize = 48.sp, stepSize = 2.sp),
                modifier = Modifier.weight(1f, fill = false),
            )
            when (block.trend) {
                "up" -> TrendGlyph("▲", Color(0xFF7BE3A1))
                "down" -> TrendGlyph("▼", Color(0xFFFF9B9B))
                "flat" -> TrendGlyph("–", textColor.copy(alpha = 0.7f))
                else -> Unit
            }
        }
    }
}

@Composable
private fun TrendGlyph(symbol: String, color: Color) {
    Spacer(Modifier.width(10.dp))
    Text(
        text = symbol,
        color = color,
        fontSize = 24.sp,
        modifier = Modifier.padding(bottom = 8.dp),
    )
}

@Composable
private fun BlockBarChart(block: Block.BarChart, fraction: Float, accent: Color, textColor: Color) {
    if (block.items.isEmpty()) return
    val values = block.items.map { it.second }
    val current = interpolateValues(values, fraction)
    val maxValue = values.maxOrNull()?.coerceAtLeast(0.0) ?: 0.0
    val compact = block.items.size > 6
    Column(Modifier.fillMaxWidth()) {
        if (compact) {
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                block.items.forEachIndexed { index, item ->
                    BarColumn(
                        label = item.first,
                        shownValue = current.getOrElse(index) { 0.0 },
                        maxValue = maxValue,
                        accent = accent,
                        textColor = textColor,
                        modifier = Modifier.width(56.dp),
                    )
                }
            }
        } else {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                block.items.forEachIndexed { index, item ->
                    BarColumn(
                        label = item.first,
                        shownValue = current.getOrElse(index) { 0.0 },
                        maxValue = maxValue,
                        accent = accent,
                        textColor = textColor,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
        block.unit?.takeIf { it.isNotBlank() }?.let { unit ->
            Spacer(Modifier.height(4.dp))
            Text(
                text = unit,
                color = textColor.copy(alpha = 0.65f),
                fontSize = 20.sp,
            )
        }
    }
}

@Composable
private fun BarColumn(
    label: String,
    shownValue: Double,
    maxValue: Double,
    accent: Color,
    textColor: Color,
    modifier: Modifier = Modifier,
) {
    val fraction = if (maxValue > 0.0) (shownValue / maxValue).coerceIn(0.0, 1.0).toFloat() else 0f
    Column(modifier = modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.fillMaxWidth().height(26.dp), contentAlignment = Alignment.TopCenter) {
            if (shownValue > 0.0) {
                Text(
                    text = formatNumberShort(shownValue),
                    color = textColor.copy(alpha = 0.7f),
                    fontSize = 20.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Spacer(Modifier.height(4.dp))
        Box(
            modifier = Modifier.width(28.dp).height(120.dp),
            contentAlignment = Alignment.BottomCenter,
        ) {
            Box(
                Modifier
                    .fillMaxWidth()
                    .height((120f * fraction).coerceAtLeast(2f).dp)
                    .clip(RoundedCornerShape(topStart = 6.dp, topEnd = 6.dp))
                    .background(Brush.verticalGradient(listOf(accent, accent.copy(alpha = 0.55f)))),
            )
        }
        Spacer(Modifier.height(6.dp))
        Text(
            text = label,
            color = textColor.copy(alpha = 0.85f),
            fontSize = 20.sp,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

private fun formatNumberShort(value: Double): String {
    if (abs(value - value.roundToInt()) < 0.05) return value.roundToInt().toString()
    return String.format(Locale.US, "%.1f", value)
}

@Composable
private fun BlockLineChart(block: Block.LineChart, fraction: Float, accent: Color, textColor: Color) {
    val values = block.points.map { it.second }
    Column(Modifier.fillMaxWidth()) {
        Canvas(Modifier.fillMaxWidth().height(150.dp)) {
            val points = lineChartPoints(values, fraction, size.width, size.height, padding = 10.dp.toPx())
            if (points.size >= 2) {
                val path = Path()
                points.forEachIndexed { index, point ->
                    if (index == 0) path.moveTo(point.first, point.second) else path.lineTo(point.first, point.second)
                }
                drawPath(
                    path = path,
                    color = accent,
                    style = Stroke(width = 3.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round),
                )
                val last = points.last()
                drawCircle(
                    color = accent.copy(alpha = 0.25f),
                    radius = 10.dp.toPx(),
                    center = Offset(last.first, last.second)
                )
                drawCircle(color = accent, radius = 5.dp.toPx(), center = Offset(last.first, last.second))
            } else if (points.size == 1) {
                drawCircle(
                    color = accent,
                    radius = 5.dp.toPx(),
                    center = Offset(points.first().first, points.first().second)
                )
            }
        }
        if (block.points.isNotEmpty()) {
            val labels = remember(block.points, block.unit) { lineChartLabels(block.points, block.unit) }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                Text(text = labels.start, color = textColor.copy(alpha = 0.85f), fontSize = 20.sp)
                if (block.points.size > 2) {
                    Text(text = labels.range, color = textColor.copy(alpha = 0.6f), fontSize = 20.sp)
                }
                if (block.points.size > 1) {
                    Text(text = labels.end, color = textColor.copy(alpha = 0.85f), fontSize = 20.sp)
                }
            }
        }
    }
}

@Composable
private fun BlockList(block: Block.ListBlock, blockElapsedMs: Long, accent: Color, textColor: Color) {
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        block.items.forEachIndexed { index, item ->
            val reveal = listItemRevealFraction(index, blockElapsedMs)
            if (reveal > 0f) {
                Row(
                    modifier = Modifier.fillMaxWidth().graphicsLayer {
                        alpha = reveal
                        translationX = (1f - reveal) * 24.dp.toPx()
                    },
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(
                        Modifier
                            .size(8.dp)
                            .clip(CircleShape)
                            .background(accent),
                    )
                    Spacer(Modifier.width(10.dp))
                    Column(Modifier.weight(1f)) {
                        Text(
                            text = item.title,
                            color = textColor,
                            fontSize = 22.sp,
                            lineHeight = 28.sp,
                            fontWeight = FontWeight.SemiBold,
                        )
                        item.subtitle?.takeIf { it.isNotBlank() }?.let { subtitle ->
                            Text(
                                text = subtitle,
                                color = textColor.copy(alpha = 0.72f),
                                fontSize = 20.sp,
                                lineHeight = 26.sp,
                            )
                        }
                    }
                    item.status?.takeIf { it.isNotBlank() }?.let { status ->
                        Spacer(Modifier.width(8.dp))
                        Box(
                            Modifier
                                .clip(RoundedCornerShape(50))
                                .background(accent.copy(alpha = 0.18f))
                                .padding(horizontal = 10.dp, vertical = 5.dp),
                        ) {
                            Text(
                                text = status,
                                color = accent,
                                fontSize = 20.sp,
                                fontWeight = FontWeight.Medium,
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun BlockActions(
    block: Block.Actions,
    accent: Color,
    textColor: Color,
    onAction: (String) -> Unit,
) {
    if (block.actions.isEmpty()) return
    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        block.actions.chunked(2).forEach { rowActions ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                rowActions.forEach { action ->
                    CardActionButton(
                        action = action,
                        accent = accent,
                        textColor = textColor,
                        modifier = Modifier.weight(1f),
                        onClick = { onAction(action.id) },
                    )
                }
                if (rowActions.size == 1) Spacer(Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun CardActionButton(
    action: CardAction,
    accent: Color,
    textColor: Color,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    VelodyActionButton(
        label = action.label,
        primary = action.style == "primary",
        accent = accent,
        textColor = textColor,
        modifier = modifier,
        onClick = onClick,
    )
}

@Composable
private fun BlockProgress(block: Block.Progress, fraction: Float, accent: Color, textColor: Color) {
    val target = block.value.coerceIn(0.0, 1.0)
    val shown = (target * fraction).toFloat().coerceIn(0f, 1f)
    Column(Modifier.fillMaxWidth()) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = block.label,
                color = textColor,
                fontSize = 20.sp,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = "${(shown * 100f).roundToInt()}%",
                color = textColor,
                fontSize = 24.sp,
                fontWeight = FontWeight.Bold,
            )
        }
        Spacer(Modifier.height(8.dp))
        Box(
            Modifier
                .fillMaxWidth()
                .height(14.dp)
                .clip(RoundedCornerShape(7.dp))
                .background(Color.White.copy(alpha = 0.12f)),
        ) {
            Box(
                Modifier
                    .fillMaxWidth(shown)
                    .height(14.dp)
                    .clip(RoundedCornerShape(7.dp))
                    .background(accent),
            )
        }
    }
}
