package io.github.yhzion.velody

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.MediaPlayer
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.media.audiofx.AutomaticGainControl
import android.os.Build
import android.os.CancellationSignal
import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.Locale
import java.util.UUID
import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.sqrt

const val DEFAULT_SERVER_URL = "http://100.97.34.29:8120"
const val DEFAULT_SILENCE_FLUSH_MS = 1800
const val DEFAULT_COMPACT_TURN_THRESHOLD = 12
const val DEFAULT_COMPACT_TOKEN_THRESHOLD = 6000
const val DEFAULT_COMPACT_INTERVAL_TURNS = 4
const val ENROLL_SAMPLES = 3

private val ENROLL_PROMPTS = listOf(
    "안녕하세요, 벨로디입니다.",
    "오늘 날씨를 알려주세요.",
    "세션 목록을 브리핑해 주세요.",
)

data class ChatEntry(
    val fromUser: Boolean,
    val text: String,
    val detail: String = "",
    val timeMs: Long = System.currentTimeMillis(),
)

data class LocationInfo(
    val lat: Double,
    val lon: Double,
    val accuracy: Float,
    val timeMs: Long,
)

data class CorrectionEntry(
    val wrong: String,
    val right: String,
    val count: Int,
    val createdAt: Long,
    val updatedAt: Long,
)

enum class VoiceState { IDLE, LISTENING, THINKING, SPEAKING }
enum class MicMode(val label: String, val source: Int, val directional: Boolean) {
    GENERAL("일반 마이크", MediaRecorder.AudioSource.MIC, false),
    RECOGNITION("음성 인식", MediaRecorder.AudioSource.VOICE_RECOGNITION, false),
    COMMUNICATION("음성 통신", MediaRecorder.AudioSource.VOICE_COMMUNICATION, false),
    DIRECTIONAL("지향성 집중(빔포밍 유사)", MediaRecorder.AudioSource.VOICE_COMMUNICATION, true),
}

data class GazeState(
    val looking: Boolean = false,
    val confidence: Float = 0f,
    val accelerator: String = "cpu",
    val mouthOpen: Float = 0f,
    val lipMotion: Boolean = false,
    val error: String? = null,
)

data class VelodyUiState(
    val state: VoiceState = VoiceState.IDLE,
    val partial: String = "",
    val lastUser: String = "",
    val lastAssistant: String = "",
    val log: List<ChatEntry> = emptyList(),
    val continuous: Boolean = false,
    val serverUrl: String = DEFAULT_SERVER_URL,
    val speechAvailable: Boolean = true,
    val connected: Boolean? = null,
    val error: String? = null,
    val micGranted: Boolean = false,
    val locationGranted: Boolean = false,
    val cameraGranted: Boolean = false,
    val locationText: String = "위치 확인 중",
    val bargeIn: Boolean = false,
    val voiceprintEnabled: Boolean = false,
    val voiceprintProfile: Boolean = false,
    val enrollmentActive: Boolean = false,
    val enrollmentStep: Int = 0,
    val enrollmentPrompt: String = "",
    val enrollmentRecording: Boolean = false,
    val enrollmentError: String? = null,
    val gazeEnabled: Boolean = false,
    val gazeLooking: Boolean = false,
    val gazeConfidence: Float = 0f,
    val gazeAccelerator: String = "cpu",
    val gazeError: String? = null,
    val cameraActive: Boolean = false,
    val corrections: List<CorrectionEntry> = emptyList(),
    val silenceFlushMs: Int = DEFAULT_SILENCE_FLUSH_MS,
    val compactTurnThreshold: Int = DEFAULT_COMPACT_TURN_THRESHOLD,
    val compactTokenThreshold: Int = DEFAULT_COMPACT_TOKEN_THRESHOLD,
    val compactIntervalTurns: Int = DEFAULT_COMPACT_INTERVAL_TURNS,
    val turnsSinceCompact: Int = 0,
    val tokensSinceCompact: Int = 0,
    val summaryText: String = "",
    val languageTag: String = "",
    val currentVersionName: String = "",
    val updateState: UpdateState = UpdateState.IDLE,
    val updateInfo: UpdateInfo? = null,
    val updateProgress: Int = 0,
    val updateError: String? = null,
    val lipGateEnabled: Boolean = false,
    val lipMotion: Boolean = false,
    val mouthOpen: Float = 0f,
    val micMode: MicMode = MicMode.DIRECTIONAL,
)

object VelodyController {
    private const val TAG = "Velody"
    private const val PREFS = "velody"
    private const val KEY_SERVER = "server_url"
    private const val KEY_CONTINUOUS = "continuous"
    private const val KEY_HISTORY = "conversation_history"
    private const val KEY_SUMMARY = "conversation_summary"
    private const val KEY_VOICEPRINT = "voiceprint_enabled"
    private const val KEY_GAZE = "gaze_enabled"
    private const val KEY_LIP_GATE = "lip_gate_enabled"
    private const val KEY_MIC_MODE = "mic_mode"
    private const val KEY_SILENCE_FLUSH = "silence_flush_ms"
    private const val KEY_COMPACT_TURNS = "compact_turn_threshold"
    private const val KEY_COMPACT_TOKENS = "compact_token_threshold"
    private const val KEY_COMPACT_INTERVAL = "compact_interval_turns"
    private const val SAMPLE_RATE = 16000
    private const val CHANNEL = AudioFormat.CHANNEL_IN_MONO
    private const val ENCODING = AudioFormat.ENCODING_PCM_16BIT

    private val main = Handler(Looper.getMainLooper())
    private val io = Executors.newSingleThreadExecutor()
    private val enrollmentExecutor = Executors.newSingleThreadExecutor()
    private val listeners = mutableListOf<(VelodyUiState) -> Unit>()

    private var appContext: Context? = null
    private var prefs: SharedPreferences? = null

    private var state = VoiceState.IDLE
    private var partial = ""
    private var lastUser = ""
    private var lastAssistant = ""
    private val log = mutableListOf<ChatEntry>()
    private val history = mutableListOf<JSONObject>()
    private var summary: JSONObject? = null
    private var turnsSinceCompact = 0
    private var tokensSinceCompact = 0
    private var compactStatus: String = ""

    private var continuous = false
    private var serverUrl = DEFAULT_SERVER_URL
    private var connected: Boolean? = null
    private var error: String? = null
    private var lastLocation: LocationInfo? = null

    private var micGranted = false
    private var locationGranted = false
    private var cameraGranted = false
    private var speechAvailable = true

    private var processing = false
    private var speakingFinal = false
    private var currentRequestId: String? = null
    private var pendingWaiting: Runnable? = null
    private var currentSpokenText = ""
    private var bargeInActive = false
    private var audioPaused = false
    private var manualListening = false

    private var captureThread: Thread? = null
    private var audioRecord: AudioRecord? = null

    @Volatile
    private var captureGeneration = 0

    @Volatile
    private var silenceFlushMs = DEFAULT_SILENCE_FLUSH_MS

    private var voiceprintEnabled = false
    private var voiceprintProfile: JSONObject? = null
    private var gazeEnabled = false
    private var gazeLooking = false
    private var gazeConfidence = 0f
    private var gazeAccelerator = "cpu"
    private var gazeError: String? = null
    private var cameraActive = false
    private var enrollmentActive = false
    private var enrollmentStep = 0
    private var enrollmentRecording = false
    private var enrollmentError: String? = null
    private val enrollmentSamples = mutableListOf<JSONObject>()

