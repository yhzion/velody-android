package io.github.yhzion.velody.ui

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.TextButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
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
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.graphics.drawscope.Fill
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.yhzion.velody.ui.orb.Orb
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.Question
import io.github.yhzion.velody.voice.MusicState
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.UpdateNotice
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceControllerApi
import java.time.LocalDateTime
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

private val NIGHT = Color(0xFF05060A)
private val NO_WAVE = FloatArray(0)

@Composable
fun VelodyRoot(
    controller: VoiceControllerApi,
    startWithPermissionIntro: Boolean,
    onPermissionIntroDismissed: () -> Unit,
    onRequestPermissions: () -> Unit,
) {
    // The levels in UiState move thirty times a second: only what shows them may collect all of it.
    val powered by controller.part { it.powered }
    if (!powered) {
        Box(Modifier.fillMaxSize().background(NIGHT), contentAlignment = Alignment.Center) {
            Button(onClick = { controller.power(true) }) { Text("벨로디 켜기") }
        }
        return
    }
    var confirmOff by remember { mutableStateOf(false) }
    val settings by controller.part { it.settings }
    val needsPermission by controller.part { it.needsPermission }
    val update by controller.part { it.update }
    val online by controller.part { it.connection == Connection.ONLINE }
    val muted by controller.part { it.mode != Mode.CONTINUOUS }
    val withMusic by controller.part { it.music.current != null }
    val question by controller.part { it.question }
    val signIn by controller.part { it.signIn }
    var showPermissionIntro by rememberSaveable { mutableStateOf(startWithPermissionIntro) }
    var showSettings by rememberSaveable { mutableStateOf(false) }
    val stage = remember { StageState() }

    val context = LocalContext.current
    LaunchedEffect(signIn) {
        val page = signIn ?: return@LaunchedEffect
        controller.signInOpened() // before it opens: an activity made anew meanwhile does not open it twice
        context.openInBrowser(page)
    }

    val view = LocalView.current
    DisposableEffect(settings.keepScreenOn) {
        view.keepScreenOn = settings.keepScreenOn
        onDispose { view.keepScreenOn = false }
    }

    val activity = LocalActivity.current
    BackHandler(enabled = stage.ready && !showPermissionIntro) {
        stage.back(unused = { activity?.moveTaskToBack(true) })
    }

    Box(Modifier.fillMaxSize().background(NIGHT)) {
        val address = remember(settings.serverHost, settings.token) {
            StageAddress.of(settings, VoiceController.DEVICE_NAME)
        }
        // While the microphone is muted, all of this is one button to talk, the mute button too: a short tap on it still
        // unmutes. What lies above keeps its touches.
        val held = if (muted && !stage.browsing && !showPermissionIntro && !showSettings) Modifier.holdToTalk(controller) else Modifier
        Box(Modifier.fillMaxSize().then(held)) {
            if (address != null) StageView(controller, address, stage, Modifier.fillMaxSize())

            // Lies over the page until it can be seen, and returns when the page is lost.
            AnimatedVisibility(visible = !stage.ready, enter = fadeIn(tween(250)), exit = fadeOut(tween(900))) {
                Box(Modifier.fillMaxSize()) {
                    NativeVelody(controller)
                    // The page is not there: a question that waits is shown natively, in a place of its own.
                    QuestionCard(question, controller, Modifier.fillMaxSize())
                }
            }

            MuteButton(
                muted = muted,
                ink = argbColor(stage.ink),
                onToggle = controller::toggleMute,
                inPlayer = withMusic && stage.ready,
                modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 26.dp),
            )
        }

        Hud(
            ink = argbColor(stage.ink),
            showClock = settings.showClock,
            needsPermission = needsPermission && !showPermissionIntro,
            update = update,
            unreachable = !online && !stage.ready, // the page has its own way to show it
            onRequestPermissions = onRequestPermissions,
            onSettings = { showSettings = true },
            onPower = { confirmOff = true },
        )

        HeldEdge(controller, Modifier.fillMaxSize())
        if (confirmOff) AlertDialog(
            onDismissRequest = { confirmOff = false },
            title = { Text("벨로디를 끌까요?") },
            text = { Text("마이크와 노래를 끄고 서버 연결과 위치 갱신을 멈춥니다. 직접 켤 때까지 꺼져 있습니다.") },
            confirmButton = { TextButton(onClick = { controller.power(false) }) { Text("끄기") } },
            dismissButton = { TextButton(onClick = { confirmOff = false }) { Text("취소") } },
        )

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
            // Without the levels, or the whole sheet would be composed anew thirty times a second while she speaks.
            val ui by controller.part {
                it.copy(micLevel = 0f, voiceLevel = 0f, micWave = NO_WAVE, voiceWave = NO_WAVE, music = MusicState())
            }
            SettingsSheet(
                ui = ui,
                controller = controller,
                onDismiss = { showSettings = false },
                onRequestPermissions = onRequestPermissions,
            )
        }
    }
}

