package io.github.yhzion.velody

import androidx.compose.foundation.layout.statusBarsPadding
import android.webkit.PermissionRequest
import android.webkit.WebChromeClient
import android.webkit.WebView
import android.webkit.WebViewClient
import android.Manifest
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.view.PreviewView
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.LocalLifecycleOwner
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView

class MainActivity : ComponentActivity() {
    private var pendingContinuous = false

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) {
        VelodyController.refreshPermissions()
        VelodyController.checkHealth()
        if (pendingContinuous && VelodyController.micGrantedNow()) {
            pendingContinuous = false
            VelodyController.setContinuous(true)
        } else {
            pendingContinuous = false
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        VelodyController.init(applicationContext)
        setContent {
            VelodyApp(
                onRequestPermissions = { enableContinuous ->
                    pendingContinuous = enableContinuous
                    requestPermissions()
                }
            )
        }
    }

    override fun onResume() {
        super.onResume()
        VelodyController.refreshPermissions()
        VelodyController.checkHealth()
    }

    private fun requestPermissions() {
        val perms = mutableListOf(
            Manifest.permission.RECORD_AUDIO,
            Manifest.permission.CAMERA,
            Manifest.permission.ACCESS_FINE_LOCATION,
            Manifest.permission.ACCESS_COARSE_LOCATION,
        )
        if (Build.VERSION.SDK_INT >= 31) perms.add(Manifest.permission.BLUETOOTH_CONNECT)
        if (Build.VERSION.SDK_INT >= 33) perms.add(Manifest.permission.POST_NOTIFICATIONS)
        if (Build.VERSION.SDK_INT >= 37) perms.add("android.permission.ACCESS_LOCAL_NETWORK")
        permissionLauncher.launch(perms.toTypedArray())
    }
}

private val VelodyColors = darkColorScheme(
    primary = Color(0xFF7CD6C4),
    onPrimary = Color(0xFF003730),
    primaryContainer = Color(0xFF1F4D45),
    onPrimaryContainer = Color(0xFFD7F7EF),
    secondary = Color(0xFFF3C677),
    onSecondary = Color(0xFF3F2E00),
    background = Color(0xFF0E1514),
    onBackground = Color(0xFFE3F0ED),
    surface = Color(0xFF162120),
    onSurface = Color(0xFFE3F0ED),
    surfaceVariant = Color(0xFF20302E),
    onSurfaceVariant = Color(0xFFAFC4BF),
    error = Color(0xFFFFB4AB),
)