    private var compactTurnThreshold = DEFAULT_COMPACT_TURN_THRESHOLD
    private var compactTokenThreshold = DEFAULT_COMPACT_TOKEN_THRESHOLD
    private var compactIntervalTurns = DEFAULT_COMPACT_INTERVAL_TURNS
    private var currentVersionName = ""
    private var currentVersionCode = 0L
    private var updateState = UpdateState.IDLE
    private var updateInfo: UpdateInfo? = null
    private var updateProgress = 0
    private var updateError: String? = null
    private var updateFile: File? = null
    private var lipGateEnabled = false
    private var lipMotionSeen = false
    private var lipMotion = false
    private var mouthOpen = 0f
    private var micMode = MicMode.DIRECTIONAL
    private val corrections = mutableListOf<CorrectionEntry>()

    private data class AudioItem(
        val url: String,
        val id: String,
        val isFinal: Boolean,
        val onDone: (() -> Unit)? = null,
        val text: String = "",
    )

    private val audioQueue = ArrayDeque<AudioItem>()
    private var player: MediaPlayer? = null
    private var currentAudio: AudioItem? = null

    fun init(context: Context) {
        if (appContext != null) return
        val ctx = context.applicationContext
        appContext = ctx
        prefs = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        serverUrl = prefs?.getString(KEY_SERVER, DEFAULT_SERVER_URL) ?: DEFAULT_SERVER_URL
        continuous = prefs?.getBoolean(KEY_CONTINUOUS, false) ?: false
        voiceprintEnabled = prefs?.getBoolean(KEY_VOICEPRINT, false) ?: false
        gazeEnabled = prefs?.getBoolean(KEY_GAZE, false) ?: false
        lipGateEnabled = prefs?.getBoolean(KEY_LIP_GATE, true) ?: true
        micMode = MicMode.entries.getOrElse(
            prefs?.getInt(KEY_MIC_MODE, MicMode.DIRECTIONAL.ordinal) ?: 0
        ) { MicMode.DIRECTIONAL }
        silenceFlushMs = prefs?.getInt(KEY_SILENCE_FLUSH, DEFAULT_SILENCE_FLUSH_MS) ?: DEFAULT_SILENCE_FLUSH_MS
        compactTurnThreshold =
            prefs?.getInt(KEY_COMPACT_TURNS, DEFAULT_COMPACT_TURN_THRESHOLD) ?: DEFAULT_COMPACT_TURN_THRESHOLD
        compactTokenThreshold =
            prefs?.getInt(KEY_COMPACT_TOKENS, DEFAULT_COMPACT_TOKEN_THRESHOLD) ?: DEFAULT_COMPACT_TOKEN_THRESHOLD
        compactIntervalTurns =
            prefs?.getInt(KEY_COMPACT_INTERVAL, DEFAULT_COMPACT_INTERVAL_TURNS) ?: DEFAULT_COMPACT_INTERVAL_TURNS
        speechAvailable = ctx.packageManager.hasSystemFeature(PackageManager.FEATURE_MICROPHONE)
        loadHistory()
        loadSummary()
        loadCorrections()
        loadVoiceprint()
        currentVersionName = AppUpdater.versionName(ctx)
        currentVersionCode = AppUpdater.versionCode(ctx)
        updateCameraActive()
        refreshPermissions()
    }

    fun snapshot(): VelodyUiState {
        val loc = lastLocation
        val locText = when {
            !locationGranted -> "위치 권한 필요"
            loc != null -> String.format(Locale.US, "위치 %.4f, %.4f (±%.0fm)", loc.lat, loc.lon, loc.accuracy)
            else -> "위치 확인 중"
        }
        return VelodyUiState(
            state = state,
            partial = partial,
            lastUser = lastUser,
            lastAssistant = lastAssistant,
            log = log.toList(),
            continuous = continuous,
            serverUrl = serverUrl,
            speechAvailable = speechAvailable,
            connected = connected,
            error = error,
            micGranted = micGranted,
            locationGranted = locationGranted,
            cameraGranted = cameraGranted,
            locationText = locText,
            bargeIn = bargeInActive,
            voiceprintEnabled = voiceprintEnabled,
            voiceprintProfile = voiceprintProfile != null,
            enrollmentActive = enrollmentActive,
            enrollmentStep = enrollmentStep,
            enrollmentPrompt = if (enrollmentActive) ENROLL_PROMPTS.getOrElse(
                enrollmentStep.coerceIn(
                    0,
                    ENROLL_SAMPLES - 1
                )
            ) { "" } else "",
            enrollmentRecording = enrollmentRecording,
            enrollmentError = enrollmentError,
            gazeEnabled = gazeEnabled,
            gazeLooking = gazeLooking,
            gazeConfidence = gazeConfidence,
            gazeAccelerator = gazeAccelerator,
            gazeError = gazeError,
            cameraActive = cameraActive,
            corrections = corrections.toList(),
            silenceFlushMs = silenceFlushMs,
            compactTurnThreshold = compactTurnThreshold,
            compactTokenThreshold = compactTokenThreshold,
            compactIntervalTurns = compactIntervalTurns,
            turnsSinceCompact = turnsSinceCompact,
            tokensSinceCompact = tokensSinceCompact,
            summaryText = summary?.optString("text")?.take(600) ?: "",
            languageTag = "",
            currentVersionName = currentVersionName,
            updateState = updateState,
            updateInfo = updateInfo,
            updateProgress = updateProgress,
            updateError = updateError,
            lipGateEnabled = lipGateEnabled,
            lipMotion = lipMotion,
            mouthOpen = mouthOpen,
            micMode = micMode,
        )
    }

    fun addListener(listener: (VelodyUiState) -> Unit) {
        if (!listeners.contains(listener)) listeners.add(listener)
        listener(snapshot())
    }

    fun removeListener(listener: (VelodyUiState) -> Unit) {
        listeners.remove(listener)
    }

    private fun emit() {
        val s = snapshot()
        listeners.toList().forEach { it(s) }
    }

    private fun addLog(entry: ChatEntry) {
        log.add(entry)
        while (log.size > 80) log.removeAt(0)
    }

