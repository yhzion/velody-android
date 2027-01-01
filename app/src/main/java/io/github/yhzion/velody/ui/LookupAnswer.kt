package io.github.yhzion.velody.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import io.github.yhzion.velody.tasks.TaskControl

private val AnswerShape = RoundedCornerShape(18.dp)

/** Draw below the clock strip, in the scene's own window. No Surface, scrim or input modifiers. */
@Composable
internal fun LookupAnswer(tasks: TaskControl, owner: Int, line: String) {
    // Remembered after the shared secure effect, disposed before it. No exit animation outlives the lock.
    DisposableEffect(tasks, owner, line) {
        tasks.lookupAttached()
        onDispose { tasks.lookupDetached() }
    }
    CompositionLocalProvider(LocalSaveableStateRegistry provides null) {
        Box(
            Modifier.fillMaxWidth().windowInsetsPadding(WindowInsets.displayCutout)
                .padding(start = 16.dp, end = 16.dp, top = 54.dp)
                .drawWithContent { if (tasks.lookupVisible(owner, line)) drawContent() },
            contentAlignment = Alignment.TopCenter,
        ) {
            Text(
                text = line,
                style = MaterialTheme.typography.bodyLarge.copy(lineBreak = LineBreak.Heading),
                color = Color(0xFFF7FAFF),
                fontSize = 17.sp, lineHeight = 1.4.em, letterSpacing = 0.sp,
                fontWeight = FontWeight.Medium, textAlign = TextAlign.Center,
                modifier = Modifier.widthIn(max = 520.dp)
                    .background(Color(0xF211162A), AnswerShape)
                    .border(1.dp, Color(0x405F96DB), AnswerShape)
                    .padding(horizontal = 18.dp, vertical = 12.dp),
            )
        }
    }
}
