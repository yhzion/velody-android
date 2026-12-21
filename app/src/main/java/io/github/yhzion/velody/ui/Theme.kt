package io.github.yhzion.velody.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily

fun argbColor(value: Long): Color = Color(value.toInt())

fun fontFamilyFor(key: String): FontFamily = when (key) {
    "serif" -> FontFamily.Serif
    "mono" -> FontFamily.Monospace
    "rounded" -> FontFamily.SansSerif
    else -> FontFamily.SansSerif
}

private val VelodyColorScheme = darkColorScheme(
    primary = Color(0xFF7CD6F4),
    onPrimary = Color(0xFF06202B),
    primaryContainer = Color(0xFF17374A),
    onPrimaryContainer = Color(0xFFD7F3FF),
    secondary = Color(0xFFFF9EC7),
    onSecondary = Color(0xFF3A0A20),
    background = Color(0xFF05060A),
    onBackground = Color(0xFFF2F4FF),
    surface = Color(0xFF10131D),
    onSurface = Color(0xFFF2F4FF),
    surfaceVariant = Color(0xFF1B2030),
    onSurfaceVariant = Color(0xFFB7BED3),
    outline = Color(0xFF8B93AA),
    error = Color(0xFFFF9B9B),
    onError = Color(0xFF3B0000),
)

@Composable
fun VelodyTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = VelodyColorScheme, content = content)
}