    fun micGrantedNow(): Boolean =
        appContext?.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    fun locationGrantedNow(): Boolean {
        val ctx = appContext ?: return false
        return ctx.checkSelfPermission(Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED ||
                ctx.checkSelfPermission(Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED
    }

    fun cameraGrantedNow(): Boolean =
        appContext?.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED

    fun refreshPermissions() {
        val ctx = appContext ?: return
        micGranted = micGrantedNow()
        locationGranted = locationGrantedNow()
        cameraGranted = cameraGrantedNow()
        speechAvailable = ctx.packageManager.hasSystemFeature(PackageManager.FEATURE_MICROPHONE)
        if (locationGranted) refreshLocation()
        if (continuous && micGranted) {
            startCapture()
            if (state == VoiceState.IDLE) state = VoiceState.LISTENING
        }
        updateCameraActive()
        emit()
    }

    private fun refreshLocation() {
        val ctx = appContext ?: return
        if (!locationGrantedNow()) return
        val lm = ctx.getSystemService(Context.LOCATION_SERVICE) as? LocationManager ?: return
        try {
            var best: Location? = null
            for (provider in lm.getProviders(true)) {
                val loc = try {
                    lm.getLastKnownLocation(provider)
                } catch (_: Exception) {
                    null
                }
                if (loc != null && (best == null || loc.time > best.time)) best = loc
            }
            if (best != null) updateLocation(best)
            if (Build.VERSION.SDK_INT >= 30) {
                val provider = listOf(
                    LocationManager.NETWORK_PROVIDER,
                    LocationManager.GPS_PROVIDER,
                    LocationManager.PASSIVE_PROVIDER
                )
                    .firstOrNull { p ->
                        try {
                            lm.isProviderEnabled(p)
                        } catch (_: Exception) {
                            false
                        }
                    }
                if (provider != null) {
                    val cs = CancellationSignal()
                    lm.getCurrentLocation(
                        provider,
                        cs,
                        io
                    ) { loc -> if (loc != null) main.post { updateLocation(loc) } }
                }
            }
        } catch (_: Exception) {
        }
    }

    private fun updateLocation(loc: Location) {
        val acc = if (loc.hasAccuracy()) loc.accuracy else 0f
        lastLocation = LocationInfo(loc.latitude, loc.longitude, acc, loc.time)
        emit()
    }

    private fun loadHistory() {
        val raw = prefs?.getString(KEY_HISTORY, null) ?: return
        try {
            val arr = JSONArray(raw)
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val role = o.optString("role")
                val content = o.optString("content")
                if ((role == "user" || role == "assistant") && content.isNotBlank()) {
                    history.add(JSONObject().put("role", role).put("content", content))
                }
            }
        } catch (_: Exception) {
        }
    }

    private fun persistHistory() {
        val arr = JSONArray()
        for (h in history) arr.put(h)
        prefs?.edit()?.putString(KEY_HISTORY, arr.toString())?.apply()
    }

    private fun historyJson(): JSONArray {
        val arr = JSONArray()
        for (h in history) arr.put(h)
        return arr
    }

    private fun loadSummary() {
        val raw = prefs?.getString(KEY_SUMMARY, null) ?: return
        try {
            summary = JSONObject(raw)
        } catch (_: Exception) {
            summary = null
        }
    }

    private fun persistSummary() {
        prefs?.edit()?.putString(KEY_SUMMARY, summary?.toString() ?: "")?.apply()
    }

    private fun addExchange(userText: String, assistantText: String) {
        history.add(JSONObject().put("role", "user").put("content", userText))
        history.add(JSONObject().put("role", "assistant").put("content", assistantText))
        while (history.size > 400) history.removeAt(0)
        turnsSinceCompact += 1
        tokensSinceCompact += estimateTokens(userText) + estimateTokens(assistantText)
        persistHistory()
    }

    private fun estimateTokens(text: String): Int = max(1, text.length / 3)

    private fun loadCorrections() {
        val ctx = appContext ?: return
        val f = File(ctx.filesDir, "correction_dictionary.json")
        if (!f.exists()) return
        try {
            val arr = JSONArray(f.readText())
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: continue
                val wrong = o.optString("wrong")
                val right = o.optString("right")
                if (wrong.isNotBlank() && right.isNotBlank()) {
                    corrections.add(
                        CorrectionEntry(
                            wrong,
                            right,
                            o.optInt("count", 1),
                            o.optLong("created_at", 0),
                            o.optLong("updated_at", 0)
                        )
                    )
                }
            }
        } catch (_: Exception) {
        }
    }

    private fun persistCorrections() {
        val ctx = appContext ?: return
        val arr = JSONArray()
        for (c in corrections) {
            arr.put(
                JSONObject().put("wrong", c.wrong).put("right", c.right).put("count", c.count)
                    .put("created_at", c.createdAt).put("updated_at", c.updatedAt)
            )
        }
        File(ctx.filesDir, "correction_dictionary.json").writeText(arr.toString())
    }

    private fun correctionsJson(): JSONArray {
        val arr = JSONArray()
        for (c in corrections) arr.put(JSONObject().put("wrong", c.wrong).put("right", c.right))
        return arr
    }

    private fun loadVoiceprint() {
        val ctx = appContext ?: return
        val f = File(ctx.filesDir, "voiceprint.json")
        if (!f.exists()) return
        try {
            voiceprintProfile = JSONObject(f.readText())
        } catch (_: Exception) {
            voiceprintProfile = null
        }
    }

    private fun saveVoiceprint() {
        val ctx = appContext ?: return
        val p = voiceprintProfile ?: return
        File(ctx.filesDir, "voiceprint.json").writeText(p.toString())
    }

    fun addManualCorrection(wrong: String, right: String) {
        val w = wrong.trim()
        val r = right.trim()
        if (w.isEmpty() || r.isEmpty()) {
            error = "오인식과 정답을 모두 입력해 주세요."
            emit()
            return
        }
        learnCorrection(w, r)
    }

    fun deleteCorrection(wrong: String) {
        corrections.removeAll { it.wrong.equals(wrong, ignoreCase = true) }
        persistCorrections()
        emit()
    }

    private fun learnCorrection(wrong: String, right: String) {
        val now = System.currentTimeMillis()
        val existing = corrections.firstOrNull { it.wrong.equals(wrong, ignoreCase = true) }
        if (existing == null) {
            corrections.add(CorrectionEntry(wrong, right, 1, now, now))
        } else {
            val idx = corrections.indexOf(existing)
            corrections[idx] = existing.copy(right = right, count = existing.count + 1, updatedAt = now)
        }
        persistCorrections()
        addLog(ChatEntry(false, "교정 사전에 저장했습니다: $wrong → $right"))
        emit()
    }

    fun setVoiceprintEnabled(enabled: Boolean) {
        if (enabled && voiceprintProfile == null) {
            error = "먼저 음성 지문을 등록해 주세요."
            emit()
            return
        }
        voiceprintEnabled = enabled
        prefs?.edit()?.putBoolean(KEY_VOICEPRINT, enabled)?.apply()
        updateCameraActive()
        emit()
    }

    fun setMicMode(mode: MicMode) {
        micMode = mode
        prefs?.edit()?.putInt(KEY_MIC_MODE, mode.ordinal)?.apply()
        emit()
    }

    fun setLipGateEnabled(enabled: Boolean) {
        if (enabled && !cameraGrantedNow()) {
            error = "입 모양 확인에는 카메라 권한이 필요합니다."
            emit()
            return
        }
        lipGateEnabled = enabled
        prefs?.edit()?.putBoolean(KEY_LIP_GATE, enabled)?.apply()
        updateCameraActive()
        emit()
    }

    fun onGazeUpdate(gaze: GazeState) {
        main.post {
            gazeLooking = gaze.looking
            gazeConfidence = gaze.confidence
            gazeAccelerator = gaze.accelerator
            gazeError = gaze.error
            lipMotion = gaze.lipMotion
            mouthOpen = gaze.mouthOpen
            if (state == VoiceState.LISTENING && gaze.lipMotion) lipMotionSeen = true
            emit()
        }
    }

    private fun updateCameraActive() {
        cameraActive = continuous && lipGateEnabled
    }

    fun startEnrollment() {
        stopCapture()
        enrollmentActive = true
        enrollmentStep = 0
        enrollmentSamples.clear()
        enrollmentError = null
        updateCameraActive()
        emit()
    }