@Composable
private fun <T> VoiceControllerApi.part(select: (UiState) -> T): State<T> =
    remember(this) { ui.map(select).distinctUntilChanged() }.collectAsStateWithLifecycle(select(ui.value))

@Composable
private fun NativeVelody(controller: VoiceControllerApi) {
    val ui by controller.ui.collectAsStateWithLifecycle()
    BoxWithConstraints(Modifier.fillMaxSize().background(NIGHT)) {
        val layout = orbLayout(constraints.maxWidth.toFloat(), constraints.maxHeight.toFloat())
        val density = LocalDensity.current
        Orb(
            state = ui,
            modifier = with(density) {
                Modifier
                    .offset((layout.centerX - layout.radius).toDp(), (layout.centerY - layout.radius).toDp())
                    .size((layout.radius * 2f).toDp())
            },
            onTap = controller::onOrbTap,
        )
    }
}

/** Room at the left and right end of the strip when the camera sits in a corner of the screen. */
@Composable
private fun cameraMargins(): Pair<Dp, Dp> {
    val density = LocalDensity.current
    // Reading the inset is what brings this back when the phone is folded or turned.
    if (WindowInsets.displayCutout.getTop(density) == 0) return 0.dp to 0.dp
    val camera = LocalView.current.rootWindowInsets?.displayCutout?.boundingRectTop ?: return 0.dp to 0.dp
    return with(density) {
        val (start, end) =
            stripMargins(camera.left, camera.right, LocalWindowInfo.current.containerSize.width, 110.dp.roundToPx())
        start.toDp() to end.toDp()
    }
}

/**
 * The strip the page leaves free at the top: clock and battery on the left, gear on the right, and
 * beside the gear one short notice when there is one. The middle stays empty for the camera.
 */
@Composable
private fun Hud(
    ink: Color,
    showClock: Boolean,
    needsPermission: Boolean,
    update: UpdateNotice?,
    unreachable: Boolean,
    onRequestPermissions: () -> Unit,
    onSettings: () -> Unit,
    onPower: () -> Unit,
) {
    val lost by produceState(false, unreachable) {
        if (unreachable) delay(4_000) // an ordinary start is quicker
        value = unreachable
    }
    val color by inkNow(ink)
    val quiet = color.copy(alpha = 0.9f)
    val (start, end) = cameraMargins()
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal))
            .padding(start = start, end = end)
            .height(44.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(Modifier.weight(1f).padding(start = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            if (showClock) {
                val battery = rememberBattery()
                val size = with(LocalDensity.current) { minOf(12.sp.toDp(), 13.dp).toSp() }
                Text(rememberClockText(), color = quiet, fontSize = size, lineHeight = size * 1.3f,
                    fontWeight = FontWeight.Medium, modifier = Modifier.weight(1f, fill = false))
                Spacer(Modifier.width(7.dp))
                BatteryIcon(battery, quiet)
            }
        }
        Spacer(Modifier.width(36.dp))
        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
            val (notice, onNotice) = when {
                update != null -> update.text to null
                needsPermission -> "마이크 권한이 필요해요" to onRequestPermissions
                lost -> "연결 안 됨" to onSettings
                else -> null to null
            }
            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxHeight()
                    .then(if (onNotice != null) Modifier.clickable(role = Role.Button, onClick = onNotice) else Modifier),
                contentAlignment = Alignment.CenterEnd,
            ) {
                if (notice != null) Text(notice, color = quiet, fontWeight = FontWeight.Medium, fontSize = 11.sp,
                    lineHeight = 14.sp, textAlign = TextAlign.End, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
            Box(Modifier.size(44.dp).clip(CircleShape).clickable(role = Role.Button, onClick = onPower)
                .semantics { contentDescription = "벨로디 끄기" }, contentAlignment = Alignment.Center) {
                Canvas(Modifier.size(20.dp)) {
                    val pen = Stroke(2.dp.toPx(), cap = StrokeCap.Round)
                    drawArc(quiet, -52f, 284f, false, Offset(2.dp.toPx(), 2.dp.toPx()), Size(16.dp.toPx(), 16.dp.toPx()), style = pen)
                    drawLine(quiet, Offset(center.x, 1.dp.toPx()), Offset(center.x, center.y), pen.width, StrokeCap.Round)
                }
            }
            Box(
                modifier = Modifier
                    .padding(start = 2.dp, end = 4.dp)
                    .size(44.dp)
                    .clip(CircleShape)
                    .clickable(role = Role.Button, onClick = onSettings)
                    .semantics { contentDescription = "설정" },
                contentAlignment = Alignment.Center,
            ) {
                GearIcon(Modifier.size(20.dp), quiet)
                update?.progress?.let { ProgressRing(it, color) }
            }
        }
    }
}

