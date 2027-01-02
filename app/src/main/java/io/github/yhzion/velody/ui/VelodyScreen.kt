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
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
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
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEvent
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.node.ModifierNodeElement
import androidx.compose.ui.node.PointerInputModifierNode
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
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.collectAsState
import io.github.yhzion.velody.tasks.TaskControl
import io.github.yhzion.velody.eyes.RoadEyes
import io.github.yhzion.velody.ui.orb.Orb
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.Question
import io.github.yhzion.velody.voice.HerWords
import io.github.yhzion.velody.voice.MusicState
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.UpdateNotice
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceControllerApi
import io.github.yhzion.velody.voice.VoiceState
import io.github.yhzion.velody.voice.VoiceMode
import java.time.LocalDateTime
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map

private val NIGHT = Color(0xFF05060A)
private val NO_WAVE = FloatArray(0)
private const val STANDBY_FADE_MS = 800
private const val WORDS_AFTER_MS = 300L

/** The same for both buttons, however much a label had to shrink: their circles stand side by side. */
private val LABEL_HEIGHT = 16.dp

@Composable
internal fun VelodyRoot(
    controller: VoiceControllerApi,
    startWithPermissionIntro: Boolean,
    onPermissionIntroDismissed: () -> Unit,
    onRequestPermissions: () -> Unit,
    standbyState: Standby = remember { Standby() }, // the activity hands in its own, to tell it of key presses
) {
    // The levels in UiState move thirty times a second: only what shows them may collect all of it.
    val powered by controller.part { it.powered }
    if (!powered) {
        Box(Modifier.fillMaxSize().background(NIGHT), contentAlignment = Alignment.Center) {
            Button(onClick = { controller.power(true) }) { Text("Turn on Velody") }
        }
        return
    }
    val settings by controller.part { it.settings }
    val needsPermission by controller.part { it.needsPermission }
    val update by controller.part { it.update }
    val online by controller.part { it.connection == Connection.ONLINE }
    val muted by controller.part { it.mode != Mode.CONTINUOUS }
    val voiceMode by controller.part { it.voiceMode }
    val heardNow by controller.part { it.heardNow }
    val withMusic by controller.part { it.music.current != null }
    val musicOn by controller.part { it.music.playing || it.music.loading } // it sounds, or is about to by itself
    val question by controller.part { it.question }
    val signIn by controller.part { it.signIn }
    var showPermissionIntro by rememberSaveable { mutableStateOf(startWithPermissionIntro) }
    var showSettings by rememberSaveable { mutableStateOf(false) }
    val stage = remember { StageState() }
    val tasks = (controller as? VoiceController)?.tasks
    val taskOpen = tasks?.let {
        remember(it) { it.panel.map { panel -> panel != null }.distinctUntilChanged() }
            .collectAsState(remember(it) { it.panel.value != null }).value
    } == true
    val reading = tasks?.speaking?.collectAsState()?.value == true

    val context = LocalContext.current
    LaunchedEffect(signIn) {
        val page = signIn ?: return@LaunchedEffect
        tasks?.cancelPhone()
        controller.signInOpened() // before it opens: an activity made anew meanwhile does not open it twice
        context.openInBrowser(page)
    }

    val navigating by controller.part { it.navigating }
    val view = LocalView.current
    DisposableEffect(settings.keepScreenOn, navigating) {
        view.keepScreenOn = settings.keepScreenOn || navigating // on a way the map is looked at, not touched
        onDispose { view.keepScreenOn = false }
    }

    val activity = LocalActivity.current
    if (controller is VoiceController && activity != null && !showPermissionIntro && !showSettings) {
        val owner = activity.taskId
        // These overlays cover a voice decision, but do not retire a legacy lookup or its speech.
        val covered by rememberUpdatedState(stage.browsing || question != null || signIn != null)
        LifecycleResumeEffect(controller, activity) {
            synchronized(controller.tasks) {
                controller.setLookupSurfaceReady(owner, true, activity)
                controller.setPhoneCovered(owner, covered)
            }
            onPauseOrDispose { controller.setLookupSurfaceReady(owner, false, activity) }
        }
        SideEffect { controller.setPhoneCovered(owner, covered) }
    }
    BackHandler(enabled = stage.ready && !showPermissionIntro) {
        tasks?.cancelPhone()
        stage.back(unused = { activity?.moveTaskToBack(true) })
    }

    // An open microphone is no reason to stay: she rests while it listens. An exchange, or her own voice, is.
    val busy by controller.part {
        it.hearing || it.mode == Mode.TAP || it.state == VoiceState.THINKING || it.state == VoiceState.SPEAKING
    }
    // Her words stand on the screen while she is not heard. A moment passes before they appear: where the phone plays
    // her is known only once her voice is on its way.
    val unheard by controller.part { !it.heardNow && !it.words.away && it.words.text.isNotEmpty() }
    val wordsDue by produceState(false, unheard) {
        value = false
        if (unheard) {
            delay(WORDS_AFTER_MS)
            value = true
        }
    }
    val standby = rememberStandby(
        enabled = stage.ready && (stage.idle || (stage.song && musicOn)) && !stage.browsing && !showPermissionIntro &&
            !showSettings && question == null && online && !needsPermission && update == null && !busy && !unheard &&
            !navigating,
        standby = standbyState,
    )
    LaunchedEffect(withMusic) { if (withMusic) standby.wake() } // a song that starts is shown with its player
    LaunchedEffect(stage.page, stage.ready, standby.hidden) { stage.dimControls(standby.hidden) }

    // What is hidden or fading takes no touch at all: a finger that wakes the screen presses nothing that appears under it.
    Box(Modifier.fillMaxSize().background(NIGHT).standbyTouches(standby)) {
        val address = remember(settings.serverHost, settings.token) {
            StageAddress.of(settings, VoiceController.DEVICE_NAME)
        }
        // While the microphone is muted, all of this is one button to talk, the mute button too: a short tap on it still
        // unmutes. What lies above keeps its touches.
        val held = if (muted && !stage.browsing && !showPermissionIntro && !showSettings) {
            val guard = if (tasks == null) Modifier else PhoneTouch(tasks)
            guard.holdToTalk(controller)
        } else Modifier
        if (navigating && address != null && !showPermissionIntro) RoadEyes(address.eyes)
        val player = withMusic && stage.ready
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

            // On, the microphone is always shown and can be muted at once.
            AnimatedVisibility(
                visible = !standby.hidden || !muted,
                modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 26.dp)
                    .offset(x = if (player) 0.dp else (-26).dp),
                enter = fadeIn(tween(0)),
                exit = fadeOut(tween(STANDBY_FADE_MS)),
            ) {
                MuteButton(
                    muted = muted,
                    ink = argbColor(stage.ink),
                    onToggle = controller::toggleMute,
                    modifier = if (player) Modifier else Modifier.width(52.dp),
                    inPlayer = player,
                    active = !standby.hidden || !muted,
                )
            }
        }

        AnimatedVisibility(
            visible = !standby.hidden || !muted,
            modifier = Modifier.align(Alignment.BottomCenter)
                .then(if (player) Modifier.offset(x = 60.dp, y = (-33).dp) else Modifier.padding(bottom = 26.dp).offset(x = 26.dp)),
            enter = fadeIn(tween(0)),
            exit = fadeOut(tween(STANDBY_FADE_MS)),
        ) {
            VoiceButton(voiceMode, heardNow, argbColor(stage.ink), player, !standby.hidden || !muted, controller::nextVoiceMode)
        }

        val battery = rememberBattery() // kept while the strip is hidden, or it would come back with a wrong one
        // The settings window brings Android's own clock and battery back into this strip.
        if (!showSettings) AnimatedVisibility(visible = !standby.hidden, enter = fadeIn(tween(0)), exit = fadeOut(tween(STANDBY_FADE_MS))) {
            Hud(
                showClock = settings.showClock,
                battery = battery,
                active = !standby.hidden,
                needsPermission = needsPermission && !showPermissionIntro,
                update = update,
                unreachable = !online && !stage.ready, // the page has its own way to show it
                onRequestPermissions = {
                    tasks?.cancelPhone()
                    onRequestPermissions()
                },
                onSettings = {
                    tasks?.invalidateLookup()
                    showSettings = true
                },
            )
        }

        // Over the page and the two buttons' touches, under the settings. While he browses in the player the panel is his.
        if (unheard && wordsDue && !stage.browsing && !showSettings && !showPermissionIntro) {
            val speaking by controller.part { it.state == VoiceState.SPEAKING || it.voiceLevel > 0.02f }
            WordsCard(controller, speaking, asked = question != null, player = withMusic && stage.ready, Modifier.fillMaxSize())
        }
        HeldEdge(controller, Modifier.fillMaxSize())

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

        val caster = (activity as? io.github.yhzion.velody.MainActivity)?.caster
        val native = android.os.Build.VERSION.SDK_INT >= 37 && caster != null
        val broadcast = if (android.os.Build.VERSION.SDK_INT >= 37 && caster != null) {
            caster.broadcast(address != null && stage.ready)
        } else stage.broadcast
        fun cast(on: Boolean) {
            if (on && tasks != null) {
                synchronized(tasks) {
                    // Revoking a decision must not turn the same tap into permission to cast.
                    val blocked = tasks.blocksCast
                    tasks.cancelPhone()
                    if (blocked) return
                }
            }
            if (android.os.Build.VERSION.SDK_INT >= 37 && caster != null) caster.toggle(on, address)
            else if (!on || tasks?.casting(stage, true) != false) stage.broadcastTo(on)
        }
        LaunchedEffect(taskOpen, reading, broadcast?.enabled, native) {
            // A lookup can block a new cast, never stop a presentation. Recheck stale sheet/speech events.
            if (broadcast?.enabled == true && tasks != null &&
                (taskOpen && tasks.panel.value != null || reading && tasks.speaking.value && tasks.lookupAnswer.value == null)
            ) cast(false)
        }
        if (showSettings) {
            // Without the levels, or the whole sheet would be composed anew thirty times a second while she speaks.
            val ui by controller.part {
                it.copy(micLevel = 0f, voiceLevel = 0f, micWave = NO_WAVE, voiceWave = NO_WAVE, music = MusicState(), words = HerWords())
            }
            SettingsSheet(
                ui = ui,
                controller = controller,
                onRequestPermissions = onRequestPermissions,
                broadcast = broadcast,
                onBroadcast = ::cast,
                taskOpen = taskOpen,
                reading = reading,
                openTasks = tasks?.let { { if (it.open()) showSettings = false } },
                onDismiss = { showSettings = false },
            )
        }
        if (tasks != null && !showPermissionIntro) TaskDialog(tasks)
    }
}