    fun cancelEnrollment() {
        enrollmentActive = false
        enrollmentRecording = false
        enrollmentSamples.clear()
        enrollmentError = null
        updateCameraActive()
        if (continuous && micGrantedNow()) startCapture()
        emit()
    }

    fun recordEnrollmentSample() {
        if (enrollmentRecording) return
        enrollmentRecording = true
        enrollmentError = null
        emit()
        enrollmentExecutor.execute {
            val audio = recordPcmWav(3500)
            if (audio == null) {
                main.post {
                    enrollmentRecording = false
                    enrollmentError = "녹음에 실패했습니다. 마이크 권한을 확인해 주세요."
                    emit()
                }
                return@execute
            }
            val sample = JSONObject()
                .put("audio_wav_b64", Base64.encodeToString(audio, Base64.NO_WRAP))
            main.post {
                enrollmentSamples.add(sample)
                enrollmentRecording = false
                enrollmentStep += 1
                if (enrollmentStep >= ENROLL_SAMPLES) submitEnrollment() else emit()
            }
        }
    }

    private fun submitEnrollment() {
        val samples = JSONArray()
        for (s in enrollmentSamples) samples.put(s)
        val payload = JSONObject().put("samples", samples)
        io.execute {
            try {
                val res = postJson("/voiceprint/enroll", payload, 60000)
                val profile = res.optJSONObject("profile")
                if (!res.optBoolean("ok") || profile == null) {
                    val err = res.optString("error")
                    main.post {
                        enrollmentError = res.optString("detail").ifBlank { "음성 지문 등록에 실패했습니다." }
                        if (err == "low_similarity") {
                            enrollmentSamples.clear()
                            enrollmentStep = 0
                        } else if (enrollmentSamples.isNotEmpty()) {
                            enrollmentSamples.removeAt(enrollmentSamples.lastIndex)
                            enrollmentStep = (enrollmentSamples.size - 1).coerceAtLeast(0)
                        }
                        emit()
                    }
                    return@execute
                }
                main.post {
                    voiceprintProfile = profile
                    saveVoiceprint()
                    voiceprintEnabled = true
                    prefs?.edit()?.putBoolean(KEY_VOICEPRINT, true)?.apply()
                    enrollmentActive = false
                    enrollmentRecording = false
                    enrollmentError = null
                    updateCameraActive()
                    addLog(ChatEntry(false, "음성 지문과 얼굴을 등록했습니다. 화자 확인을 켰습니다."))
                    if (continuous && micGrantedNow()) startCapture()
                    emit()
                }
            } catch (e: Exception) {
                main.post { enrollmentError = "등록 서버 오류: ${e.message}"; enrollmentRecording = false; emit() }
            }
        }
    }

    fun checkForUpdate() {
        if (updateState == UpdateState.CHECKING || updateState == UpdateState.DOWNLOADING || updateState == UpdateState.INSTALLING) return
        updateState = UpdateState.CHECKING
        updateError = null
        emit()
        io.execute {
            try {
                val info = AppUpdater.fetchLatest()
                main.post {
                    updateInfo = info
                    updateState = if (info != null && AppUpdater.hasUpdate(
                            info,
                            currentVersionCode
                        )
                    ) UpdateState.AVAILABLE else UpdateState.UP_TO_DATE
                    emit()
                }
            } catch (e: Exception) {
                main.post {
                    updateState = UpdateState.ERROR
                    updateError = "업데이트 확인 실패: ${e.message}"
                    emit()
                }
            }
        }
    }

    fun downloadUpdate() {
        val info = updateInfo ?: return
        if (updateState == UpdateState.DOWNLOADING) return
        val ctx = appContext ?: return
        updateState = UpdateState.DOWNLOADING
        updateProgress = 0
        updateError = null
        emit()
        io.execute {
            try {
                val file = AppUpdater.download(ctx, info) { read, total ->
                    if (total > 0) {
                        main.post {
                            updateProgress = (read * 100 / total).toInt().coerceIn(0, 100)
                            emit()
                        }
                    }
                }
                main.post {
                    updateFile = file
                    updateProgress = 100
                    updateState = UpdateState.READY
                    emit()
                }
            } catch (e: Exception) {
                main.post {
                    updateState = UpdateState.ERROR
                    updateError = "다운로드 실패: ${e.message}"
                    emit()
                }
            }
        }
    }

    fun installUpdate() {
        val file = updateFile ?: return
        val ctx = appContext ?: return
        if (!AppUpdater.install(ctx, file)) {
            updateState = UpdateState.ERROR
            updateError = "알 수 없는 앱 설치 권한이 필요합니다."
            AppUpdater.openInstallSettings(ctx)
            emit()
            return
        }
        updateState = UpdateState.INSTALLING
        emit()
    }

    fun openInstallSettings() {
        appContext?.let(AppUpdater::openInstallSettings)
    }

    fun setSilenceFlushMs(value: Int) {
        silenceFlushMs = value.coerceIn(300, 8000)
        prefs?.edit()?.putInt(KEY_SILENCE_FLUSH, silenceFlushMs)?.apply()
        emit()
    }

    fun setCompactThresholds(turns: Int, tokens: Int, interval: Int) {
        compactTurnThreshold = turns.coerceIn(1, 200)
        compactTokenThreshold = tokens.coerceIn(500, 200000)
        compactIntervalTurns = interval.coerceIn(1, 100)
        prefs?.edit()?.putInt(KEY_COMPACT_TURNS, compactTurnThreshold)
            ?.putInt(KEY_COMPACT_TOKENS, compactTokenThreshold)
            ?.putInt(KEY_COMPACT_INTERVAL, compactIntervalTurns)?.apply()
        emit()
    }

    private fun maybeCompact() {
        if (turnsSinceCompact < compactIntervalTurns) return
        if (turnsSinceCompact < compactTurnThreshold && tokensSinceCompact < compactTokenThreshold) return
        compactNow()
    }

    private fun compactNow() {
        val payload = JSONObject()
            .put("history", historyJson())
            .put("existing_summary", summary ?: JSONObject.NULL)
            .put("corrections", correctionsJson())
            .put("turn_count", turnsSinceCompact)
        lastLocation?.let { loc ->
            payload.put(
                "location",
                JSONObject().put("lat", loc.lat).put("lon", loc.lon).put("accuracy", loc.accuracy.toDouble())
            )
        }
        io.execute {
            try {
                val res = postJson("/compact", payload, 60000)
                val s = res.optJSONObject("summary")
                main.post {
                    if (res.optBoolean("ok") && s != null) {
                        summary = s
                        turnsSinceCompact = 0
                        tokensSinceCompact = 0
                        compactStatus = "컴팩트 완료"
                        persistSummary()
                    } else {
                        compactStatus = "컴팩트 실패"
                    }
                    emit()
                }
            } catch (e: Exception) {
                main.post { compactStatus = "컴팩트 실패: ${e.message}"; emit() }
            }
        }
    }

    fun setContinuous(enabled: Boolean) {
        logEvent("continuous", "enabled" to enabled)
        if (enabled && !micGrantedNow()) {
            error = "마이크 권한을 먼저 허용해 주세요."
            emit()
            return
        }
        if (enabled && lipGateEnabled && !cameraGrantedNow()) {
            error = "입 모양 확인을 위해 카메라 권한이 필요합니다."
            emit()
            return
        }
        continuous = enabled
        updateCameraActive()
        prefs?.edit()?.putBoolean(KEY_CONTINUOUS, enabled)?.apply()
        if (enabled) {
            startService()
            error = null
            startCapture()
            if (state == VoiceState.IDLE) state = VoiceState.LISTENING
        } else {
            stopCapture()
            cancelCurrentResponse()
            stopService()
            state = VoiceState.IDLE
        }
    }

