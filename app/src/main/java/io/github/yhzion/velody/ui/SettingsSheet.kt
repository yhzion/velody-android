package io.github.yhzion.velody.ui

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import io.github.yhzion.velody.R
import io.github.yhzion.velody.AppUpdater
import io.github.yhzion.velody.UpdateInfo
import io.github.yhzion.velody.UpdateState
import io.github.yhzion.velody.VelodyService
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.LessonHint
import io.github.yhzion.velody.voice.UpdateLock
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceControllerApi
import io.github.yhzion.velody.voice.WakeState
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Native projection owns the switch when available. Null means a new share cannot start yet. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun SettingsSheet(
    ui: UiState,
    controller: VoiceControllerApi,
    broadcast: Broadcast?,
    onBroadcast: (Boolean) -> Unit,
    onDismiss: () -> Unit,
    onRequestPermissions: () -> Unit,
    checkAtOnce: Boolean = controller is VoiceController,
    onRequestResidentPermissions: (Array<String>) -> Unit = {},
) {
    var confirmOff by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var hostText by remember(ui.settings.serverHost) { mutableStateOf(ui.settings.serverHost) }
    var tokenText by remember(ui.settings.token) { mutableStateOf(ui.settings.token) }
    val versionName = remember(context) { AppUpdater.versionName(context) }

    var updateState by remember { mutableStateOf(UpdateState.IDLE) }
    var updateInfo by remember { mutableStateOf<UpdateInfo?>(null) }
    var updateMessage by remember { mutableStateOf<String?>(null) }
    var updateProgress by remember { mutableIntStateOf(0) }
    var downloadedFile by remember { mutableStateOf<File?>(null) }

    val checkUpdate: () -> Unit = {
        if (updateState != UpdateState.CHECKING && updateState != UpdateState.DOWNLOADING) {
            scope.launch {
                updateState = UpdateState.CHECKING
                updateMessage = null
                try {
                    val info = withContext(Dispatchers.IO) { AppUpdater.fetchLatest() }
                    if (info == null) {
                        updateInfo = null
                        updateState = UpdateState.ERROR
                        updateMessage = "Couldn't find update information."
                    } else {
                        updateInfo = info
                        updateState = if (AppUpdater.hasUpdate(info, AppUpdater.versionCode(context))) {
                            UpdateState.AVAILABLE
                        } else {
                            UpdateState.UP_TO_DATE
                        }
                    }
                } catch (e: Exception) {
                    updateState = UpdateState.ERROR
                    updateMessage = e.message?.takeIf { it.isNotBlank() } ?: "Couldn't check for updates."
                }
            }
        }
    }

    val downloadUpdate: () -> Unit = {
        val info = updateInfo
        if (info != null && updateState == UpdateState.AVAILABLE) {
            if (!UpdateLock.tryAcquire()) {
                updateMessage = "An update is already in progress."
            } else {
                updateState = UpdateState.DOWNLOADING
                updateProgress = 0
                updateMessage = null
                scope.launch {
                    try {
                        var lastPercent = -1
                        val file = withContext(Dispatchers.IO) {
                            AppUpdater.download(context, info) { read, total ->
                                val percent = if (total > 0L) ((read * 100L) / total).toInt().coerceIn(0, 100) else 0
                                if (percent != lastPercent) {
                                    lastPercent = percent
                                    scope.launch { updateProgress = percent }
                                }
                            }
                        }
                        downloadedFile = file
                        updateState = UpdateState.READY
                    } catch (e: Exception) {
                        updateState = UpdateState.ERROR
                        updateMessage = e.message?.takeIf { it.isNotBlank() } ?: "Download failed."
                    } finally {
                        UpdateLock.release()
                    }
                }
            }
        }
    }

    val installUpdate: () -> Unit = {
        val file = downloadedFile
        if (file != null) {
            if (!AppUpdater.canInstall(context)) {
                AppUpdater.openInstallSettings(context)
                updateMessage = "Allow app installation, then tap again."
            } else {
                val opened = try {
                    AppUpdater.install(context, file)
                } catch (e: Exception) {
                    false
                }
                if (opened) {
                    updateState = UpdateState.INSTALLING
                    updateMessage = "Installer opened."
                } else {
                    updateState = UpdateState.ERROR
                    updateMessage = "Couldn't open the installer."
                }
            }
        }
    }

    LaunchedEffect(Unit) { if (checkAtOnce) checkUpdate() }
    // However the settings close, a lesson does not go on behind them.
    DisposableEffect(controller) { onDispose { controller.endLesson() } }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        properties = ModalBottomSheetProperties(
            securePolicy = if (broadcast?.enabled == true) SecureFlagPolicy.SecureOn else SecureFlagPolicy.Inherit,
        ),
        containerColor = Color(0xFF0E121C),
        contentColor = Color(0xFFF2F4FF),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 22.dp)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("Settings", fontSize = 28.sp, fontWeight = FontWeight.Bold)

            SettingsToggle(
                title = "Show date and time",
                subtitle = "Shown in the top left corner",
                checked = ui.settings.showClock,
                onCheckedChange = { controller.updateSettings(ui.settings.copy(showClock = it)) },
                modifier = Modifier.semantics { contentDescription = "Show date and time" },
            )

            ResidentSettings(ui, controller, onRequestResidentPermissions, onDismiss)

            Text("Presentation", fontSize = 22.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.semantics { heading() })
            SettingsToggle(
                title = "Cast screen",
                subtitle = when {
                    broadcast == null -> "Available when the screen is ready"
                    !broadcast.enabled -> "Share your phone's screen and audio on the presentation display"
                    broadcast.watching -> "Casting to the presentation display"
                    else -> "Waiting for the presentation display to connect"
                },
                checked = broadcast?.enabled == true,
                onCheckedChange = { on ->
                    if (on) onDismiss() // first, so that nothing of the settings is on the screen when it is shown
                    onBroadcast(on)
                },
                modifier = Modifier.semantics { contentDescription = "Cast screen" },
                enabled = broadcast != null,
            )

            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Connection status", fontSize = 20.sp, modifier = Modifier.weight(1f))
                val (label, color) = when (ui.connection) {
                    Connection.ONLINE -> "Connected" to Color(0xFF7BE3A1)
                    Connection.CONNECTING -> "Connecting…" to Color(0xFFFFD166)
                    Connection.OFFLINE -> "Not connected" to Color(0xFFFF9B9B)
                }
                Badge(label, color)
            }
            ui.error?.takeIf { it.isNotBlank() }?.let { error ->
                Text(error, color = Color(0xFFFF9B9B), fontSize = 18.sp)
            }

            ModelSettings(
                models = ui.models,
                online = ui.connection == Connection.ONLINE,
                onRequest = controller::requestModels,
                onChoose = controller::chooseModel,
            )

            ConnectorSettings(
                connectors = ui.connectors,
                online = ui.connection == Connection.ONLINE,
                onRequest = controller::requestConnectors,
                onSwitch = controller::switchConnector,
                onConnect = controller::connect,
                onDisconnect = controller::disconnect,
            )

            Text("Server", fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
            OutlinedTextField(
                value = hostText,
                onValueChange = { hostText = it },
                modifier = Modifier.fillMaxWidth(),
                label = { Text("Server address") },
                singleLine = true,
            )
            OutlinedTextField(
                value = tokenText,
                onValueChange = { tokenText = it },
                modifier = Modifier.fillMaxWidth(),
                label = { Text("Token") },
                singleLine = true,
                // Always hidden: somebody may be watching this screen. As a password it is not learnt by the keyboard either.
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
            )
            Button(
                onClick = {
                    controller.updateSettings(
                        ui.settings.copy(serverHost = hostText.trim(), token = tokenText.trim())
                    )
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text("Save", fontSize = 20.sp)
            }

            SettingsToggle(
                title = "Keep screen on",
                subtitle = "The screen stays on during conversations",
                checked = ui.settings.keepScreenOn,
                onCheckedChange = { controller.updateSettings(ui.settings.copy(keepScreenOn = it)) },
            )

            OutlinedButton(onClick = onRequestPermissions, modifier = Modifier.fillMaxWidth()) {
                Text("Request permissions again", fontSize = 20.sp)
            }

            Text("App updates", fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
            Text(
                text = "Current version: v${versionName.ifBlank { "?" }}",
                fontSize = 20.sp,
                color = Color(0xFFB7BED3),
            )
            val statusText = when (updateState) {
                UpdateState.IDLE -> "Check for updates."
                UpdateState.CHECKING -> "Checking for updates."
                UpdateState.UP_TO_DATE -> "You're up to date."
                UpdateState.AVAILABLE -> "Version ${updateInfo?.versionName.orEmpty()} is available to install."
                UpdateState.DOWNLOADING -> "Downloading ${updateProgress}%"
                UpdateState.READY -> "Download complete. Tap Install."
                UpdateState.INSTALLING -> "Installer opened."
                UpdateState.ERROR -> updateMessage ?: "Update failed."
            }
            Text(
                text = statusText,
                fontSize = 18.sp,
                color = if (updateState == UpdateState.ERROR) Color(0xFFFF9B9B) else Color(0xFFB7BED3),
            )
            if (updateState == UpdateState.DOWNLOADING) {
                LinearProgressIndicator(
                    progress = { updateProgress / 100f },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            updateMessage?.takeIf { it.isNotBlank() && updateState != UpdateState.ERROR }?.let { note ->
                Text(note, fontSize = 18.sp, color = Color(0xFFFFD166))
            }
            updateInfo?.takeIf { updateState == UpdateState.AVAILABLE || updateState == UpdateState.READY }
                ?.let { info ->
                    if (info.notes.isNotBlank()) {
                        Text(
                            text = info.notes.take(500),
                            fontSize = 16.sp,
                            color = Color(0xFFB7BED3),
                        )
                    }
                }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                when (updateState) {
                    UpdateState.AVAILABLE -> {
                        Button(onClick = downloadUpdate) { Text("Download", fontSize = 18.sp) }
                        OutlinedButton(onClick = checkUpdate) { Text("Check again", fontSize = 18.sp) }
                    }

                    UpdateState.READY -> {
                        Button(onClick = installUpdate) { Text("Install", fontSize = 18.sp) }
                        OutlinedButton(onClick = checkUpdate) { Text("Check again", fontSize = 18.sp) }
                    }

                    UpdateState.DOWNLOADING, UpdateState.INSTALLING -> {
                        OutlinedButton(onClick = {}, enabled = false) {
                            Text(
                                if (updateState == UpdateState.DOWNLOADING) "Downloading…" else "Installing…",
                                fontSize = 18.sp,
                            )
                        }
                    }

                    else -> {
                        OutlinedButton(onClick = checkUpdate, enabled = updateState != UpdateState.CHECKING) {
                            Text(if (updateState == UpdateState.CHECKING) "Checking…" else "Check for updates", fontSize = 18.sp)
                        }
                    }
                }
            }

            OutlinedButton(
                onClick = { confirmOff = true },
                modifier = Modifier.fillMaxWidth().semantics { contentDescription = "Turn off Velody" },
            ) {
                Text("Turn off Velody", fontSize = 20.sp, color = Color(0xFFFF9B9B))
            }
            Spacer(Modifier.height(4.dp))
        }
    }

    if (confirmOff) AlertDialog(
        onDismissRequest = { confirmOff = false },
        title = { Text("Turn off Velody?") },
        text = { Text("This turns off the microphone, stops music playback, disconnects from the server, and stops location updates. Velody stays off until you turn it back on.") },
        confirmButton = {
            TextButton(onClick = {
                controller.power(false)
                onDismiss() // turned on again, she does not come back with the settings open
            }) { Text("Turn off") }
        },
        dismissButton = { TextButton(onClick = { confirmOff = false }) { Text("Cancel") } },
    )
}

@Composable
private fun ResidentSettings(
    ui: UiState,
    controller: VoiceControllerApi,
    onRequestResidentPermissions: (Array<String>) -> Unit,
    onDismiss: () -> Unit,
) {
    val context = LocalContext.current
    val resident = ui.resident
    val activity = LocalActivity.current as? ComponentActivity
    val waiting = ui.wake == WakeState.WAITING || ui.wake == WakeState.UNLOCKING
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text("Talk over other apps", fontSize = 22.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f).semantics { heading() })
        if (resident) Badge("On", Color(0xFF7BE3A1))
    }
    val detail = when {
        ui.wake == WakeState.LEARNING -> "Learning your voice. Nothing is sent."
        ui.wake == WakeState.WAITING -> "Listening for ‘하이 벨로디’ on this phone only. Unlock to talk. Muting also turns off wake detection."
        ui.wake == WakeState.UNLOCKING -> "Waiting for unlock. No voice is sent."
        resident && ui.mode == Mode.CONTINUOUS && ui.connection != Connection.ONLINE ->
            "Reconnecting. No voice is sent until the connection is back."
        resident && ui.mode == Mode.IDLE -> "Microphone off. Stop turns off all Velody features."
        else -> "Continuous conversation sends your voice to the server, even over other apps. Stop turns off all Velody features."
    }
    Text(detail, fontSize = 16.sp, color = Color(0xFFB7BED3))
    if (resident) {
        OutlinedButton(
            onClick = {
                controller.power(false)
                onDismiss()
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text("Stop", fontSize = 20.sp, color = Color(0xFFFF9B9B))
        }
        if (waiting) {
            OutlinedButton(onClick = controller::mute, modifier = Modifier.fillMaxWidth()) {
                Text("Mute and stop wake detection")
            }
        }
    }
    var permissionHelp by remember { mutableStateOf(false) }
    var notificationHelp by remember { mutableStateOf(false) }
    var microphoneHelp by remember { mutableStateOf(false) }
    /** Asks for what is missing and says so; [start] runs only when nothing is. A lesson needs no notifications. */
    fun request(start: () -> Unit, notifications: Boolean = true) {
        if (activity?.lifecycle?.currentState != Lifecycle.State.RESUMED) return
        val needsPost = notifications && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        val missing = buildList {
            if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                add(Manifest.permission.RECORD_AUDIO)
            }
            if (needsPost) add(Manifest.permission.POST_NOTIFICATIONS)
        }
        permissionHelp = notifications && missing.isNotEmpty()
        microphoneHelp = !notifications && missing.isNotEmpty()
        notificationHelp = needsPost || (notifications && !permissionHelp && !VelodyService.notificationsAllowed(activity))
        if (missing.isNotEmpty()) onRequestResidentPermissions(missing.toTypedArray()) else if (!notificationHelp) start()
    }
    if (!resident || ui.wake == WakeState.OFF && ui.mode == Mode.IDLE) {
        if (!resident) {
            Button(onClick = { request(controller::startResident) }, modifier = Modifier.fillMaxWidth(), enabled = ui.lesson == null) {
                Text("Start continuous conversation", fontSize = 20.sp)
            }
        }
        Text(
            "Wake word (experimental) uses the microphone even when the screen is off. Only speech after activation and unlock goes to the server.",
            fontSize = 16.sp, color = Color(0xFFB7BED3),
        )
        OutlinedButton(onClick = { request(controller::listenForWake) }, modifier = Modifier.fillMaxWidth(), enabled = ui.lesson == null) {
            Text("Listen for ‘하이 벨로디’")
        }
        if (permissionHelp || notificationHelp) {
            Text(
                if (permissionHelp) "Allow microphone and notifications, then tap your choice again."
                else "Enable the app and listening channel notifications, then try again.",
                fontSize = 18.sp, color = Color(0xFFFFD166),
            )
        }
        if (notificationHelp) {
            OutlinedButton(
                onClick = {
                    context.openSystemSettings(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName))
                },
                modifier = Modifier.fillMaxWidth(),
            ) {
                Text("Open notification settings", fontSize = 20.sp)
            }
        }
    }
    OwnVoiceSettings(
        ui = ui,
        onTeach = { request(controller::teachVoice, notifications = false) },
        onEnd = controller::endLesson,
        onForget = controller::forgetVoice,
    )
    if (microphoneHelp) Text("Allow the microphone, then tap again.", fontSize = 18.sp, color = Color(0xFFFFD166))
    Text(
        "Velody cursor is display-only. It cannot read the screen or interact with apps.",
        fontSize = 16.sp, color = Color(0xFFB7BED3),
    )
    OutlinedButton(
        onClick = { context.openSystemSettings(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) },
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text("Open accessibility settings", fontSize = 20.sp)
    }
    if (io.github.yhzion.velody.BuildConfig.DEBUG && resident && !waiting) {
        SettingsToggle(
            title = "Phone tasks · test screens only",
            subtitle = "Requires both ${stringResource(R.string.cursor_name)} and Velody · test screens in Android's accessibility settings. Only a requested test opens a screen, reads its controls and uses them. No screenshots or saved content. Stop or mute ends this permission. Android's accessibility access stays on until you turn it off in Accessibility settings.",
            checked = ui.phoneAccess,
            enabled = ui.mode == Mode.CONTINUOUS,
            onCheckedChange = { allow ->
                if (!allow || activity?.lifecycle?.currentState == Lifecycle.State.RESUMED) {
                    if (allow && !io.github.yhzion.velody.phone.PhoneTasks.available) {
                        Toast.makeText(context, "Enable Velody · test screens in Accessibility first.", Toast.LENGTH_SHORT).show()
                    } else controller.allowPhoneTasks(allow)
                }
            },
        )
        if (ui.phoneAccess) {
            OutlinedButton(onClick = {
                if (activity?.lifecycle?.currentState == Lifecycle.State.RESUMED) {
                    activity.startActivity(Intent().setClassName(activity, "io.github.yhzion.velody.phone.TaskLab"))
                }
            }) { Text("Open test layouts") }
        }
    }
}

