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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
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
                        updateMessage = "업데이트 정보를 찾지 못했어요."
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
                    updateMessage = e.message?.takeIf { it.isNotBlank() } ?: "업데이트를 확인하지 못했어요."
                }
            }
        }
    }

    val downloadUpdate: () -> Unit = {
        val info = updateInfo
        if (info != null && updateState == UpdateState.AVAILABLE) {
            if (!UpdateLock.tryAcquire()) {
                updateMessage = "업데이트가 이미 진행 중이에요"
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
                        updateMessage = e.message?.takeIf { it.isNotBlank() } ?: "다운로드하지 못했어요."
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
                updateMessage = "설치 권한을 허용한 뒤 다시 눌러 주세요."
            } else {
                val opened = try {
                    AppUpdater.install(context, file)
                } catch (e: Exception) {
                    false
                }
                if (opened) {
                    updateState = UpdateState.INSTALLING
                    updateMessage = "설치 관리자를 열었어요."
                } else {
                    updateState = UpdateState.ERROR
                    updateMessage = "설치 관리자를 열지 못했어요."
                }
            }
        }
    }

    LaunchedEffect(Unit) { if (checkAtOnce) checkUpdate() }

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
            Text("설정", fontSize = 28.sp, fontWeight = FontWeight.Bold)

            SettingsToggle(
                title = "날짜와 시간 표시",
                subtitle = "왼쪽 위에 보여 줘요",
                checked = ui.settings.showClock,
                onCheckedChange = { controller.updateSettings(ui.settings.copy(showClock = it)) },
                modifier = Modifier.semantics { contentDescription = "날짜와 시간 표시" },
            )

            ResidentSettings(ui, controller, onRequestResidentPermissions, onDismiss)

            Text("발표", fontSize = 22.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.semantics { heading() })
            SettingsToggle(
                title = "화면 송출",
                subtitle = when {
                    broadcast == null -> "화면이 준비되면 켤 수 있어요"
                    !broadcast.enabled -> "발표 화면에 휴대전화 화면과 소리를 공유해요"
                    broadcast.watching -> "발표 화면에 송출하고 있어요"
                    else -> "발표 화면 연결을 기다리고 있어요"
                },
                checked = broadcast?.enabled == true,
                onCheckedChange = { on ->
                    if (on) onDismiss() // first, so that nothing of the settings is on the screen when it is shown
                    onBroadcast(on)
                },
                modifier = Modifier.semantics { contentDescription = "화면 송출" },
                enabled = broadcast != null,
            )

            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("연결 상태", fontSize = 20.sp, modifier = Modifier.weight(1f))
                val (label, color) = when (ui.connection) {
                    Connection.ONLINE -> "연결됨" to Color(0xFF7BE3A1)
                    Connection.CONNECTING -> "연결 중…" to Color(0xFFFFD166)
                    Connection.OFFLINE -> "연결 안 됨" to Color(0xFFFF9B9B)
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

            Text("서버", fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
            OutlinedTextField(
                value = hostText,
                onValueChange = { hostText = it },
                modifier = Modifier.fillMaxWidth(),
                label = { Text("서버 주소") },
                singleLine = true,
            )
            OutlinedTextField(
                value = tokenText,
                onValueChange = { tokenText = it },
                modifier = Modifier.fillMaxWidth(),
                label = { Text("토큰") },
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
                Text("저장", fontSize = 20.sp)
            }

            SettingsToggle(
                title = "화면 켜 둔 채 유지",
                subtitle = "대화 중에 화면이 꺼지지 않아요",
                checked = ui.settings.keepScreenOn,
                onCheckedChange = { controller.updateSettings(ui.settings.copy(keepScreenOn = it)) },
            )

            OutlinedButton(onClick = onRequestPermissions, modifier = Modifier.fillMaxWidth()) {
                Text("권한 다시 요청", fontSize = 20.sp)
            }

            Text("앱 업데이트", fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
            Text(
                text = "현재 버전 v${versionName.ifBlank { "?" }}",
                fontSize = 20.sp,
                color = Color(0xFFB7BED3),
            )
            val statusText = when (updateState) {
                UpdateState.IDLE -> "업데이트를 확인해 보세요."
                UpdateState.CHECKING -> "새 버전을 확인하고 있어요."
                UpdateState.UP_TO_DATE -> "최신 버전을 쓰고 있어요."
                UpdateState.AVAILABLE -> "새 버전 ${updateInfo?.versionName.orEmpty()}을 설치할 수 있어요."
                UpdateState.DOWNLOADING -> "다운로드 중 ${updateProgress}%"
                UpdateState.READY -> "다운로드가 끝났어요. 설치를 눌러 주세요."
                UpdateState.INSTALLING -> "설치 관리자를 열었어요."
                UpdateState.ERROR -> updateMessage ?: "업데이트를 처리하지 못했어요."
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
                        Button(onClick = downloadUpdate) { Text("다운로드", fontSize = 18.sp) }
                        OutlinedButton(onClick = checkUpdate) { Text("다시 확인", fontSize = 18.sp) }
                    }

                    UpdateState.READY -> {
                        Button(onClick = installUpdate) { Text("설치", fontSize = 18.sp) }
                        OutlinedButton(onClick = checkUpdate) { Text("다시 확인", fontSize = 18.sp) }
                    }

                    UpdateState.DOWNLOADING, UpdateState.INSTALLING -> {
                        OutlinedButton(onClick = {}, enabled = false) {
                            Text(
                                if (updateState == UpdateState.DOWNLOADING) "다운로드 중…" else "설치 중…",
                                fontSize = 18.sp,
                            )
                        }
                    }

                    else -> {
                        OutlinedButton(onClick = checkUpdate, enabled = updateState != UpdateState.CHECKING) {
                            Text(if (updateState == UpdateState.CHECKING) "확인 중…" else "업데이트 확인", fontSize = 18.sp)
                        }
                    }
                }
            }

            OutlinedButton(
                onClick = { confirmOff = true },
                modifier = Modifier.fillMaxWidth().semantics { contentDescription = "벨로디 끄기" },
            ) {
                Text("벨로디 끄기", fontSize = 20.sp, color = Color(0xFFFF9B9B))
            }
            Spacer(Modifier.height(4.dp))
        }
    }

    if (confirmOff) AlertDialog(
        onDismissRequest = { confirmOff = false },
        title = { Text("벨로디를 끌까요?") },
        text = { Text("마이크와 노래를 끄고 서버 연결과 위치 갱신을 멈춥니다. 직접 켤 때까지 꺼져 있습니다.") },
        confirmButton = {
            TextButton(onClick = {
                controller.power(false)
                onDismiss() // turned on again, she does not come back with the settings open
            }) { Text("끄기") }
        },
        dismissButton = { TextButton(onClick = { confirmOff = false }) { Text("취소") } },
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
        Text("다른 앱에서도 대화하기", fontSize = 22.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f).semantics { heading() })
        if (resident) Badge("사용 중", Color(0xFF7BE3A1))
    }
    val detail = when {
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
            Text("중지", fontSize = 20.sp, color = Color(0xFFFF9B9B))
        }
        if (waiting) {
            OutlinedButton(onClick = controller::mute, modifier = Modifier.fillMaxWidth()) {
                Text("Mute and stop wake detection")
            }
        }
    }
    if (!resident || ui.wake == WakeState.OFF && ui.mode == Mode.IDLE) {
        var permissionHelp by remember { mutableStateOf(false) }
        var notificationHelp by remember { mutableStateOf(false) }
        fun request(start: () -> Unit) {
            if (activity?.lifecycle?.currentState != Lifecycle.State.RESUMED) return
            val needsPost = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
            val missing = buildList {
                if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                    add(Manifest.permission.RECORD_AUDIO)
                }
                if (needsPost) add(Manifest.permission.POST_NOTIFICATIONS)
            }
            permissionHelp = missing.isNotEmpty()
            notificationHelp = needsPost || (!permissionHelp && !VelodyService.notificationsAllowed(activity))
            if (permissionHelp) onRequestResidentPermissions(missing.toTypedArray()) else if (!notificationHelp) start()
        }
        if (!resident) {
            Button(onClick = { request(controller::startResident) }, modifier = Modifier.fillMaxWidth()) {
                Text("연속 대화 시작", fontSize = 20.sp)
            }
        }
        Text(
            "Wake word (experimental) uses the microphone even when the screen is off. Only speech after activation and unlock goes to the server.",
            fontSize = 16.sp, color = Color(0xFFB7BED3),
        )
        OutlinedButton(onClick = { request(controller::listenForWake) }, modifier = Modifier.fillMaxWidth()) {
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
                Text("알림 설정 열기", fontSize = 20.sp)
            }
        }
    }
    Text(
        "Velody cursor is display-only. It cannot read the screen or interact with apps.",
        fontSize = 16.sp, color = Color(0xFFB7BED3),
    )
    OutlinedButton(
        onClick = { context.openSystemSettings(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) },
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text("접근성 설정 열기", fontSize = 20.sp)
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

private fun Context.openSystemSettings(intent: Intent) {
    try {
        startActivity(intent)
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(this, "휴대전화 설정을 열지 못했어요.", Toast.LENGTH_LONG).show()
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

