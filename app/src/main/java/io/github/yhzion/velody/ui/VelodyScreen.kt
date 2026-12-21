package io.github.yhzion.velody.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.core.content.ContextCompat
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.SystemClock
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.yhzion.velody.ui.orb.Orb
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceControllerApi
import java.time.LocalTime
import kotlinx.coroutines.delay

@Composable
fun VelodyRoot(
    controller: VoiceControllerApi,
    startWithPermissionIntro: Boolean,
    onPermissionIntroDismissed: () -> Unit,
    onRequestPermissions: () -> Unit,
) {
    val ui by controller.ui.collectAsState()
    var showPermissionIntro by rememberSaveable { mutableStateOf(startWithPermissionIntro) }
    var showSettings by rememberSaveable { mutableStateOf(false) }

    val view = LocalView.current
    DisposableEffect(ui.settings.keepScreenOn) {
        view.keepScreenOn = ui.settings.keepScreenOn
        onDispose { view.keepScreenOn = false }
    }

    val scene = ui.scene
    val textColor = argbColor(scene.text)

    Box(Modifier.fillMaxSize().background(Color.Black)) {
        SceneLayer(scene, Modifier.fillMaxSize())

        BoxWithConstraints(Modifier.fillMaxSize()) {
            val density = LocalDensity.current
            val widthPx = constraints.maxWidth.toFloat()
            val heightPx = constraints.maxHeight.toFloat()
            val cardsFraction by animateFloatAsState(
                targetValue = if (ui.cards.isNotEmpty() || ui.music.offer.isNotEmpty()) 1f else 0f,
                animationSpec = tween(durationMillis = 650, easing = FastOutSlowInEasing),
                label = "orb-cards",
            )
            val layout = orbLayout(widthPx, heightPx, cardsFraction)
            val maxOfferListHeight = minOf(360.dp, with(density) { (constraints.maxHeight * 0.4f).toDp() })
            val orbSize = with(density) { (layout.radius * 2f).toDp() }
            val orbX = with(density) { (layout.centerX - layout.radius).toDp() }
            val orbY = with(density) { (layout.centerY - layout.radius).toDp() }
            val orbBottom = with(density) { (layout.centerY + layout.radius).toDp() }

            Box(Modifier.size(orbSize).offset(x = orbX, y = orbY)) {
                Orb(
                    state = ui,
                    modifier = Modifier.fillMaxSize(),
                    onTap = { controller.onOrbTap() },
                    onLongPress = { controller.onOrbLongPress() },
                )
            }

            Row(
                modifier = Modifier
                    .align(Alignment.TopStart)
                    .statusBarsPadding()
                    .padding(start = 18.dp, top = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (ui.settings.showClock) {
                    val clockText = rememberClockText()
                    val battery = rememberBattery()
                    Text(
                        text = clockText,
                        color = textColor.copy(alpha = 0.55f),
                        fontSize = 14.sp,
                        fontWeight = FontWeight.Medium,
                    )
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = formatBattery(battery.percent, battery.charging),
                        color = textColor.copy(alpha = 0.55f),
                        fontSize = 14.sp,
                    )
                }
            }

            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .statusBarsPadding()
                    .padding(end = 10.dp, top = 6.dp)
                    .size(48.dp)
                    .clip(CircleShape)
                    .clickable { showSettings = true }
                    .semantics {
                        contentDescription = "설정"
                        role = Role.Button
                    },
                contentAlignment = Alignment.Center,
            ) {
                GearIcon(Modifier.size(24.dp), textColor.copy(alpha = 0.55f))
            }

            if (ui.needsPermission && !showPermissionIntro) {
                Box(
                    modifier = Modifier
                        .align(Alignment.TopCenter)
                        .statusBarsPadding()
                        .padding(top = 10.dp)
                        .clip(RoundedCornerShape(50))
                        .background(Color(0xCC1A2030))
                        .clickable { onRequestPermissions() }
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                ) {
                    Text(
                        text = "마이크 권한이 필요해요",
                        color = Color(0xFFFFD166),
                        fontSize = 16.sp,
                    )
                }
            }

            val currentTrack = ui.music.current
            val hasLyrics = currentTrack?.lyrics?.isNotEmpty() == true
            val musicReserve = when {
                currentTrack == null -> 14.dp
                hasLyrics -> 230.dp
                else -> 112.dp
            }

            // The scroll area takes every touch inside its bounds and hands none to what lies
            // beneath, so it starts below the orb and never covers the orb or the settings button.
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(top = orbBottom + 4.dp)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 18.dp)
                    .padding(bottom = musicReserve),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                CaptionText(
                    text = ui.userText,
                    color = textColor.copy(alpha = 0.82f),
                    fontSize = 24.sp,
                    lineHeight = 31.sp,
                    maxLines = 3,
                    seq = ui.userTextSeq,
                )
                if (ui.userText.isNotBlank()) Spacer(Modifier.height(6.dp))
                CaptionText(
                    text = rollingTail(ui.assistantText),
                    color = textColor,
                    fontSize = 28.sp,
                    lineHeight = 36.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 4,
                )
                if (ui.assistantText.isNotBlank()) Spacer(Modifier.height(8.dp))

                val showOffer = ui.music.offer.isNotEmpty()
                if (showOffer || ui.cards.isNotEmpty()) {
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        if (showOffer) {
                            MusicOfferCard(
                                offer = ui.music.offer,
                                scene = scene,
                                onAction = { cardId, actionId -> controller.onCardAction(cardId, actionId) },
                                modifier = Modifier.fillMaxWidth(),
                                maxListHeight = maxOfferListHeight,
                            )
                        }
                        val card = ui.cards.firstOrNull()
                        if (card != null) {
                            key(card.id) {
                                ActiveCard(
                                    card = card,
                                    scene = scene,
                                    onAction = { cardId, actionId -> controller.onCardAction(cardId, actionId) },
                                    onDismiss = { controller.dismissCard(card.id) },
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                            if (ui.cards.size > 1) {
                                Text(
                                    text = "외 ${ui.cards.size - 1}장",
                                    color = textColor.copy(alpha = 0.55f),
                                    fontSize = 16.sp,
                                )
                            }
                        }
                    }
                }
            }

            if (currentTrack != null) {
                Column(
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .navigationBarsPadding()
                        .padding(horizontal = 16.dp)
                        .padding(bottom = 14.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    KineticLyrics(music = ui.music, scene = scene)
                    if (hasLyrics) Spacer(Modifier.height(10.dp))
                    NowPlayingStrip(
                        music = ui.music,
                        scene = scene,
                        onMusic = { action -> controller.music(action) },
                    )
                }
            }
        }

        if (showPermissionIntro) {
            PermissionIntroScreen(
                onAllow = {
                    showPermissionIntro = false
                    onPermissionIntroDismissed()
                    onRequestPermissions()
                },
                onSkip = {
                    showPermissionIntro = false
                    onPermissionIntroDismissed()
                },
            )
        }

        if (showSettings) {
            SettingsSheet(
                ui = ui,
                controller = controller,
                onDismiss = { showSettings = false },
                onRequestPermissions = onRequestPermissions,
            )
        }
    }
}