/** holdToTalk releases the ordinary microphone on both UP and CANCEL. Only UP may finish
 * an owner utterance. Observe cancellation without intercepting a tap or consuming a move. */
private data class PhoneTouch(val tasks: TaskControl) : ModifierNodeElement<PhoneTouch.Node>() {
    override fun create() = Node(tasks)
    override fun update(node: Node) { node.tasks = tasks }

    class Node(var tasks: TaskControl) : Modifier.Node(), PointerInputModifierNode {
        override fun onPointerEvent(pointerEvent: PointerEvent, pass: PointerEventPass, bounds: IntSize) = Unit
        override fun onCancelPointerInput() = tasks.cancelPhone()
    }
}

@Composable
internal fun <T> VoiceControllerApi.part(select: (UiState) -> T): State<T> =
    remember(this) { ui.map(select).distinctUntilChanged() }.collectAsStateWithLifecycle(remember(this) { select(ui.value) })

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

/** Behind what the app writes at the top: the same on every sky. */
private val PILL = Color(0xC711162A)
private val ON_PILL = Color.White.copy(alpha = 0.92f)

/** Text that grows with the phone's setting up to [limit], and shrinks where there is less room than it needs. */
@Composable
private fun fitted(size: TextUnit, limit: Dp): TextAutoSize = with(LocalDensity.current) {
    TextAutoSize.StepBased(minFontSize = 8.dp.toSp(), maxFontSize = minOf(size.toDp(), limit).toSp())
}