@Composable
private fun VelodyApp(onRequestPermissions: (Boolean) -> Unit) {
    var ui by remember { mutableStateOf(VelodyController.snapshot()) }
    DisposableEffect(Unit) {
        val listener: (VelodyUiState) -> Unit = { ui = it }
        VelodyController.addListener(listener)
        onDispose { VelodyController.removeListener(listener) }
    }
    LaunchedEffect(Unit) { VelodyController.checkForUpdate() }
    var serverText by remember { mutableStateOf(ui.serverUrl) }
    LaunchedEffect(ui.serverUrl) { serverText = ui.serverUrl }
    var logExpanded by remember { mutableStateOf(false) }
    var wrongText by remember { mutableStateOf("") }
    var rightText by remember { mutableStateOf("") }
    var silenceText by remember { mutableStateOf(ui.silenceFlushMs.toString()) }
    var compactTurnsText by remember { mutableStateOf(ui.compactTurnThreshold.toString()) }
    var compactTokensText by remember { mutableStateOf(ui.compactTokenThreshold.toString()) }
    var compactIntervalText by remember { mutableStateOf(ui.compactIntervalTurns.toString()) }
    var showHaru by remember { mutableStateOf(false) }
    LaunchedEffect(ui.silenceFlushMs, ui.compactTurnThreshold, ui.compactTokenThreshold, ui.compactIntervalTurns) {
        silenceText = ui.silenceFlushMs.toString()
        compactTurnsText = ui.compactTurnThreshold.toString()
        compactTokensText = ui.compactTokenThreshold.toString()
        compactIntervalText = ui.compactIntervalTurns.toString()
    }

    MaterialTheme(colorScheme = VelodyColors) {
        if (showHaru) {
            HaruScreen(onBack = { showHaru = false })
            return@MaterialTheme
        }
        Surface(modifier = Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            Box(
                modifier = Modifier.fillMaxSize().imePadding(),
                contentAlignment = Alignment.TopCenter,
            ) {
                Column(
                    modifier = Modifier
                        .widthIn(max = 720.dp)
                        .fillMaxWidth()
                        .fillMaxHeight()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 20.dp, vertical = 16.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                "velody",
                                fontSize = 34.sp,
                                fontWeight = FontWeight.Bold,
                                color = MaterialTheme.colorScheme.primary
                            )
                            Text(
                                "Velo 음성 매니저 · Fold8 PoC",
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        ConnectionPill(ui.connected)
                    }

                    Spacer(Modifier.height(12.dp))

                    if (ui.cameraActive) {
                        CameraPreview(ui.cameraActive) { VelodyController.onGazeUpdate(it) }
                        Spacer(Modifier.height(10.dp))
                    }

                    StatusCard(ui)
                    Spacer(Modifier.height(14.dp))
                    MicButton(ui)
                    Text(
                        hintFor(ui.state, ui.continuous),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )
                    Spacer(Modifier.height(10.dp))
                    FilledTonalButton(
                        onClick = {
                            VelodyController.setContinuous(false)
                            showHaru = true
                        },
                        modifier = Modifier.fillMaxWidth(),
                        enabled = ui.micGranted,
                    ) {
                        Text("Haru 음성 대화 (PoC)")
                    }
                    Text(
                        "카메라·입 모양 확인 없이 Haru 전이중 음성으로 대화합니다.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )

                    if (!ui.micGranted || !ui.locationGranted || !ui.cameraGranted) {
                        Spacer(Modifier.height(10.dp))
                        Button(onClick = { onRequestPermissions(false) }, modifier = Modifier.fillMaxWidth()) {
                            Text("마이크·카메라·위치 권한 허용")
                        }
                    }

                    Spacer(Modifier.height(14.dp))
                    ContinuousCard(ui) { checked ->
                        if (checked && !ui.micGranted) onRequestPermissions(true) else VelodyController.setContinuous(
                            checked
                        )
                    }
                    Spacer(Modifier.height(14.dp))
                    VoiceprintCard(ui, onRequestPermissions)
                    Spacer(Modifier.height(14.dp))
                    if (ui.continuous) {
                        MicModeCard(ui)
                    }
                    Spacer(Modifier.height(14.dp))
                    CorrectionCard(ui, wrongText, rightText, { wrongText = it }, { rightText = it }, {
                        VelodyController.addManualCorrection(wrongText, rightText)
                        wrongText = ""
                        rightText = ""
                    })
                    Spacer(Modifier.height(14.dp))
                    SettingsCard(
                        ui = ui,
                        silenceText = silenceText,
                        compactTurnsText = compactTurnsText,
                        compactTokensText = compactTokensText,
                        compactIntervalText = compactIntervalText,
                        onSilence = { silenceText = it },
                        onCompactTurns = { compactTurnsText = it },
                        onCompactTokens = { compactTokensText = it },
                        onCompactInterval = { compactIntervalText = it },
                        onSaveSilence = { silenceText.toIntOrNull()?.let { VelodyController.setSilenceFlushMs(it) } },
                        onSaveCompact = {
                            VelodyController.setCompactThresholds(
                                compactTurnsText.toIntOrNull() ?: DEFAULT_COMPACT_TURN_THRESHOLD,
                                compactTokensText.toIntOrNull() ?: DEFAULT_COMPACT_TOKEN_THRESHOLD,
                                compactIntervalText.toIntOrNull() ?: DEFAULT_COMPACT_INTERVAL_TURNS,
                            )
                        },
                    )

                    Spacer(Modifier.height(14.dp))
                    Text(
                        "빠른 명령",
                        modifier = Modifier.fillMaxWidth(),
                        style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    Spacer(Modifier.height(8.dp))
                    Row(
                        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        QuickChip("결정할 것 있니?", "현재 내가 결정해야 하는 것들이 있니?")
                        QuickChip("세션 브리핑", "현재 작업중인 세션들에 대한 브리핑해줘")
                        QuickChip("세션 목록", "세션 목록 알려줘")
                        QuickChip("Velo 열기", "벨로 열어줘")
                    }

                    Spacer(Modifier.height(16.dp))
                    Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            "대화 기록",
                            modifier = Modifier.weight(1f),
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        TextButton(onClick = { logExpanded = !logExpanded }) { Text(if (logExpanded) "접기" else "펼치기") }
                    }
                    val entries = if (logExpanded) ui.log else ui.log.takeLast(4)
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        for (entry in entries) ChatBubble(entry)
                    }

                    if (ui.error != null) {
                        Spacer(Modifier.height(8.dp))
                        Text(
                            ui.error ?: "",
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.fillMaxWidth()
                        )
                    }

                    Spacer(Modifier.height(16.dp))
                    Card(
                        modifier = Modifier.fillMaxWidth(),
                        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
                    ) {
                        Column(Modifier.fillMaxWidth().padding(16.dp)) {
                            Text(
                                "백엔드",
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                            Spacer(Modifier.height(8.dp))
                            OutlinedTextField(
                                value = serverText,
                                onValueChange = { serverText = it },
                                modifier = Modifier.fillMaxWidth(),
                                label = { Text("velody bridge 주소") },
                                singleLine = true,
                            )
                            Spacer(Modifier.height(8.dp))
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Button(
                                    onClick = { VelodyController.setServerUrl(serverText) },
                                    modifier = Modifier.weight(1f)
                                ) { Text("저장") }
                                OutlinedButton(
                                    onClick = { VelodyController.checkHealth() },
                                    modifier = Modifier.weight(1f)
                                ) { Text("연결 확인") }
                            }
                            Spacer(Modifier.height(8.dp))
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                OutlinedButton(
                                    onClick = { VelodyController.openVelo() },
                                    modifier = Modifier.weight(1f)
                                ) { Text("Velo 열기") }
                                OutlinedButton(
                                    onClick = { VelodyController.runTextCommand("세션 목록 알려줘") },
                                    modifier = Modifier.weight(1f)
                                ) { Text("세션 목록") }
                            }
                        }
                    }

                    UpdateCard(ui)
                    Spacer(Modifier.height(14.dp))
                    Spacer(Modifier.height(12.dp))
                    Text(
                        "음성은 워크스테이션에서 faster-whisper로 전사되고, 화자·얼굴 확인도 서버에서 처리됩니다. 시선 추적은 폰의 NNAPI(Hexagon) 우선, 실패 시 CPU로 동작합니다.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                    )
                    Spacer(Modifier.height(24.dp))
                }
            }
        }
    }
}

