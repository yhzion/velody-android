package io.github.yhzion.velody.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.getTextLayoutResult
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.text
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import io.github.yhzion.velody.voice.VoiceControllerApi
import io.github.yhzion.velody.voice.readingMs
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop

private val LINE = 22.sp
private val PADDING = 12.dp

/** So many lines are shown over a song. */
private const val SMALL_LINES = 3
private val WITHIN_A_WORD = Regex("(?<=\\S)(?=[가-힣])|(?<=[가-힣])(?=\\S)")

/** Android breaks Korean between any two syllables: with a word joiner there, lines break at the spaces only. */
private fun wholeWords(text: String) = text.replace(WITHIN_A_WORD, "\u2060")

/**
 * What she says, written, while she is not heard: a card like [QuestionCard] at [wordsPlace]. It follows the end while
 * words come, unless he has scrolled up. Once she is [speaking] no more it stays long enough to be read and goes; while
 * his finger is on it, or it still rolls, it stays. A touch puts it away.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun WordsCard(controller: VoiceControllerApi, speaking: Boolean, asked: Boolean, player: Boolean, modifier: Modifier = Modifier) {
    val words by controller.part { it.words }
    BoxWithConstraints(modifier) {
        var cardSize by remember { mutableStateOf(IntSize.Zero) }
        val density = LocalDensity.current
        val w = with(density) { constraints.maxWidth.toDp() }
        val h = with(density) { constraints.maxHeight.toDp() }
        // The lines as they are laid out: with large letters their height is not what their sp would make of it.
        var layout by remember(words.answer) { mutableStateOf<TextLayoutResult?>(null) }
        fun heightThrough(line: Int) = layout?.let { with(density) { it.getLineBottom(line).toDp() } + PADDING * 2 }
        val place = wordsPlace(
            w, h, with(density) { cardSize.width.toDp() }, with(density) { cardSize.height.toDp() }, asked, player,
            small = layout?.takeIf { it.lineCount > SMALL_LINES }?.let { heightThrough(SMALL_LINES - 1) } ?: Dp.Infinity,
        )
        // Whole lines only: a card that follows the end would show half of one at its top.
        val tallest = (layout?.lineCount?.minus(1) ?: -1).downTo(0).firstNotNullOfOrNull { line ->
            heightThrough(line)?.takeIf { it <= place.maxHeight + 0.5.dp }
        } ?: place.maxHeight
        key(words.answer) { // a new answer starts at its top
            val scroll = rememberScrollState()
            val touch = remember { MutableInteractionSource() }
            val pressed by touch.collectIsPressedAsState()
            val held = pressed || scroll.isScrollInProgress
            var follow by remember { mutableStateOf(true) }
            val opened = remember { words.text }
            LaunchedEffect(scroll) {
                snapshotFlow { scroll.isScrollInProgress }.drop(1).collect { if (!it) follow = !scroll.canScrollForward }
            }
            LaunchedEffect(scroll.maxValue) {
                if (follow && !held && words.text != opened) scroll.scrollTo(scroll.maxValue)
            }
            // Counted only while he can see it: in his pocket nothing is read.
            val lifecycle = LocalLifecycleOwner.current.lifecycle
            LaunchedEffect(words.text, speaking, held) {
                if (speaking || held) return@LaunchedEffect
                lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
                    delay(readingMs(words.text))
                    controller.putWordsAway()
                }
            }
            Column(
                modifier = Modifier
                    .offset { IntOffset(with(density) { place.x.roundToPx() }, with(density) { place.y.roundToPx() }) }
                    .width(place.maxWidth)
                    .heightIn(max = tallest)
                    .onSizeChanged { cardSize = it }
                    .testTag("words")
                    .clip(RoundedCornerShape(24.dp))
                    .background(Color(0xFF141624).copy(alpha = 0.94f))
                    // A long press is a finger that rests while he reads: it puts nothing away.
                    .combinedClickable(
                        interactionSource = touch, indication = null, onClickLabel = "Dismiss",
                        onLongClick = {}, onClick = controller::putWordsAway,
                    )
                    .semantics { liveRegion = LiveRegionMode.Polite }
                    // Outside the scroll: a half line is cut off within the card, not by its round corners.
                    .padding(vertical = PADDING)
                    .verticalScroll(scroll)
                    .padding(horizontal = 16.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                val plain = words.text.trim()
                val shown = remember(plain) { wholeWords(plain) }
                var long by remember { mutableStateOf(false) }
                Text(
                    shown, color = Color.White, fontSize = 15.sp, lineHeight = LINE,
                    // More than two centred lines are hard to read.
                    textAlign = if (long) TextAlign.Start else TextAlign.Center,
                    onTextLayout = {
                        layout = it
                        long = it.lineCount > 2
                    },
                    // A screen reader is given her words as they are, without the joiners.
                    modifier = Modifier.fillMaxWidth().clearAndSetSemantics {
                        text = AnnotatedString(plain)
                        getTextLayoutResult { results -> layout?.let(results::add) != null }
                    },
                )
            }
        }
    }
}