/** What the app writes over the page follows its ink, as the page goes from one scene to the next. */
@Composable
private fun inkNow(ink: Color): State<Color> = animateColorAsState(ink, tween(1_400), label = "ink")

/** The page leaves this much free for the button in the middle of its bottom row. */
private val MUTE_BUTTON_WIDTH = 88.dp

/** The microphone, on or muted. Screen readers also hear how to talk while it is muted. */
@Composable
internal fun MuteButton(muted: Boolean, ink: Color, onToggle: () -> Unit, modifier: Modifier = Modifier, inPlayer: Boolean = false) {
    val accent = if (muted) Color.White.copy(alpha = 0.86f) else Color(0xFF9CC2FF)
    val labelColor by inkNow(ink)
    // The page's buttons beside it do not move for larger text, so the label grows only as far as there is room.
    val labelSize = with(LocalDensity.current) { minOf(11.sp.toDp(), 12.5.dp).toSp() }
    Column(
        modifier = modifier
            .widthIn(max = MUTE_BUTTON_WIDTH)
            .clip(if (inPlayer) CircleShape else RoundedCornerShape(16.dp))
            .toggleable(value = !muted, role = Role.Switch, onValueChange = { onToggle() })
            .semantics {
                contentDescription = "마이크"
                stateDescription = if (muted) "음소거. 화면을 누르고 있는 동안 말할 수 있어요" else "켜짐. 계속 듣고 있어요"
            }
            .then(if (inPlayer) Modifier else Modifier.padding(horizontal = 8.dp, vertical = 4.dp)),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            modifier = if (inPlayer) Modifier.size(62.dp).clip(CircleShape)
                .background(Brush.linearGradient(listOf(Color(0xE1262E45), Color(0xDB0F142B), Color(0xDF1E243C))))
                .border(1.dp, if (muted) Color(0x42DDECFF) else Color(0xB39DEAFF), CircleShape)
            else Modifier.size(46.dp).clip(CircleShape).background(Color(0xFF11131A).copy(alpha = 0.66f)),
            contentAlignment = Alignment.Center,
        ) {
            // A layer of its own: the gap beside the slash is cut out of the icon, whatever lies behind.
            Canvas(Modifier.size(24.dp).graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }) {
                val stroke = 2.2.dp.toPx()
                val top = center.y - 10.dp.toPx()
                val body = Size(6.8.dp.toPx(), 11.5.dp.toPx())
                drawRoundRect(accent, Offset(center.x - body.width / 2, top), body, CornerRadius(body.width / 2),
                    style = if (muted) Stroke(stroke) else Fill)
                drawArc(accent, 0f, 180f, false,
                    Offset(center.x - 6.4.dp.toPx(), center.y - 4.5.dp.toPx()),
                    Size(12.8.dp.toPx(), 12.dp.toPx()), style = Stroke(stroke, cap = StrokeCap.Round))
                drawLine(accent, Offset(center.x, center.y + 7.5.dp.toPx()),
                    Offset(center.x, center.y + 10.dp.toPx()), stroke, StrokeCap.Round)
                drawLine(accent, Offset(center.x - 4.dp.toPx(), center.y + 10.dp.toPx()),
                    Offset(center.x + 4.dp.toPx(), center.y + 10.dp.toPx()), stroke, StrokeCap.Round)
                if (muted) {
                    val from = Offset(center.x - 9.dp.toPx(), center.y - 9.dp.toPx())
                    val to = Offset(center.x + 9.dp.toPx(), center.y + 9.dp.toPx())
                    drawLine(Color.Black, from, to, stroke * 2.6f, StrokeCap.Round, blendMode = BlendMode.Clear)
                    drawLine(accent, from, to, stroke, StrokeCap.Round)
                }
            }
        }
        if (!inPlayer) {
            Spacer(Modifier.height(4.dp))
            Text(
                if (muted) "음소거" else "마이크 켜짐",
                color = labelColor.copy(alpha = 0.82f), fontSize = labelSize, fontWeight = FontWeight.Medium, maxLines = 1,
            )
        }
    }
}