/**
 * The strip the page leaves free at the top: the clock on the left, gear and battery on the right, and beside them one
 * short notice when there is one. The middle stays empty for the camera. Unless [active] nothing here takes a touch.
 */
@Composable
private fun Hud(
    showClock: Boolean,
    battery: BatteryInfo,
    active: Boolean,
    needsPermission: Boolean,
    update: UpdateNotice?,
    unreachable: Boolean,
    onRequestPermissions: () -> Unit,
    onSettings: () -> Unit,
) {
    val lost by produceState(false, unreachable) {
        if (unreachable) delay(4_000) // an ordinary start is quicker
        value = unreachable
    }
    val (start, end) = cameraMargins()
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .windowInsetsPadding(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal))
            .padding(start = start, end = end)
            .height(44.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.weight(1f).padding(start = 8.dp)) {
            if (showClock) Text(
                rememberClockText(),
                color = ON_PILL, autoSize = fitted(13.sp, 14.dp), lineHeight = 1.25.em, letterSpacing = 0.sp,
                fontWeight = FontWeight.SemiBold, softWrap = false, maxLines = 1,
                modifier = Modifier.testTag("standby-clock").background(PILL, CircleShape).padding(horizontal = 10.dp, vertical = 7.dp),
            )
        }
        Spacer(Modifier.width(36.dp))
        Row(Modifier.weight(1f).padding(end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            val (notice, onNotice) = when {
                update != null -> update.text to null
                needsPermission -> "Allow mic" to onRequestPermissions
                lost -> "Not connected" to onSettings
                else -> null to null
            }
            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxHeight()
                    .then(if (active && onNotice != null) Modifier.clickable(role = Role.Button, onClick = onNotice) else Modifier),
                contentAlignment = Alignment.CenterEnd,
            ) {
                if (notice != null) Text(
                    notice,
                    color = ON_PILL, autoSize = fitted(11.sp, 12.dp), lineHeight = 1.25.em, letterSpacing = 0.sp,
                    fontWeight = FontWeight.Medium, textAlign = TextAlign.End, maxLines = 3, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(end = 4.dp).background(PILL, RoundedCornerShape(12.dp)).padding(horizontal = 6.dp, vertical = 3.dp),
                )
            }
            Box {
                Spacer(Modifier.matchParentSize().padding(vertical = 7.dp).background(PILL, CircleShape))
                Row(Modifier.padding(end = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(
                        modifier = Modifier
                            .size(44.dp)
                            .clip(CircleShape)
                            .then(if (active) Modifier.clickable(role = Role.Button, onClick = onSettings) else Modifier)
                            .semantics { contentDescription = "Settings" },
                        contentAlignment = Alignment.Center,
                    ) {
                        GearIcon(Modifier.size(18.dp), ON_PILL)
                        update?.progress?.let { ProgressRing(it, ON_PILL) }
                    }
                    BatteryIcon(battery, ON_PILL)
                }
            }
        }
    }
}

