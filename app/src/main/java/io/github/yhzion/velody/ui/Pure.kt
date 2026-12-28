package io.github.yhzion.velody.ui

import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import io.github.yhzion.velody.ui.orb.ORB_BODY
import io.github.yhzion.velody.voice.Settings
import java.time.LocalDateTime
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlin.math.min

// ---- Orb layout ----

data class OrbLayout(val centerX: Float, val centerY: Float, val radius: Float)

/** The native orb in pixels: its body lies exactly where the page's own Velody rests, so one dissolves into the other. */
fun orbLayout(width: Float, height: Float): OrbLayout =
    OrbLayout(width / 2f, height * 0.46f, min(width, height) * 0.13f / ORB_BODY)

/** Where the native question card goes, in dp: the same rule as the page's (`questionPlace` in stage.js). */
data class CardPlace(val x: Dp, val y: Dp, val maxWidth: Dp, val maxHeight: Dp, val side: Boolean)

/** The short side of the screen, centre of the width, 46 % of the height, 13 % of the short side, 15 % more for her touch area: where the page's
 * own Velody rests, and the native orb's. */
fun orbTouchBottom(width: Dp, height: Dp): Dp = height * 0.46f + minOf(width, height) * 0.13f * 1.15f

/** A waiting question takes a place of its own so nothing it covers is blocked: under a portrait screen it sits above the
 * mode switch, clear of the orb and of the caption; on a wide screen it is a column at the right, away from Velody
 * (centre of the width, 46 % of the height) and her touch area. */
fun questionPlace(width: Dp, height: Dp, cardWidth: Dp, cardHeight: Dp, lift: Dp = 110.dp): CardPlace = run {
    fun least(a: Dp, b: Dp): Dp = if (a < b) a else b
    fun floor(value: Dp): Dp = if (value < 0.dp) 0.dp else value
    val side = width > height
    val maxWidth = if (side) least(300.dp, width * 0.34f) else width - 24.dp
    val w = least(cardWidth, maxWidth)
    // The card never covers Velody or her touch area, whatever it has to say: beyond this it scrolls.
    val maxHeight = if (side) height - 48.dp - 8.dp else floor(height - lift - 8.dp - orbTouchBottom(width, height))
    val h = least(cardHeight, maxHeight)
    if (side) {
        // Under the strip of the clock and the gear, vertically centred in what is left.
        CardPlace(width - w - 12.dp, floor(48.dp + (height - 48.dp - h) / 2f), maxWidth, maxHeight, true)
    } else {
        CardPlace((width - w) / 2f, floor(height - lift - h), maxWidth, maxHeight, false)
    }
}

/**
 * Where her written words go, in dp. Alone, where the question card would be. With a waiting question they step aside:
 * above Velody on a tall screen, to the left on a wide one. Over a song they are small and keep off the player's deck at
 * the top left, its transport and its stop button; [small] is how tall they may be there. Lines longer than on a phone
 * are hard to read, so on a wide card they are not.
 */
fun wordsPlace(width: Dp, height: Dp, cardWidth: Dp, cardHeight: Dp, asked: Boolean, player: Boolean, small: Dp = 112.dp): CardPlace {
    val asQuestion = questionPlace(width, height, minOf(cardWidth, 560.dp), cardHeight)
    val alone = asQuestion.copy(maxWidth = minOf(asQuestion.maxWidth, 560.dp))
    if (!asked && !player) return alone
    val w = minOf(cardWidth, alone.maxWidth)
    val top = if (player && (asked || !alone.side)) 168.dp else 84.dp
    val bottom = when {
        alone.side -> height - if (player) 100.dp else 8.dp
        asked -> height * 0.46f - minOf(width, height) * 0.13f * 1.15f - 8.dp // above her touch area
        else -> height - 176.dp // above the transport
    }
    val room = maxOf(bottom - top, 0.dp)
    // Never more than 112 dp there, whatever [small] asks.
    val maxHeight = if (player) minOf(room, small, 112.dp) else room
    val x = when {
        !alone.side -> (width - w) / 2f
        asked -> 12.dp
        else -> width - w - 12.dp
    }
    val y = if (!alone.side && !asked) maxOf(bottom - minOf(cardHeight, maxHeight), 0.dp) else top
    return CardPlace(x, y, alone.maxWidth, maxHeight, alone.side)
}

// ---- HUD ----

/**
 * How far the strip's two ends step aside for a camera between [left] and [right]. The system keeps the
 * touches around a camera to itself, so a gear beneath one could never be opened. A camera further than
 * [reach] from both edges is in the empty middle. While the phone folds, the camera of the wide screen is
 * reported for a moment together with the width of the narrow one; what lies outside does not count.
 */
fun stripMargins(left: Int, right: Int, width: Int, reach: Int): Pair<Int, Int> = when {
    left >= right || left >= width -> 0 to 0
    right > width - reach -> 0 to width - left
    left < reach -> right to 0
    else -> 0 to 0
}

private val clock = DateTimeFormatter.ofPattern("yyyy.MM.dd(E) HH:mm", Locale.ENGLISH)

fun formatClock(now: LocalDateTime): String = clock.format(now)

fun formatBattery(percent: Int, charging: Boolean): String {
    val pct = percent.coerceIn(0, 100)
    return if (charging) "${pct}% charging" else "${pct}%"
}

// ---- Provisioning via intent extras ----

/**
 * First-run provisioning through intent extras (`adb shell am start ... --es host --es token`).
 * Once a token is saved, extras are ignored: the activity is exported, so another app could
 * otherwise point a provisioned phone at its own gateway (the saved token rides along in the
 * URL). Changing the gateway later goes through the settings screen.
 */
fun mergeProvisioning(settings: Settings, host: String?, token: String?): Settings {
    val cleanHost = host?.trim().orEmpty()
    val cleanToken = token?.trim().orEmpty()
    if (cleanHost.isEmpty() && cleanToken.isEmpty()) return settings
    if (settings.token.isNotBlank()) return settings
    return settings.copy(
        serverHost = if (cleanHost.isNotEmpty()) cleanHost else settings.serverHost,
        token = if (cleanToken.isNotEmpty()) cleanToken else settings.token,
    )
}