@Composable
private fun CameraPreview(active: Boolean, onGaze: (GazeState) -> Unit) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val previewView = remember { PreviewView(context) }
    DisposableEffect(active) {
        if (active) FaceCamera.start(context, lifecycleOwner, previewView, onGaze)
        else FaceCamera.stop()
        onDispose { if (active) FaceCamera.stop() }
    }
    if (!active) return
    AndroidView(
        factory = { previewView },
        modifier = Modifier
            .fillMaxWidth()
            .height(220.dp)
            .clip(RoundedCornerShape(16.dp)),
    )
}

@Composable
private fun StatusCard(ui: VelodyUiState) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(stateLabel(ui.state), color = stateColor(ui.state), fontWeight = FontWeight.SemiBold)
                if (ui.bargeIn) {
                    Spacer(Modifier.size(8.dp))
                    Text("끼어들기", color = MaterialTheme.colorScheme.primary, style = MaterialTheme.typography.bodySmall)
                }
                if (!ui.speechAvailable) {
                    Spacer(Modifier.size(8.dp))
                    Text(
                        "음성 인식 사용 불가",
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall
                    )
                }
            }
            Spacer(Modifier.height(8.dp))
            Text(
                when (ui.state) {
                    VoiceState.LISTENING -> ui.partial.ifBlank { "말씀하세요…" }
                    VoiceState.THINKING -> ui.partial.ifBlank { ui.lastUser.ifBlank { "처리 중…" } }
                    VoiceState.SPEAKING -> ui.lastAssistant.ifBlank { "말하는 중…" }
                    VoiceState.IDLE -> ui.lastUser.ifBlank { "마이크 버튼을 누르고 말하거나 빠른 명령을 눌러 보세요." }
                },
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurface,
            )
            if (ui.lastAssistant.isNotBlank() && ui.state != VoiceState.SPEAKING) {
                Spacer(Modifier.height(6.dp))
                Text(
                    "최근 응답: ${ui.lastAssistant}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
            Spacer(Modifier.height(6.dp))
            Text(
                ui.locationText,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
            if (ui.summaryText.isNotBlank()) {
                Spacer(Modifier.height(6.dp))
                Text(
                    "컴팩트 요약: ${ui.summaryText}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.primary
                )
            }
        }
    }
}