/** What she knows of his call: nothing yet, a pattern of it, or a lesson that hears him now. */
@Composable
private fun OwnVoiceSettings(ui: UiState, onTeach: () -> Unit, onEnd: () -> Unit, onForget: () -> Unit) {
    val lesson = ui.lesson
    if (lesson != null) {
        Text(
            "Say ‘하이 벨로디’ and nothing else. ${lesson.heard} of ${lesson.needed}",
            fontSize = 18.sp,
            // Told by a screen reader as it changes, without interrupting what is read.
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
        val hint = when (lesson.hint) {
            LessonHint.NONE -> null
            LessonHint.UNCLEAR -> "That was too short or too long. Try again."
            LessonHint.DIFFERENT -> "That sounded different. Try again."
        }
        if (hint != null) Text(hint, fontSize = 16.sp, color = Color(0xFFFFD166))
        OutlinedButton(onClick = onEnd, modifier = Modifier.fillMaxWidth()) { Text("Cancel", fontSize = 20.sp) }
        return
    }
    // She learns only while nothing else hears him.
    val canTeach = ui.mode == Mode.IDLE && ui.wake == WakeState.OFF
    Text(
        if (ui.ownVoice) "Velody knows your voice."
        else "Velody recognizes the wake word better once it knows your voice. No sound is kept. Only a pattern of your voice stays on this phone.",
        fontSize = 16.sp, color = Color(0xFFB7BED3),
    )
    OutlinedButton(onClick = onTeach, modifier = Modifier.fillMaxWidth(), enabled = canTeach) {
        Text(if (ui.ownVoice) "Teach again" else "Teach my voice", fontSize = 20.sp)
    }
    if (ui.ownVoice) {
        OutlinedButton(onClick = onForget, modifier = Modifier.fillMaxWidth()) {
            Text("Delete my voice pattern", fontSize = 20.sp)
        }
    }
    if (!canTeach) Text("Mute the microphone to teach your voice.", fontSize = 18.sp, color = Color(0xFFFFD166))
    ui.lessonProblem?.let { Text(it, fontSize = 18.sp, color = Color(0xFFFF9B9B)) }
}

private fun Context.openSystemSettings(intent: Intent) {
    try {
        startActivity(intent)
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(this, "Couldn't open phone settings.", Toast.LENGTH_LONG).show()
    }
}

/** How something stands, in a word. */
@Composable
internal fun Badge(label: String, color: Color) {
    Box(
        Modifier
            .clip(RoundedCornerShape(50))
            .background(color.copy(alpha = 0.16f))
            .padding(horizontal = 10.dp, vertical = 5.dp),
    ) {
        Text(label, color = color, fontSize = 18.sp, fontWeight = FontWeight.Medium)
    }
}

@Composable
internal fun SettingsToggle(
    title: String,
    subtitle: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    Row(
        modifier = modifier.fillMaxWidth().toggleable(
            value = checked, enabled = enabled, role = Role.Switch, onValueChange = onCheckedChange,
        ),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title, fontSize = 20.sp, fontWeight = FontWeight.Medium)
            Text(subtitle, fontSize = 16.sp, color = Color(0xFFB7BED3))
        }
        Switch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}