/**
 * A waiting question and its buttons. A touch answers that question once, until it ends; it is never speech. The card
 * is placed by [questionPlace]: it never covers Velody or her touch area (it scrolls instead), and the whole card takes
 * a touch, so nothing behind it is reached through it.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun QuestionCard(question: Question?, controller: VoiceControllerApi, modifier: Modifier = Modifier) {
    if (question == null) return
    val asked = question
    BoxWithConstraints(modifier) {
        var cardSize by remember { mutableStateOf(IntSize.Zero) }
        var pressed by remember(asked.id) { mutableStateOf(false) }
        val density = LocalDensity.current
        val w = with(density) { constraints.maxWidth.toDp() }
        val h = with(density) { constraints.maxHeight.toDp() }
        // In dp, as the phone draws them whatever its density (420 dpi on the Fold8: 2.6 px to a dp).
        val place = questionPlace(w, h, with(density) { cardSize.width.toDp() }, with(density) { cardSize.height.toDp() })
        key(asked.id) { // a newer question starts at the top, whatever the one before was scrolled to
        Column(
            modifier = Modifier
                .offset { IntOffset(with(density) { place.x.roundToPx() }, with(density) { place.y.roundToPx() }) }
                .width(place.maxWidth)
                .heightIn(max = place.maxHeight)
                .onSizeChanged { cardSize = it }
                .testTag("question")
                .clip(RoundedCornerShape(24.dp))
                .background(Color(0xFF141624).copy(alpha = 0.94f))
                // Beyond its room it scrolls; the scroll keeps every touch that is not a button's, so the orb
                // behind the card is never reached through it.
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 12.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(asked.text, color = Color.White, fontSize = 15.sp, fontWeight = FontWeight.Medium, textAlign = TextAlign.Center)
            Spacer(Modifier.height(8.dp))
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                for (button in asked.buttons) {
                    Text(
                        button.label,
                        color = if (pressed) Color.White.copy(alpha = 0.5f) else Color.White,
                        fontSize = 15.sp,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier
                            .clip(RoundedCornerShape(22.dp))
                            .background(Color.White.copy(alpha = 0.12f))
                            .clickable(enabled = !pressed, role = Role.Button) {
                                pressed = true
                                controller.answer(asked.id, button.answer)
                            }
                            .padding(horizontal = 18.dp, vertical = 11.dp)
                            .testTag("answer:${button.answer}"),
                    )
                }
            }
        }
    }
        }
}

/** The download drawn as a thin ring closing around the gear. */
@Composable
private fun ProgressRing(progress: Float, color: Color) {
    val shown by animateFloatAsState(progress, tween(300), label = "update")
    Canvas(Modifier.size(34.dp)) {
        val line = Stroke(width = 2.dp.toPx(), cap = StrokeCap.Round)
        drawCircle(color.copy(alpha = 0.18f), style = line)
        drawArc(color, startAngle = -90f, sweepAngle = 360f * shown, useCenter = false, style = line)
    }
}

private data class BatteryInfo(val percent: Int, val charging: Boolean)

@Composable
private fun BatteryIcon(battery: BatteryInfo, ink: Color) {
    val level = battery.percent / 100f
    val tint = when {
        battery.charging -> Color(0xff61dcad)
        level <= 0.15f -> Color(0xffff806f)
        else -> ink
    }
    Canvas(Modifier.size(30.dp, 16.dp).semantics {
        contentDescription = "배터리 ${formatBattery(battery.percent, battery.charging)}"
    }) {
        val u = 1.dp.toPx()
        drawRoundRect(ink, Offset(u, u), Size(25 * u, 14 * u), CornerRadius(4 * u), style = Stroke(1.4f * u))
        drawRoundRect(ink, Offset(28 * u, 5 * u), Size(2 * u, 6 * u), CornerRadius(u))
        drawRoundRect(tint, Offset(3 * u, 3 * u), Size(21 * u * level, 10 * u), CornerRadius(2 * u))
        if (battery.charging) {
            val bolt = androidx.compose.ui.graphics.Path().apply {
                moveTo(15 * u, u); lineTo(9 * u, 9 * u); lineTo(13 * u, 9 * u)
                lineTo(12 * u, 15 * u); lineTo(18 * u, 7 * u); lineTo(14 * u, 7 * u); close()
            }
            drawPath(bolt, Color.White, style = Stroke(1.4f * u))
            drawPath(bolt, NIGHT)
        }
    }
}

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
        mutableStateOf(formatClock(LocalDateTime.now()))
    }
    LaunchedEffect(Unit) {
        while (true) {
            val now = LocalDateTime.now()
            text = formatClock(now)
            delay(1_000L - now.nano / 1_000_000L)
        }
    }
    return text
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