@Composable
private fun MicButton(ui: VelodyUiState) {
    Box(
        modifier = Modifier
            .size(160.dp)
            .clip(CircleShape)
            .background(buttonColor(ui.state))
            .clickable { VelodyController.onMicPressed() },
        contentAlignment = Alignment.Center,
    ) {
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            Text(
                buttonLabel(ui.state, ui.continuous),
                color = buttonTextColor(ui.state),
                fontSize = 19.sp,
                fontWeight = FontWeight.Bold,
                textAlign = TextAlign.Center
            )
            if (ui.state == VoiceState.THINKING) {
                Spacer(Modifier.height(6.dp))
                CircularProgressIndicator(
                    modifier = Modifier.size(20.dp),
                    color = buttonTextColor(ui.state),
                    strokeWidth = 2.dp
                )
            }
        }
    }
}

@Composable
private fun ContinuousCard(ui: VelodyUiState, onChange: (Boolean) -> Unit) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text("연속 대화", fontWeight = FontWeight.SemiBold)
                Text(
                    "말이 끝나면 다시 듣고, 응답 중에도 끼어들 수 있습니다",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
            Switch(checked = ui.continuous, onCheckedChange = onChange)
        }
    }
}

@Composable
private fun VoiceprintCard(ui: VelodyUiState, onRequestPermissions: (Boolean) -> Unit) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    Text("음성 지문", fontWeight = FontWeight.SemiBold)
                    Text(
                        if (ui.voiceprintProfile) "등록됨 · 음성만으로 확인" else "미등록 · 서로 다른 문장 3개로 등록",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(checked = ui.voiceprintEnabled, onCheckedChange = { VelodyController.setVoiceprintEnabled(it) })
            }
            Text(
                "얼굴이나 카메라는 쓰지 않습니다. 임베딩·비교는 워크스테이션에서 처리하고 폰은 녹음·전송만 합니다.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(8.dp))
            if (ui.enrollmentActive) {
                Text(
                    "등록 ${minOf(ui.enrollmentStep + 1, ENROLL_SAMPLES)}/$ENROLL_SAMPLES: ${ui.enrollmentPrompt}",
                    fontWeight = FontWeight.SemiBold
                )
                Spacer(Modifier.height(6.dp))
                Text(
                    "표시된 문장을 3.5초씩 소리 내어 읽어 주세요. 음성이 작거나 서로 다르면 다시 녹음해 달라고 요청합니다.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                Spacer(Modifier.height(8.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Button(onClick = { VelodyController.recordEnrollmentSample() }, enabled = !ui.enrollmentRecording) {
                        Text(if (ui.enrollmentRecording) "녹음 중…" else "녹음 시작")
                    }
                    OutlinedButton(onClick = { VelodyController.cancelEnrollment() }) { Text("취소") }
                }
            } else {
                Button(onClick = { VelodyController.startEnrollment() }, enabled = ui.micGranted) {
                    Text(if (ui.voiceprintProfile) "다시 등록" else "음성 지문 등록")
                }
                if (!ui.micGranted) {
                    Spacer(Modifier.height(6.dp))
                    TextButton(onClick = { onRequestPermissions(false) }) { Text("마이크 권한 허용") }
                }
            }
            ui.enrollmentError?.let {
                Spacer(Modifier.height(6.dp))
                Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@Composable
private fun LipGateCard(ui: VelodyUiState) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    Text("입 모양 확인(활성 화자)", fontWeight = FontWeight.SemiBold)
                    Text(
                        if (ui.lipMotion) "입술 움직임 감지" else "입술 움직임 없음",
                        style = MaterialTheme.typography.bodySmall,
                        color = if (ui.lipMotion) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(checked = ui.lipGateEnabled, onCheckedChange = { VelodyController.setLipGateEnabled(it) })
            }
            Text(
                "카메라 위치·화면과의 시차와 무관하게 입술 움직임만 봅니다. 주변 소리가 있어도 입술이 움직이지 않으면 받지 않습니다.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                "입 모양 ${
                    String.format(java.util.Locale.US, "%.0f", ui.mouthOpen * 100)
                }% · 가속기 ${if (ui.gazeAccelerator == "nnapi") "NNAPI(Hexagon) 우선" else "CPU"}",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            ui.gazeError?.let {
                Text(
                    it,
                    color = MaterialTheme.colorScheme.error,
                    style = MaterialTheme.typography.bodySmall
                )
            }
        }
    }
}