private data class BatteryInfo(val percent: Int, val charging: Boolean)

@Composable
private fun rememberBattery(): BatteryInfo {
    val context = LocalContext.current
    var info by remember { mutableStateOf(BatteryInfo(100, false)) }
    DisposableEffect(context) {
        fun read(intent: Intent?) {
            if (intent == null) return
            val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
            val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, -1)
            if (level >= 0 && scale > 0) {
                val percent = (level * 100 / scale).coerceIn(0, 100)
                val status = intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1)
                val charging = status == BatteryManager.BATTERY_STATUS_CHARGING ||
                        status == BatteryManager.BATTERY_STATUS_FULL
                info = BatteryInfo(percent, charging)
            }
        }

        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) = read(intent)
        }
        val sticky = ContextCompat.registerReceiver(
            context,
            receiver,
            IntentFilter(Intent.ACTION_BATTERY_CHANGED),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        read(sticky)
        onDispose {
            runCatching { context.unregisterReceiver(receiver) }
        }
    }
    return info
}

@Composable
private fun rememberClockText(): String {
    var text by remember {
        mutableStateOf(formatClock(LocalTime.now().hour, LocalTime.now().minute))
    }
    LaunchedEffect(Unit) {
        while (true) {
            val now = LocalTime.now()
            text = formatClock(now.hour, now.minute)
            val waitMs = ((60 - now.second) * 1000L - now.nano / 1_000_000L + 50L).coerceAtLeast(250L)
            delay(waitMs)
        }
    }
    return text
}

@Composable
private fun CaptionText(
    text: String,
    color: Color,
    fontSize: TextUnit,
    lineHeight: TextUnit,
    maxLines: Int,
    fontWeight: FontWeight? = null,
    seq: Long = 0L,
) {
    val alpha = rememberCaptionAlpha(text, seq)
    if (text.isBlank() || alpha <= 0.01f) return
    Text(
        text = text,
        color = color.copy(alpha = color.alpha * alpha),
        fontSize = fontSize,
        lineHeight = lineHeight,
        fontWeight = fontWeight,
        textAlign = TextAlign.Center,
        maxLines = maxLines,
        overflow = TextOverflow.Ellipsis,
        style = TextStyle(
            shadow = Shadow(Color.Black.copy(alpha = 0.55f), Offset(0f, 2f), blurRadius = 8f)
        ),
    )
}

@Composable
private fun rememberCaptionAlpha(
    text: String,
    seq: Long = 0L,
    holdMs: Long = 6_000L,
    fadeMs: Long = 1_200L,
): Float {
    val shownAt = remember(text, seq) { SystemClock.uptimeMillis() }
    val now by produceState(initialValue = shownAt, key1 = text, key2 = seq) {
        if (text.isBlank()) return@produceState
        val fadeEnd = shownAt + holdMs + fadeMs
        while (true) {
            val current = SystemClock.uptimeMillis()
            value = current
            if (current >= fadeEnd) break
            delay(200L)
        }
    }
    if (text.isBlank()) return 0f
    return captionAlpha((now - shownAt).coerceAtLeast(0L), holdMs, fadeMs)
}

@Composable
private fun GearIcon(modifier: Modifier = Modifier, tint: Color) {
    Canvas(modifier) {
        val center = Offset(size.width / 2f, size.height / 2f)
        val r = size.minDimension / 2f
        val outer = r * 0.95f
        val body = r * 0.68f
        val toothWidth = r * 0.26f
        for (i in 0 until 8) {
            rotate(degrees = i * 45f, pivot = center) {
                drawRoundRect(
                    color = tint,
                    topLeft = Offset(center.x - toothWidth / 2f, center.y - outer),
                    size = Size(toothWidth, outer - body * 0.8f),
                    cornerRadius = CornerRadius(toothWidth * 0.25f, toothWidth * 0.25f),
                )
            }
        }
        drawCircle(
            color = tint,
            radius = body * 0.78f,
            center = center,
            style = Stroke(width = body * 0.44f),
        )
    }
}