/** What the app writes over the page follows its ink, as the page goes from one scene to the next. */
@Composable
private fun inkNow(ink: Color): State<Color> = animateColorAsState(ink, tween(1_400), label = "ink")

/**
 * The button of her voice: a speaker with waves, headphones, or a speaker struck out, so that the mode is told by the
 * shape and not by a colour. The colour says that she is [heard] now. Outside the player its word stands below it, as the
 * microphone's does.
 */
@Composable
internal fun VoiceButton(mode: VoiceMode, heard: Boolean, ink: Color, inPlayer: Boolean, active: Boolean, onNext: () -> Unit) {
    val speaker = remember {
        Path().apply {
            moveTo(2f, 9f); lineTo(6f, 9f); lineTo(12f, 4f)
            lineTo(12f, 20f); lineTo(6f, 15f); lineTo(2f, 15f); close()
        }
    }
    val labelColor by inkNow(ink)
    val labelSize = with(LocalDensity.current) { minOf(11.sp.toDp(), 12.5.dp).toSp() }
    val (word, told, next) = when (mode) {
        VoiceMode.ALWAYS -> Triple("Always", "Always. You can hear Velody on your phone too", "Switch to Headset only")
        VoiceMode.HEADSET -> Triple(
            "Headset only",
            if (heard) "Headset only. You can hear Velody only through your Bluetooth headset" else "Headset only. No headset connected. Replies appear as text for now",
            "Switch to Muted",
        )
        VoiceMode.MUTED -> Triple("Muted", "Muted. Replies appear as text", "Switch to Always")
    }
    Column(
        modifier = Modifier
            .width(if (inPlayer) 48.dp else 52.dp)
            .clip(if (inPlayer) CircleShape else RoundedCornerShape(16.dp))
            .then(if (active) Modifier.clickable(onClickLabel = next, role = Role.Button, onClick = onNext) else Modifier)
            .semantics(mergeDescendants = true) {
                contentDescription = "Velody's voice"
                stateDescription = told
            }
            .then(if (inPlayer) Modifier else Modifier.padding(vertical = 4.dp)),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            modifier = if (inPlayer) Modifier.size(48.dp).clip(CircleShape).background(PILL)
            else Modifier.size(46.dp).clip(CircleShape).background(Color(0xFF11131A).copy(alpha = 0.66f)),
            contentAlignment = Alignment.Center,
        ) {
            Canvas(Modifier.size(24.dp)) {
                val color = if (heard) Color(0xFF9CC2FF) else Color.White.copy(alpha = 0.86f)
                drawContext.canvas.save()
                drawContext.canvas.scale(size.width / 24f, size.height / 24f)
                when (mode) {
                    VoiceMode.ALWAYS -> {
                        drawPath(speaker, color)
                        for (radius in 5..9 step 4) {
                            drawArc(color, -48f, 96f, false, Offset(12f - radius, 12f - radius),
                                Size(2f * radius, 2f * radius), style = Stroke(2f, cap = StrokeCap.Round))
                        }
                    }
                    VoiceMode.HEADSET -> {
                        drawArc(color, 180f, 180f, false, Offset(4f, 4f), Size(16f, 16f), style = Stroke(2.2f))
                        drawLine(color, Offset(4f, 12f), Offset(4f, 15f), 2.2f)
                        drawLine(color, Offset(20f, 12f), Offset(20f, 15f), 2.2f)
                        drawRoundRect(color, Offset(3f, 13f), Size(5f, 8f), CornerRadius(2f))
                        drawRoundRect(color, Offset(16f, 13f), Size(5f, 8f), CornerRadius(2f))
                    }
                    VoiceMode.MUTED -> {
                        drawPath(speaker, color)
                        drawLine(color, Offset(16f, 9f), Offset(22f, 15f), 2f, StrokeCap.Round)
                        drawLine(color, Offset(16f, 15f), Offset(22f, 9f), 2f, StrokeCap.Round)
                    }
                }
                drawContext.canvas.restore()
            }
        }
        if (!inPlayer) {
            Spacer(Modifier.height(4.dp))
            Text(
                word,
                color = labelColor.copy(alpha = 0.82f), autoSize = fitted(labelSize, 12.5.dp),
                lineHeight = 1.25.em, fontWeight = FontWeight.Medium, maxLines = 1, softWrap = false,
                modifier = Modifier.height(LABEL_HEIGHT),
            )
        }
    }
}