@Composable
private fun MicModeCard(ui: VelodyUiState) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            Text("녹음 모드", fontWeight = FontWeight.SemiBold)
            Text(
                "지향성 집중은 통신 음성 처리(AEC/NS/AGC)로 화자에 집중하는 빔포밍 유사 모드입니다. 단말에 따라 효과가 다릅니다.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Spacer(Modifier.height(8.dp))
            Row(
                modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                for (mode in MicMode.entries) {
                    if (mode == ui.micMode) {
                        Button(onClick = { VelodyController.setMicMode(mode) }) { Text(mode.label) }
                    } else {
                        OutlinedButton(onClick = { VelodyController.setMicMode(mode) }) { Text(mode.label) }
                    }
                }
            }
        }
    }
}

@Composable
private fun CorrectionCard(
    ui: VelodyUiState,
    wrongText: String,
    rightText: String,
    onWrong: (String) -> Unit,
    onRight: (String) -> Unit,
    onAdd: () -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            Text("교정 사전", fontWeight = FontWeight.SemiBold)
            Text(
                "오인식 → 정답. 다음 전사·정제에서 자동 치환됩니다.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
            Spacer(Modifier.height(8.dp))
            for (c in ui.corrections) {
                Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        "${c.wrong} → ${c.right} (${c.count}회)",
                        modifier = Modifier.weight(1f),
                        style = MaterialTheme.typography.bodyMedium
                    )
                    TextButton(onClick = { VelodyController.deleteCorrection(c.wrong) }) { Text("삭제") }
                }
            }
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = wrongText,
                    onValueChange = onWrong,
                    modifier = Modifier.weight(1f),
                    label = { Text("오인식") },
                    singleLine = true
                )
                OutlinedTextField(
                    value = rightText,
                    onValueChange = onRight,
                    modifier = Modifier.weight(1f),
                    label = { Text("정답") },
                    singleLine = true
                )
            }
            Spacer(Modifier.height(6.dp))
            Button(onClick = onAdd) { Text("추가") }
        }
    }
}