    fun stopContinuousFromService() {
        continuous = false
        prefs?.edit()?.putBoolean(KEY_CONTINUOUS, false)?.apply()
        stopCapture()
        cancelCurrentResponse()
        state = VoiceState.IDLE
        emit()
    }

    fun resumeIfNeeded() {
        refreshPermissions()
        if (continuous && micGrantedNow()) {
            startCapture()
            if (state == VoiceState.IDLE) state = VoiceState.LISTENING
        }
    }

    private fun startService() {
        val ctx = appContext ?: return
        val intent = Intent(ctx, VelodyService::class.java).setAction(VelodyService.ACTION_START)
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) ctx.startForegroundService(intent) else ctx.startService(
                intent
            )
        } catch (e: Exception) {
            error = "상주 서비스를 시작하지 못했습니다: ${e.message}"
        }
    }

    private fun stopService() {
        val ctx = appContext ?: return
        try {
            ctx.stopService(Intent(ctx, VelodyService::class.java))
        } catch (_: Exception) {
        }
    }

    fun setServerUrl(url: String) {
        val cleaned = url.trim().trimEnd('/')
        if (cleaned.isEmpty()) {
            error = "서버 주소를 입력해 주세요."
            emit()
            return
        }
        serverUrl = cleaned
        prefs?.edit()?.putString(KEY_SERVER, cleaned)?.apply()
        connected = null
        error = null
        emit()
        checkHealth()
    }

    fun checkHealth() {
        val base = serverUrl.trimEnd('/')
        io.execute {
            val ok = try {
                val conn = URL("$base/health").openConnection() as HttpURLConnection
                conn.connectTimeout = 4000
                conn.readTimeout = 6000
                try {
                    if (conn.responseCode in 200..299) {
                        JSONObject(
                            conn.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }).optBoolean(
                            "ok",
                            false
                        )
                    } else false
                } finally {
                    conn.disconnect()
                }
            } catch (_: Exception) {
                false
            }
            main.post { connected = ok; emit() }
        }
    }

    fun onMicPressed() {
        logEvent("mic_toggle", "continuous" to continuous)
        if (!micGrantedNow()) {
            error = "마이크 권한이 필요합니다."
            emit()
            return
        }
        if (!continuous) {
            setContinuous(true)
        } else {
            setContinuous(false)
        }
    }

    fun runTextCommand(text: String) {
        val t = text.trim()
        if (t.isEmpty()) return
        cancelCurrentResponse()
        stopCapture()
        manualListening = false
        processUserText(t)
    }

    fun openVelo() {
        launchVelo()
    }

    private fun processUserText(text: String) {
        val t = text.trim()
        if (t.isEmpty()) return
        if (locationGranted) refreshLocation()
        lastUser = t
        partial = ""
        error = null
        addLog(ChatEntry(true, t))
        state = VoiceState.THINKING
        emit()
        sendCommand(t, "text", null, t)
        if (continuous && micGrantedNow()) startCapture()
    }

    private fun startCapture() {
        if (!continuous) return
        if (captureThread != null) return
        if (!micGrantedNow()) {
            error = "마이크 권한이 필요합니다."
            emit()
            return
        }
        val rec = createRecord(micMode.source, micMode.source == MediaRecorder.AudioSource.VOICE_COMMUNICATION)
        if (rec == null) {
            error = "마이크를 시작하지 못했습니다."
            emit()
            return
        }
        audioRecord = rec
        val gen = ++captureGeneration
        val t = Thread({ captureLoop(rec, gen) }, "velody-capture")
        captureThread = t
        t.start()
        if (state == VoiceState.IDLE) state = VoiceState.LISTENING
        emit()
    }

    private fun stopCapture() {
        captureGeneration += 1
        val rec = audioRecord
        audioRecord = null
        try {
            rec?.stop()
        } catch (_: Exception) {
        }
        try {
            rec?.release()
        } catch (_: Exception) {
        }
        captureThread?.interrupt()
        captureThread = null
        manualListening = false
        bargeInActive = false
        audioPaused = false
        if (state == VoiceState.LISTENING) state = VoiceState.IDLE
        emit()
    }

    private fun createRecord(source: Int, echoCancel: Boolean): AudioRecord? {
        val min = AudioRecord.getMinBufferSize(SAMPLE_RATE, CHANNEL, ENCODING)
        val buf = max(min * 4, 4096)
        val rec = AudioRecord(source, SAMPLE_RATE, CHANNEL, ENCODING, buf)
        if (rec.state != AudioRecord.STATE_INITIALIZED) {
            rec.release()
            return null
        }
        if (echoCancel) {
            try {
                AcousticEchoCanceler.create(rec.audioSessionId)?.enabled = true
            } catch (_: Exception) {
            }
            try {
                NoiseSuppressor.create(rec.audioSessionId)?.enabled = true
            } catch (_: Exception) {
            }
            if (micMode.directional) {
                try {
                    AutomaticGainControl.create(rec.audioSessionId)?.enabled = true
                } catch (_: Exception) {
                }
            }
        }
        rec.startRecording()
        return rec
    }

    private fun captureLoop(rec: AudioRecord, gen: Int) {
        val frame = ShortArray(320)
        val preRoll = ArrayDeque<ShortArray>()
        val utterance = ByteArrayOutputStream()
        var speaking = false
        var consecutive = 0
        var silenceMs = 0
        var noiseFloor = 0.008f
        var lastPartial = 0L
        try {
            while (gen == captureGeneration && rec.recordingState == AudioRecord.RECORDSTATE_RECORDING) {
                val n = rec.read(frame, 0, frame.size)
                if (n <= 0) {
                    Log.d(TAG, "capture read=$n; stopping")
                    break
                }
                val rms = rms(frame, n)
                if (System.currentTimeMillis() % 1000L < 25L) Log.d(
                    TAG,
                    "capture rms=${"%.4f".format(rms)} noise=${"%.4f".format(noiseFloor)} speaking=$speaking"
                )
                if (!speaking) {
                    noiseFloor = noiseFloor * 0.995f + rms * 0.005f
                    val threshold = max(0.018f, noiseFloor * 2.8f)
                    consecutive = if (rms > threshold) consecutive + 1 else 0
                    if (consecutive >= 3) {
                        speaking = true
                        silenceMs = 0
                        utterance.reset()
                        for (f in preRoll) writePcm(utterance, f, f.size)
                        writePcm(utterance, frame, n)
                        main.post { handleSpeechStarted() }
                    } else {
                        preRoll.addLast(frame.copyOf(n))
                        while (preRoll.size > 15) preRoll.removeFirst()
                    }
                } else {
                    writePcm(utterance, frame, n)
                    val threshold = max(0.014f, noiseFloor * 2.2f)
                    silenceMs = if (rms < threshold) silenceMs + 20 else 0
                    val now = System.currentTimeMillis()
                    if (now - lastPartial > 250) {
                        lastPartial = now
                        main.post {
                            if (state == VoiceState.LISTENING) {
                                partial = if (bargeInActive) "끼어들기 듣는 중…" else "듣는 중…"
                                emit()
                            }
                        }
                    }
                    if (silenceMs >= silenceFlushMs || utterance.size() > SAMPLE_RATE * 2 * 20) {
                        speaking = false
                        consecutive = 0
                        silenceMs = 0
                        val wav = toWav(utterance.toByteArray())
                        utterance.reset()
                        preRoll.clear()
                        main.post { handleUtterance(wav, bargeInActive) }
                    }
                }
            }
        } catch (_: Exception) {
        } finally {
            try {
                rec.stop()
            } catch (_: Exception) {
            }
            try {
                rec.release()
            } catch (_: Exception) {
            }
        }
    }

    private fun writePcm(out: ByteArrayOutputStream, frame: ShortArray, n: Int) {
        for (i in 0 until n) {
            val v = frame[i].toInt()
            out.write(v and 0xff)
            out.write((v shr 8) and 0xff)
        }
    }

    private fun rms(frame: ShortArray, n: Int): Float {
        if (n <= 0) return 0f
        var sum = 0.0
        for (i in 0 until n) {
            val v = frame[i] / 32768.0
            sum += v * v
        }
        return sqrt(sum / n).toFloat()
    }

    private fun toWav(pcm: ByteArray): ByteArray {
        val out = ByteArrayOutputStream()
        val dataLen = pcm.size
        val total = 36 + dataLen
        out.write("RIFF".toByteArray()); out.write(int(total)); out.write("WAVE".toByteArray())
        out.write("fmt ".toByteArray()); out.write(int(16)); out.write(short(1)); out.write(short(1))
        out.write(int(SAMPLE_RATE)); out.write(int(SAMPLE_RATE * 2)); out.write(short(2)); out.write(short(16))
        out.write("data".toByteArray()); out.write(int(dataLen)); out.write(pcm)
        return out.toByteArray()
    }

    private fun int(v: Int): ByteArray = byteArrayOf(
        (v and 0xff).toByte(),
        ((v shr 8) and 0xff).toByte(),
        ((v shr 16) and 0xff).toByte(),
        ((v shr 24) and 0xff).toByte()
    )

    private fun short(v: Int): ByteArray = byteArrayOf((v and 0xff).toByte(), ((v shr 8) and 0xff).toByte())

    private fun recordPcmWav(durationMs: Int): ByteArray? {
        val rec =
            createRecord(micMode.source, micMode.source == MediaRecorder.AudioSource.VOICE_COMMUNICATION) ?: return null
        val frame = ShortArray(320)
        val out = ByteArrayOutputStream()
        val deadline = System.currentTimeMillis() + durationMs
        try {
            while (System.currentTimeMillis() < deadline) {
                val n = rec.read(frame, 0, frame.size)
                if (n <= 0) break
                writePcm(out, frame, n)
            }
        } finally {
            try {
                rec.stop()
            } catch (_: Exception) {
            }
            try {
                rec.release()
            } catch (_: Exception) {
            }
        }
        return toWav(out.toByteArray())
    }

    private fun handleSpeechStarted() {
        lipMotionSeen = false
        logEvent(
            "speech_start",
            "state" to state.name,
            "bargeIn" to bargeInActive,
            "lipSeen" to lipMotionSeen,
            "player" to (player != null),
            "spoken" to currentSpokenText.take(80)
        )
        when (state) {
            VoiceState.SPEAKING -> {
                bargeInActive = true
                state = VoiceState.LISTENING
                partial = "끼어들기 듣는 중…"
                emit()
            }

            VoiceState.THINKING -> {
                bargeInActive = true
                state = VoiceState.LISTENING
                partial = "끼어들기 듣는 중…"
                emit()
            }

            VoiceState.IDLE -> {
                bargeInActive = false
                state = VoiceState.LISTENING
                partial = "듣는 중…"
                emit()
            }

            VoiceState.LISTENING -> {
                if (bargeInActive) partial = "끼어들기 듣는 중…"
                emit()
            }
        }
    }

    private fun handleUtterance(wav: ByteArray, wasBargeIn: Boolean) {
        partial = ""
        logEvent(
            "utterance_end",
            "bytes" to wav.size,
            "lipSeen" to lipMotionSeen,
            "state" to state.name,
            "player" to (player != null),
            "bargeIn" to wasBargeIn
        )
        if (wav.size < 8000) {
            if (wasBargeIn) {
                if (player != null) resumeAudio()
                else state =
                    if (processing) VoiceState.THINKING else if (continuous) VoiceState.LISTENING else VoiceState.IDLE
            } else {
                state = if (continuous) VoiceState.LISTENING else VoiceState.IDLE
            }
            emit()
            return
        }
        if (lipGateEnabled && !lipMotionSeen) {
            bargeInActive = false
            logEvent("lip_reject", "player" to (player != null), "bargeIn" to wasBargeIn)
            state =
                if (player != null) VoiceState.SPEAKING else if (continuous) VoiceState.LISTENING else VoiceState.IDLE
            emit()
            return
        }
        lipMotionSeen = false
        state = VoiceState.THINKING
        partial = if (voiceprintEnabled) "화자 확인 중…" else "음성 인식 중…"
        emit()
        if (voiceprintEnabled) verifyThenStt(wav, wasBargeIn) else sttAndProcess(wav, null, wasBargeIn)
    }

    private fun verifyThenStt(wav: ByteArray, wasBargeIn: Boolean) {
        val profile = voiceprintProfile
        if (profile == null) {
            rejectVoice("profile_missing", wasBargeIn)
            return
        }
        val audioB64 = Base64.encodeToString(wav, Base64.NO_WRAP)
        io.execute {
            try {
                val verify = postJson(
                    "/voiceprint/verify",
                    JSONObject()
                        .put("profile", profile)
                        .put("audio_wav_b64", audioB64),
                    30000,
                )
                logEvent(
                    "voice_verify",
                    "accepted" to verify.optBoolean("accepted"),
                    "reason" to verify.optString("reason"),
                    "score" to verify.optDouble("voice_score"),
                    "threshold" to verify.optDouble("voice_threshold")
                )
                if (!verify.optBoolean("accepted")) {
                    main.post { rejectVoice(verify.optString("reason", "rejected"), wasBargeIn) }
                    return@execute
                }
                val stt = postJson(
                    "/stt",
                    JSONObject().put("audio_wav_b64", audioB64).put("require_gate", true)
                        .put("gate_token", verify.optString("gate_token")),
                    30000,
                )
                main.post { onSttResult(stt, wasBargeIn) }
            } catch (e: Exception) {
                main.post { rejectVoice("service_error: ${e.message}", wasBargeIn) }
            }
        }
    }

    private fun sttAndProcess(wav: ByteArray, @Suppress("UNUSED_PARAMETER") unused: Nothing?, wasBargeIn: Boolean) {
        val audioB64 = Base64.encodeToString(wav, Base64.NO_WRAP)
        io.execute {
            try {
                val stt =
                    postJson("/stt", JSONObject().put("audio_wav_b64", audioB64).put("require_gate", false), 30000)
                main.post { onSttResult(stt, wasBargeIn) }
            } catch (e: Exception) {
                main.post {
                    bargeInActive = false
                    if (wasBargeIn) {
                        if (player != null) resumeAudio()
                        else state =
                            if (processing) VoiceState.THINKING else if (continuous) VoiceState.LISTENING else VoiceState.IDLE
                    } else {
                        stopAudio()
                        state = if (continuous) VoiceState.LISTENING else VoiceState.IDLE
                    }
                    error = "음성 인식 오류: ${e.message}"
                    emit()
                }
            }
        }
    }

    private fun onSttResult(stt: JSONObject, wasBargeIn: Boolean) {
        val text = stt.optString("text").trim()
        logEvent("stt_result", "text" to text.take(120), "echo" to isEcho(text), "wasBargeIn" to wasBargeIn)
        if (!stt.optBoolean("ok") || text.isEmpty()) {
            rejectVoice(stt.optString("error", "empty"), wasBargeIn)
            return
        }
        if (isEcho(text)) {
            bargeInActive = false
            if (wasBargeIn) {
                if (player != null) {
                    resumeAudio()
                } else {
                    state = if (processing) VoiceState.THINKING else VoiceState.IDLE
                    emit()
                }
            } else {
                stopAudio()
                state = VoiceState.IDLE
                emit()
            }
            return
        }
        if (wasBargeIn) {
            stopAudio()
            cancelCurrentResponse()
            interruptAgent()
        }
        bargeInActive = false
        processVoiceText(text, stt)
    }

    private fun rejectVoice(reason: String, wasBargeIn: Boolean) {
        Log.d(TAG, "voice rejected: $reason")
        bargeInActive = false
        if (wasBargeIn) {
            if (player != null) {
                resumeAudio()
            } else {
                state =
                    if (processing) VoiceState.THINKING else if (continuous) VoiceState.LISTENING else VoiceState.IDLE
            }
        } else {
            stopAudio()
            state = if (continuous) VoiceState.LISTENING else VoiceState.IDLE
        }
        error = null
        emit()
    }

    private fun processVoiceText(text: String, stt: JSONObject) {
        val t = text.trim()
        if (t.isEmpty()) return
        if (locationGranted) refreshLocation()
        lastUser = t
        partial = ""
        error = null
        addLog(ChatEntry(true, t))
        state = VoiceState.THINKING
        emit()
        sendCommand(t, "voice", stt, t)
        if (continuous && micGrantedNow()) startCapture()
    }

    private fun sendCommand(text: String, source: String, stt: JSONObject?, rawText: String) {
        logEvent("command", "source" to source, "text" to text.take(120))
        val base = serverUrl.trimEnd('/')
        val reqId = UUID.randomUUID().toString()
        currentRequestId = reqId
        processing = true
        error = null
        val historySnapshot = historyJson()
        val loc = lastLocation
        val quick = isQuickCommand(text)
        val ackPath = if (quick) "/audio/ack.wav" else "/audio/investigate.wav"
        currentSpokenText = if (quick) "네, 확인할게요." else "조사해보겠습니다."
        enqueueAudio(base + ackPath, "ack-$reqId", isFinal = false, text = currentSpokenText)
        val waitRunnable = Runnable {
            if (processing && currentRequestId == reqId) {
                currentSpokenText = (currentSpokenText + " 잠시만요, 확인하고 있습니다.").trim()
                enqueueAudio(base + "/audio/wait.wav", "wait-$reqId", isFinal = false, text = currentSpokenText)
            }
        }
        pendingWaiting?.let { main.removeCallbacks(it) }
        pendingWaiting = waitRunnable
        main.postDelayed(waitRunnable, 3000L)
        io.execute {
            try {
                val payload = JSONObject()
                    .put("source", source)
                    .put("text", text)
                    .put("history", historySnapshot)
                    .put("corrections", correctionsJson())
                summary?.let { payload.put("summary", it) }
                if (stt != null) {
                    payload.put(
                        "segments",
                        JSONArray().put(
                            JSONObject()
                                .put("text", stt.optString("text"))
                                .put("language", stt.optString("language"))
                                .put("language_tag", stt.optString("language_tag"))
                                .put("language_probability", stt.optDouble("language_probability")),
                        ),
                    )
                }
                loc?.let { l ->
                    payload.put(
                        "location",
                        JSONObject().put("lat", l.lat).put("lon", l.lon).put("accuracy", l.accuracy.toDouble())
                            .put("time", l.timeMs),
                    )
                }
                val json = postJson("/command", payload, 180000)
                main.post { handleResponse(reqId, text, json) }
            } catch (e: Exception) {
                main.post {
                    if (currentRequestId != reqId) return@post
                    processing = false
                    pendingWaiting?.let { main.removeCallbacks(it) }
                    pendingWaiting = null
                    state = VoiceState.IDLE
                    error = "백엔드 연결 실패: ${e.message ?: e.javaClass.simpleName}"
                    emit()
                    if (continuous) startCapture()
                }
            }
        }
    }

    private fun handleResponse(reqId: String, fallbackUserText: String, json: JSONObject) {
        if (currentRequestId != reqId) return
        processing = false
        pendingWaiting?.let { main.removeCallbacks(it) }
        pendingWaiting = null
        if (json.optBoolean("cancelled")) {
            bargeInActive = false
            state = VoiceState.IDLE
            lastAssistant = json.optString("speech")
            addLog(ChatEntry(false, json.optString("speech"), json.optString("detail")))
            emit()
            if (continuous) startCapture()
            return
        }
        val speech = json.optString("speech").trim().ifEmpty { "처리했습니다." }
        val detail = json.optString("detail").trim()
        val audioUrl = json.optString("audio_url").trim()
        val transcript = json.optJSONObject("transcript")
        val refined = transcript?.optString("refined_text")?.takeIf { it.isNotBlank() } ?: fallbackUserText
        val correction = json.optJSONObject("correction")
        if (correction != null) {
            learnCorrection(correction.optString("wrong"), correction.optString("right"))
        }
        lastAssistant = speech
        val auditDetail = buildString {
            if (detail.isNotBlank()) append(detail)
            if (transcript != null) {
                if (isNotBlank()) append("\n")
                append("원문: ").append(transcript.optString("raw_text"))
                append("\n정제: ").append(transcript.optString("refined_text"))
                if (transcript.optJSONObject("refinement")?.optJSONArray("missing_tokens")?.length() ?: 0 > 0) {
                    append("\n누락 토큰: ").append(
                        transcript.optJSONObject("refinement")?.optJSONArray("missing_tokens").toString()
                    )
                }
            }
        }
        addLog(ChatEntry(false, speech, auditDetail))
        addExchange(refined, speech)
        appendAudit(refined, speech, transcript, correction)
        state = VoiceState.SPEAKING
        speakingFinal = true
        error = null
        emit()
        val actions = json.optJSONArray("actions")
        var openVelo = false
        if (actions != null) {
            for (i in 0 until actions.length()) if (actions.optString(i) == "open_velo") openVelo = true
        }
        if (audioUrl.isNotEmpty()) {
            currentSpokenText = speech
            val fullUrl = if (audioUrl.startsWith("http")) audioUrl else serverUrl.trimEnd('/') + audioUrl
            enqueueAudio(fullUrl, "final-$reqId", isFinal = true, text = speech) { finishResponse(reqId, openVelo) }
        } else {
            error = "음성 합성 결과가 없습니다."
            main.postDelayed({ finishResponse(reqId, openVelo) }, 300)
        }
        maybeCompact()
    }

    private fun appendAudit(
        userText: String,
        assistantText: String,
        transcript: JSONObject?,
        correction: JSONObject?
    ) {
        val ctx = appContext ?: return
        val obj = JSONObject()
            .put("ts", System.currentTimeMillis())
            .put("raw_text", transcript?.optString("raw_text") ?: userText)
            .put("refined_text", transcript?.optString("refined_text") ?: userText)
            .put("assistant", assistantText)
        if (transcript?.optJSONObject("refinement") != null) obj.put(
            "refinement",
            transcript.optJSONObject("refinement")
        )
        if (correction != null) obj.put("correction", correction)
        io.execute {
            try {
                File(ctx.filesDir, "transcript_audit.jsonl").appendText(obj.toString() + "\n")
            } catch (_: Exception) {
            }
        }
    }

    private fun finishResponse(reqId: String, openVelo: Boolean) {
        if (currentRequestId != reqId) return
        speakingFinal = false
        bargeInActive = false
        if (openVelo) launchVelo()
        if (continuous && micGrantedNow()) {
            state = VoiceState.LISTENING
            startCapture()
        } else {
            state = VoiceState.IDLE
            if (!manualListening) stopCapture()
        }
        emit()
    }

    private fun postJson(path: String, payload: JSONObject, timeoutMs: Int): JSONObject {
        val conn = (URL(serverUrl.trimEnd('/') + path).openConnection() as HttpURLConnection).apply {
            requestMethod = "POST"
            connectTimeout = 5000
            readTimeout = timeoutMs
            doOutput = true
            setRequestProperty("Content-Type", "application/json; charset=utf-8")
        }
        try {
            conn.outputStream.use { it.write(payload.toString().toByteArray(Charsets.UTF_8)) }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val body = stream?.bufferedReader(Charsets.UTF_8)?.use { it.readText() } ?: ""
            if (code !in 200..299) throw RuntimeException("HTTP $code ${body.take(200)}")
            return JSONObject(body)
        } finally {
            conn.disconnect()
        }
    }

    private fun interruptAgent() {
        io.execute {
            try {
                postJson("/interrupt", JSONObject(), 5000)
            } catch (_: Exception) {
            }
        }
    }

    private fun enqueueAudio(
        url: String,
        id: String,
        isFinal: Boolean = false,
        text: String = "",
        onDone: (() -> Unit)? = null,
    ) {
        if (url.isBlank()) {
            onDone?.invoke(); return
        }
        audioQueue.addLast(AudioItem(url, id, isFinal, onDone, text))
        logEvent("audio_enqueue", "id" to id, "text" to text.take(80))
        if (player == null) playNextAudio()
    }

    private fun playNextAudio() {
        if (player != null) return
        val item = audioQueue.removeFirstOrNull() ?: return
        val mp = MediaPlayer()
        player = mp
        currentAudio = item
        logEvent("audio_start", "id" to item.id, "text" to item.text.take(80))
        if (item.text.isNotBlank()) currentSpokenText = item.text
        try {
            mp.setAudioAttributes(
                AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ASSISTANT)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build(),
            )
            mp.setDataSource(item.url)
            mp.setOnPreparedListener { if (player === mp) mp.start() }
            mp.setOnCompletionListener { finishAudio(item, mp) }
            mp.setOnErrorListener { _, _, _ -> finishAudio(item, mp); true }
            mp.prepareAsync()
        } catch (_: Exception) {
            finishAudio(item, mp)
        }
    }

    private fun finishAudio(item: AudioItem, mp: MediaPlayer) {
        if (currentAudio?.id != item.id) return
        currentAudio = null
        if (player === mp) player = null
        try {
            mp.reset(); mp.release()
        } catch (_: Exception) {
        }
        if (item.isFinal) item.onDone?.invoke()
        playNextAudio()
    }

    private fun pauseAudio() {
        if (audioPaused) return
        audioPaused = true
        try {
            player?.pause()
        } catch (_: Exception) {
        }
    }

    private fun resumeAudio() {
        audioPaused = false
        try {
            if (player != null) {
                player?.start()
                state = VoiceState.SPEAKING
                emit()
            }
        } catch (_: Exception) {
        }
    }

    private fun stopAudio() {
        logEvent("audio_stop", "player" to (player != null))
        pendingWaiting?.let { main.removeCallbacks(it) }
        pendingWaiting = null
        audioQueue.clear()
        currentAudio = null
        audioPaused = false
        val mp = player
        player = null
        if (mp != null) {
            try {
                mp.reset(); mp.release()
            } catch (_: Exception) {
            }
        }
        currentSpokenText = ""
    }

    private fun cancelCurrentResponse() {
        currentRequestId = null
        processing = false
        speakingFinal = false
        pendingWaiting?.let { main.removeCallbacks(it) }
        pendingWaiting = null
        stopAudio()
        bargeInActive = false
    }

    private fun logEvent(event: String, vararg kv: Pair<String, Any?>) {
        val ctx = appContext ?: return
        val obj = JSONObject().put("ts", System.currentTimeMillis()).put("event", event)
        for ((k, v) in kv) obj.put(k, v ?: JSONObject.NULL)
        val line = obj.toString()
        Log.i("VelodyEvent", line)
        io.execute {
            try {
                val file = File(ctx.filesDir, "velody_events.jsonl")
                if (file.length() > 2_000_000L) {
                    File(ctx.filesDir, "velody_events.1.jsonl").delete()
                    file.renameTo(File(ctx.filesDir, "velody_events.1.jsonl"))
                }
                file.appendText(line + "\n")
            } catch (_: Exception) {
            }
        }
    }

    private fun isQuickCommand(text: String): Boolean {
        val deep =
            listOf(
                "왜",
                "어떻게",
                "자세히",
                "전체",
                "맥락",
                "설명",
                "분석",
                "조사",
                "찾아",
                "검색",
                "알아봐",
                "가르쳐",
                "추천",
                "비교",
                "판단",
                "원인"
            )
        if (deep.any { text.contains(it) }) return false
        val quick = listOf(
            "세션 목록",
            "결정",
            "멀쩡",
            "걱정",
            "브리핑",
            "최신",
            "어디까지",
            "진행 상황",
            "진행상황",
            "뭐하고",
            "뭐 하고",
            "상황",
            "작업중",
            "작업 중",
            "요약",
            "정리",
            "벨로",
            "밸로",
            "velo"
        )
        return quick.any { text.contains(it) }
    }

    private fun normalizeSpeech(s: String): String = s.lowercase().replace(Regex("[^0-9a-z가-힣]"), "")

    private fun isEcho(text: String): Boolean {
        val spoken = normalizeSpeech(currentSpokenText)
        val cand = normalizeSpeech(text)
        if (spoken.isEmpty() || cand.length < 2) return false
        if (spoken.contains(cand) || cand.contains(spoken)) return true
        val a = cand.windowed(2).toSet()
        val b = spoken.windowed(2).toSet()
        if (a.isEmpty()) return false
        return a.count { it in b }.toFloat() / a.size >= 0.5f
    }

    private fun launchVelo() {
        val ctx = appContext ?: return
        val pm = ctx.packageManager
        val intent = pm.getLaunchIntentForPackage("io.github.yhzion.velo")
            ?: pm.getLaunchIntentForPackage("io.github.yhzion.velo.dev")
        if (intent == null) {
            error = "Velo 앱을 찾을 수 없습니다."
            emit()
            return
        }
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        try {
            ctx.startActivity(intent)
        } catch (e: Exception) {
            error = "Velo 실행 실패: ${e.message}"; emit()
        }
    }
}