/** The page leaves this much free for the button in the middle of its bottom row. */
private val MUTE_BUTTON_WIDTH = 88.dp

/** The microphone, on or muted. Screen readers also hear how to talk while it is muted. */
@Composable
internal fun MuteButton(
    muted: Boolean,
    ink: Color,
    onToggle: () -> Unit,
    modifier: Modifier = Modifier,
    inPlayer: Boolean = false,
    active: Boolean = true,
) {
    val accent = if (muted) Color.White.copy(alpha = 0.86f) else Color(0xFF9CC2FF)
    val labelColor by inkNow(ink)
    // The page's buttons beside it do not move for larger text, so the label grows only as far as there is room.
    val labelSize = with(LocalDensity.current) { minOf(11.sp.toDp(), 12.5.dp).toSp() }
    Column(
        modifier = modifier
            .widthIn(max = MUTE_BUTTON_WIDTH)
            .clip(if (inPlayer) CircleShape else RoundedCornerShape(16.dp))
            .then(if (active) Modifier.toggleable(value = !muted, role = Role.Switch, onValueChange = { onToggle() }) else Modifier)
            .semantics {
                contentDescription = "Microphone"
                stateDescription = if (muted) "Muted. Touch and hold the screen to talk" else "On. Listening continuously"
            }
            .then(if (inPlayer) Modifier else Modifier.padding(vertical = 4.dp)),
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
                if (muted) "Mic off" else "Mic on",
                color = labelColor.copy(alpha = 0.82f), autoSize = fitted(labelSize, 12.5.dp),
                lineHeight = 1.25.em, fontWeight = FontWeight.Medium, maxLines = 1, softWrap = false,
                modifier = Modifier.height(LABEL_HEIGHT),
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
    Canvas(Modifier.size(26.dp)) {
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
        contentDescription = "Battery ${formatBattery(battery.percent, battery.charging)}"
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

/** Moves when the phone's own clock does: with each minute, and when its time or its zone is set. */
@Composable
private fun rememberClockText(): String {
    val context = LocalContext.current
    var text by remember { mutableStateOf(formatClock(LocalDateTime.now())) }
    DisposableEffect(context) {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) {
                text = formatClock(LocalDateTime.now())
            }
        }
        val turns = IntentFilter(Intent.ACTION_TIME_TICK).apply {
            addAction(Intent.ACTION_TIME_CHANGED)
            addAction(Intent.ACTION_TIMEZONE_CHANGED)
        }
        ContextCompat.registerReceiver(context, receiver, turns, ContextCompat.RECEIVER_NOT_EXPORTED)
        text = formatClock(LocalDateTime.now()) // the minute may have turned before anything listened
        onDispose { context.unregisterReceiver(receiver) }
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