@Composable
private fun SettingsCard(
    ui: VelodyUiState,
    silenceText: String,
    compactTurnsText: String,
    compactTokensText: String,
    compactIntervalText: String,
    onSilence: (String) -> Unit,
    onCompactTurns: (String) -> Unit,
    onCompactTokens: (String) -> Unit,
    onCompactInterval: (String) -> Unit,
    onSaveSilence: () -> Unit,
    onSaveCompact: () -> Unit,
) {
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface)
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            Text("고급 설정", fontWeight = FontWeight.SemiBold)
            Text(
                "무음 딜레이와 컴팩트 임계값·주기를 분리해 설정합니다.",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
            Spacer(Modifier.height(8.dp))
            OutlinedTextField(
                value = silenceText,
                onValueChange = onSilence,
                modifier = Modifier.fillMaxWidth(),
                label = { Text("무음 딜레이(ms, 기본 1800)") },
                singleLine = true,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
            )
            Spacer(Modifier.height(6.dp))
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = compactTurnsText,
                    onValueChange = onCompactTurns,
                    modifier = Modifier.weight(1f),
                    label = { Text("턴 임계") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number)
                )
                OutlinedTextField(
                    value = compactTokensText,
                    onValueChange = onCompactTokens,
                    modifier = Modifier.weight(1f),
                    label = { Text("토큰 임계") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number)
                )
                OutlinedTextField(
                    value = compactIntervalText,
                    onValueChange = onCompactInterval,
                    modifier = Modifier.weight(1f),
                    label = { Text("요약 주기(턴)") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number)
                )
            }
            Spacer(Modifier.height(8.dp))
            Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedButton(onClick = onSaveSilence, modifier = Modifier.weight(1f)) { Text("딜레이 저장") }
                OutlinedButton(onClick = onSaveCompact, modifier = Modifier.weight(1f)) { Text("컴팩트 설정 저장") }
            }
            Spacer(Modifier.height(6.dp))
            Text(
                "컴팩트: ${ui.turnsSinceCompact}턴 / 임계 ${ui.compactTurnThreshold}턴 · ${ui.tokensSinceCompact}토큰 / 임계 ${ui.compactTokenThreshold} · 주기 ${ui.compactIntervalTurns}턴",
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@Composable
private fun UpdateCard(ui: VelodyUiState) {
    val uriHandler = LocalUriHandler.current
    Card(
        modifier = Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
    ) {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(modifier = Modifier.weight(1f)) {
                    Text("앱 업데이트", fontWeight = FontWeight.SemiBold)
                    Text(
                        "현재 v${ui.currentVersionName.ifBlank { "?" }}",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Surface(shape = RoundedCornerShape(50), color = MaterialTheme.colorScheme.primary.copy(alpha = 0.16f)) {
                    Text(
                        when (ui.updateState) {
                            UpdateState.CHECKING -> "확인 중"
                            UpdateState.AVAILABLE -> "새 버전"
                            UpdateState.DOWNLOADING -> "다운로드 중"
                            UpdateState.READY -> "설치 가능"
                            UpdateState.INSTALLING -> "설치 중"
                            UpdateState.ERROR -> "오류"
                            UpdateState.UP_TO_DATE -> "최신"
                            UpdateState.IDLE -> "미확인"
                        },
                        color = MaterialTheme.colorScheme.primary,
                        style = MaterialTheme.typography.labelMedium,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                    )
                }
            }
            Spacer(Modifier.height(6.dp))
            Text(
                when (ui.updateState) {
                    UpdateState.CHECKING -> "GitHub Releases를 확인하고 있습니다."
                    UpdateState.UP_TO_DATE -> "최신 버전을 사용 중입니다."
                    UpdateState.AVAILABLE -> "새 버전 ${ui.updateInfo?.versionName.orEmpty()}을 설치할 수 있습니다."
                    UpdateState.DOWNLOADING -> "APK 다운로드 중 ${ui.updateProgress}%"
                    UpdateState.READY -> "다운로드가 끝났습니다. 설치를 눌러 주세요."
                    UpdateState.INSTALLING -> "설치 관리자를 열었습니다."
                    UpdateState.ERROR -> ui.updateError ?: "업데이트를 확인하지 못했습니다."
                    UpdateState.IDLE -> "업데이트를 확인해 주세요."
                },
                style = MaterialTheme.typography.bodySmall,
                color = if (ui.updateState == UpdateState.ERROR) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            ui.updateInfo?.let { info ->
                if (ui.updateState == UpdateState.AVAILABLE || ui.updateState == UpdateState.READY) {
                    Spacer(Modifier.height(6.dp))
                    if (info.notes.isNotBlank()) {
                        Text(
                            info.notes.take(600),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    if (info.notesUrl.isNotBlank()) {
                        TextButton(onClick = { uriHandler.openUri(info.notesUrl) }) { Text("릴리즈 노트 보기") }
                    }
                }
            }
            if (ui.updateState == UpdateState.DOWNLOADING) {
                Spacer(Modifier.height(8.dp))
                LinearProgressIndicator(
                    progress = { ui.updateProgress / 100f },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            Spacer(Modifier.height(8.dp))
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                when (ui.updateState) {
                    UpdateState.AVAILABLE -> {
                        Button(onClick = { VelodyController.downloadUpdate() }) { Text("다운로드") }
                        OutlinedButton(onClick = { VelodyController.checkForUpdate() }) { Text("다시 확인") }
                    }

                    UpdateState.READY -> {
                        Button(onClick = { VelodyController.installUpdate() }) { Text("설치") }
                        OutlinedButton(onClick = { VelodyController.checkForUpdate() }) { Text("다시 확인") }
                    }

                    UpdateState.DOWNLOADING, UpdateState.INSTALLING -> {
                        OutlinedButton(onClick = {}) { Text(if (ui.updateState == UpdateState.DOWNLOADING) "다운로드 중…" else "설치 중…") }
                    }

                    else -> {
                        OutlinedButton(onClick = { VelodyController.checkForUpdate() }) { Text("업데이트 확인") }
                    }
                }
            }
        }
    }
}

@Composable
private fun ConnectionPill(connected: Boolean?) {
    val (label, color) = when (connected) {
        true -> "연결됨" to MaterialTheme.colorScheme.primary
        false -> "연결 안 됨" to MaterialTheme.colorScheme.error
        null -> "확인 중" to MaterialTheme.colorScheme.onSurfaceVariant
    }
    Surface(shape = RoundedCornerShape(50), color = color.copy(alpha = 0.16f)) {
        Text(
            label,
            color = color,
            style = MaterialTheme.typography.labelMedium,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
        )
    }
}

@Composable
private fun QuickChip(label: String, command: String) {
    FilledTonalButton(onClick = { VelodyController.runTextCommand(command) }) { Text(label) }
}

@Composable
private fun ChatBubble(entry: ChatEntry) {
    val isUser = entry.fromUser
    val bg = if (isUser) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceVariant
    val fg = if (isUser) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurfaceVariant
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = if (isUser) Arrangement.End else Arrangement.Start
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth(0.88f)
                .clip(RoundedCornerShape(14.dp))
                .background(bg)
                .padding(horizontal = 12.dp, vertical = 8.dp),
        ) {
            Text(
                if (isUser) "나" else "velody",
                style = MaterialTheme.typography.labelSmall,
                color = fg.copy(alpha = 0.72f)
            )
            Text(entry.text, style = MaterialTheme.typography.bodyMedium, color = fg)
            if (entry.detail.isNotBlank()) {
                Spacer(Modifier.height(4.dp))
                Text(entry.detail.take(900), style = MaterialTheme.typography.bodySmall, color = fg.copy(alpha = 0.75f))
            }
        }
    }
}

private fun stateLabel(state: VoiceState): String = when (state) {
    VoiceState.IDLE -> "대기 중"
    VoiceState.LISTENING -> "듣는 중"
    VoiceState.THINKING -> "확인 중"
    VoiceState.SPEAKING -> "말하는 중"
}

@Composable
private fun stateColor(state: VoiceState): Color = when (state) {
    VoiceState.IDLE -> MaterialTheme.colorScheme.onSurfaceVariant
    VoiceState.LISTENING -> MaterialTheme.colorScheme.primary
    VoiceState.THINKING -> MaterialTheme.colorScheme.secondary
    VoiceState.SPEAKING -> MaterialTheme.colorScheme.primary
}

private fun buttonLabel(state: VoiceState, continuous: Boolean): String {
    if (!continuous) return "연속 대화 켜기"
    return when (state) {
        VoiceState.IDLE -> "말하기"
        VoiceState.LISTENING -> "듣는 중\n탭해서 끄기"
        VoiceState.THINKING -> "확인 중"
        VoiceState.SPEAKING -> "말하는 중\n탭해서 끄기"
    }
}

private fun hintFor(state: VoiceState, continuous: Boolean): String {
    if (!continuous) return "연속 대화를 켜면 음성을 듣습니다. 텍스트 명령은 그대로 쓸 수 있습니다."
    return when (state) {
        VoiceState.IDLE -> "말씀하세요. 이어폰 마이크로도 들을 수 있습니다."
        VoiceState.LISTENING -> "말씀을 마치면 자동으로 인식합니다."
        VoiceState.THINKING -> "확인하고 있습니다. 응답 중에도 말씀하시면 끼어들 수 있습니다."
        VoiceState.SPEAKING -> "응답을 읽고 있습니다. 말씀하시면 끊고 바로 들을게요."
    }
}

@Composable
private fun buttonColor(state: VoiceState): Color = when (state) {
    VoiceState.IDLE -> MaterialTheme.colorScheme.surfaceVariant
    VoiceState.LISTENING -> MaterialTheme.colorScheme.primary
    VoiceState.THINKING -> MaterialTheme.colorScheme.secondary
    VoiceState.SPEAKING -> MaterialTheme.colorScheme.primaryContainer
}

@Composable
private fun buttonTextColor(state: VoiceState): Color = when (state) {
    VoiceState.IDLE -> MaterialTheme.colorScheme.onSurfaceVariant
    VoiceState.LISTENING -> MaterialTheme.colorScheme.onPrimary
    VoiceState.THINKING -> MaterialTheme.colorScheme.onSecondary
    VoiceState.SPEAKING -> MaterialTheme.colorScheme.onPrimaryContainer
}

internal fun haruUrl(serverUrl: String): String {
    require(serverUrl.isNotBlank()) { "serverUrl must not be blank" }
    return "http://localhost:8111/"
}

@Composable
private fun HaruScreen(onBack: () -> Unit) {
    Column(modifier = Modifier.fillMaxSize().statusBarsPadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            TextButton(onClick = onBack) { Text("← velody") }
            Text(
                "Haru 음성 대화",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
            )
        }
        AndroidView(
            factory = { ctx ->
                WebView(ctx).apply {
                    settings.javaScriptEnabled = true
                    settings.domStorageEnabled = true
                    settings.mediaPlaybackRequiresUserGesture = false
                    webViewClient = WebViewClient()
                    webChromeClient = object : WebChromeClient() {
                        override fun onPermissionRequest(request: PermissionRequest) {
                            if (PermissionRequest.RESOURCE_AUDIO_CAPTURE in request.resources) {
                                request.grant(arrayOf(PermissionRequest.RESOURCE_AUDIO_CAPTURE))
                            } else {
                                request.deny()
                            }
                        }
                    }
                    loadUrl(haruUrl(VelodyController.snapshot().serverUrl))
                }
            },
            modifier = Modifier.fillMaxWidth().weight(1f),
        )
    }
}
