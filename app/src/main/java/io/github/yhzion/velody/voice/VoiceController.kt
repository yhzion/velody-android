package io.github.yhzion.velody.voice

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationManager
import android.os.Build
import android.os.SystemClock
import android.util.Log
import androidx.core.content.ContextCompat
import io.github.yhzion.velody.AppUpdater
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import io.github.yhzion.velody.ui.removeCardInstance
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/** Process-wide guard so the voice and settings updaters never write the same temp file. */
object UpdateLock {
    private val active = AtomicBoolean(false)

    fun tryAcquire(): Boolean = active.compareAndSet(false, true)

    fun release() {
        active.set(false)
    }
}

/** Native full-duplex voice controller: owns socket, audio, interaction machine and music. */
class VoiceController(context: Context) : VoiceControllerApi {
    private val appContext = context.applicationContext
    private val prefs = appContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    private var settings: Settings = loadSettings()
    private val machine = InteractionMachine()
    private val audio = DuplexAudio(appContext)
    private lateinit var socket: VoiceSocket
    private lateinit var musicPlayer: MusicPlayer

    private val _ui = MutableStateFlow(UiState(settings = settings))
    override val ui: StateFlow<UiState> = _ui

    private val cardTimers = ConcurrentHashMap<String, Job>()
    private val textClearLock = Any()
    private var textClearJob: Job? = null
    private val lastLevelUiAt = AtomicLong(0L)
    private var lastKnownLocation: Location? = null

    @Volatile
    private var serviceRunning = false
    @Volatile
    private var serviceMic = false

    /** The person stopped Velody from its notification: the service stays off until they use the orb again. */
    @Volatile
    private var stoppedByUser = false

    init {
        _ui.value = UiState(
            settings = settings,
            mode = machine.mode,
            connection = Connection.OFFLINE,
            needsPermission = !hasMicPermission(),
        )

        socket = VoiceSocket(
            onEvent = { event -> handleServerEvent(event) },
            onAudio = { bytes -> audio.enqueuePlayback(bytes) },
            onOpen = { handleConnected() },
            onConnection = { connection ->
                _ui.update { it.copy(connection = connection) }
                if (connection != Connection.ONLINE) applyMachine(machine.onEvent(InteractionMachine.Event.Disconnected))
            },
            onFailure = { message ->
                if (message != null && message.isNotBlank()) {
                    _ui.update { it.copy(error = "음성 서버 연결 오류: $message") }
                }
            },
        )

        musicPlayer = MusicPlayer(
            context = appContext,
            baseUrl = { VoiceEndpoint.httpBase(settings.serverHost.ifBlank { DEFAULT_HOST }) ?: "" },
            sendMessage = { json -> socket.sendText(json) },
            voiceLevel = { audio.voiceLevel },
            onState = { musicState -> _ui.update { it.copy(music = musicState) } },
        )

        audio.listener = object : DuplexAudio.Listener {
            override fun onCapture(samples: ShortArray) {
                if (!socket.isOnline) return
                socket.sendBinary(AudioMath.shortBytes(samples))
            }

            override fun onLevels(
                micLevel: Float,
                micWave: FloatArray,
                voiceLevel: Float,
                voiceWave: FloatArray,
            ) {
                val now = SystemClock.elapsedRealtime()
                val reset = micLevel == 0f && voiceLevel == 0f
                val previous = lastLevelUiAt.get()
                if (!reset && now - previous < LEVEL_UI_INTERVAL_MS) return
                if (!reset && !lastLevelUiAt.compareAndSet(previous, now)) return
                lastLevelUiAt.set(now)
                musicPlayer.onVoiceLevel(voiceLevel)
                _ui.update {
                    it.copy(
                        micLevel = micLevel,
                        micWave = micWave,
                        voiceLevel = voiceLevel,
                        voiceWave = voiceWave,
                    )
                }
            }
        }

        applyCapture(machine.capturePolicy())
        socket.connect(settings.serverHost.ifBlank { DEFAULT_HOST }, settings.token)
        startLocationLoop()
    }

    override fun onOrbTap() {
        stoppedByUser = false
        applyMachine(machine.onEvent(InteractionMachine.Event.OrbTap))
    }

    override fun onOrbLongPress() {
        stoppedByUser = false
        applyMachine(machine.onEvent(InteractionMachine.Event.OrbLongPress))
    }

    override fun onCardAction(cardId: String, actionId: String) {
        socket.sendText(WireCodec.cardAction(cardId, actionId, null))
    }

    override fun dismissCard(cardId: String) {
        cardTimers.remove(cardId)?.cancel()
        _ui.update { state -> state.copy(cards = state.cards.filterNot { it.id == cardId }) }
    }

    override fun music(action: String) {
        if (action !in MUSIC_ACTIONS) return
        socket.sendText(WireCodec.music(action))
        when (action) {
            "pause" -> musicPlayer.pause()
            "resume" -> musicPlayer.resume()
            "next" -> musicPlayer.next()
            "stop" -> musicPlayer.stop()
        }
    }

    override fun updateSettings(settings: Settings) {
        if (settings.serverHost.isNotBlank() &&
            VoiceEndpoint.buildUrl(settings.serverHost, settings.token) == null
        ) {
            _ui.update { it.copy(error = INVALID_ADDRESS_MESSAGE) }
            return
        }
        val old = this.settings
        this.settings = settings
        prefs.edit()
            .putString(KEY_HOST, settings.serverHost)
            .putString(KEY_TOKEN, settings.token)
            .putBoolean(KEY_KEEP_SCREEN, settings.keepScreenOn)
            .putBoolean(KEY_SHOW_CLOCK, settings.showClock)
            .apply()
        _ui.update { it.copy(settings = settings, error = null) }
        if (settings.serverHost != old.serverHost || settings.token != old.token) {
            socket.connect(settings.serverHost.ifBlank { DEFAULT_HOST }, settings.token)
        }
    }

    override fun onPermissionsChanged() {
        val granted = hasMicPermission()
        _ui.update { it.copy(needsPermission = !granted) }
        applyCapture(machine.capturePolicy())
        if (hasLocationPermission()) requestLocationAndSend()
    }

    /** Called by the foreground service stop action: stop listening and return to idle. */
    fun stopFromService() {
        stoppedByUser = true
        if (machine.mode != Mode.IDLE) {
            socket.sendText(WireCodec.setMode(Mode.IDLE, "service_stop"))
            applyMachine(machine.onEvent(InteractionMachine.Event.ServerMode(Mode.IDLE, "service_stop")))
        }
        audio.setCaptureMode(CaptureMode.OFF)
        audio.setPlaybackActive(false)
        syncService(shouldRun = false, mic = false)
    }

    private fun applyMachine(transition: InteractionMachine.Transition) {
        _ui.update { it.copy(mode = transition.mode) }
        audio.setPlaybackActive(machine.connected && transition.mode != Mode.IDLE)
        if (transition.sendSetMode) {
            socket.sendText(WireCodec.setMode(transition.mode, transition.reason))
        }
        applyCapture(transition.capture)
    }

    private fun applyCapture(policy: CaptureMode) {
        val granted = hasMicPermission()
        val needed = !granted
        _ui.update { if (it.needsPermission == needed) it else it.copy(needsPermission = needed) }
        if (!granted) {
            audio.setCaptureMode(CaptureMode.OFF)
            syncService(shouldRun = !stoppedByUser, mic = false)
            return
        }
        audio.setCaptureMode(policy)
        val mic = policy == CaptureMode.FULL
        syncService(shouldRun = mic || !stoppedByUser, mic = mic)
    }

    @Synchronized
    private fun syncService(shouldRun: Boolean, mic: Boolean) {
        if (!shouldRun) {
            if (!serviceRunning) return
            serviceRunning = false
            serviceMic = false
            try {
                appContext.stopService(Intent(appContext, io.github.yhzion.velody.VelodyService::class.java))
            } catch (e: Exception) {
                Log.w(TAG, "foreground service stop failed", e)
            }
            return
        }
        val targetMic = mic
        if (serviceRunning && serviceMic == targetMic) return
        val wasRunning = serviceRunning
        val previousMic = serviceMic
        serviceRunning = true
        serviceMic = targetMic
        try {
            val intent = Intent(appContext, io.github.yhzion.velody.VelodyService::class.java)
                .setAction(io.github.yhzion.velody.VelodyService.ACTION_START)
                .putExtra(io.github.yhzion.velody.VelodyService.EXTRA_MIC, targetMic)
            if (wasRunning) appContext.startService(intent)
            else ContextCompat.startForegroundService(appContext, intent)
        } catch (e: Exception) {
            Log.w(TAG, "foreground service update failed", e)
            serviceRunning = wasRunning
            serviceMic = if (wasRunning) previousMic else false
        }
    }

    private fun handleConnected() {
        _ui.update { it.copy(connection = Connection.ONLINE, error = null) }
        applyMachine(machine.onEvent(InteractionMachine.Event.Connected))

        val loc = lastKnownLocation ?: lastKnownLocationNow()
        val payload = loc?.let { LocationPayload(it.latitude, it.longitude, it.accuracy.toDouble()) }
        socket.sendText(
            WireCodec.hello(
                device = "${Build.MANUFACTURER} ${Build.MODEL}".trim(),
                appVersion = AppUpdater.versionName(appContext).ifEmpty { "unknown" },
                mode = machine.mode,
                location = payload,
            ),
        )
        if (hasLocationPermission()) requestLocationAndSend()
    }

    private fun handleServerEvent(event: ServerEvent) {
        when (event) {
            is ServerEvent.Welcome -> _ui.update { it.copy(error = null) }

            is ServerEvent.ModeChanged ->
                applyMachine(machine.onEvent(InteractionMachine.Event.ServerMode(event.mode, event.reason)))

            is ServerEvent.StateChanged -> {
                val previous = _ui.value.state
                _ui.update { it.copy(state = event.state) }
                if (event.state == VoiceState.SPEAKING) {
                    cancelTextClear()
                } else if (previous == VoiceState.SPEAKING) {
                    scheduleTextClear()
                }
            }

            is ServerEvent.AssistantText -> appendAssistantText(event.delta)

            is ServerEvent.UserText -> _ui.update {
                it.copy(
                    userText = event.text,
                    userTextSeq = if (event.text.isNotEmpty()) it.userTextSeq + 1 else it.userTextSeq,
                )
            }

            is ServerEvent.CardReceived -> addCard(event.card)

            is ServerEvent.CardPatched -> patchCard(event.patch)

            is ServerEvent.SceneChanged -> _ui.update { it.copy(scene = event.scene) }

            is ServerEvent.Music -> musicPlayer.onServerMusic(event.action, event.track, event.tracks)

            is ServerEvent.Error -> _ui.update {
                it.copy(error = event.message.ifBlank { "오류 (${event.code})" })
            }

            is ServerEvent.Pong -> Unit

            is ServerEvent.AppUpdate -> installUpdate()
        }
    }

    /** Voice-approved self update: fetch the release manifest, verify the APK, open the installer. */
    private fun installUpdate() {
        scope.launch(Dispatchers.IO) {
            fun show(text: String, progress: Double?) = addCard(
                Card(
                    id = UPDATE_CARD_ID,
                    kind = "briefing",
                    title = "벨로디 업데이트",
                    blocks = listOfNotNull(
                        progress?.let { Block.Progress(it, text) },
                        if (progress == null) Block.Text(text) else null,
                    ),
                    ttlSeconds = if (progress == null) 8 else null,
                ),
            )
            if (!UpdateLock.tryAcquire()) {
                show("업데이트가 이미 진행 중이에요", null)
                return@launch
            }
            try {
                show("새 버전을 확인하고 있어요", 0.05)
                val info = AppUpdater.fetchLatest()
                if (info == null || !AppUpdater.hasUpdate(info, AppUpdater.versionCode(appContext))) {
                    show("이미 최신 버전이에요", null)
                    return@launch
                }
                var lastShown = 0L
                val file = AppUpdater.download(appContext, info) { read, total ->
                    if (total > 0 && read - lastShown > total / 20) {
                        lastShown = read
                        show("v${info.versionName} 받는 중", 0.1 + 0.85 * read / total)
                    }
                }
                if (!AppUpdater.canInstall(appContext)) {
                    show("설치 권한을 켜 주시면 바로 설치할게요", null)
                    AppUpdater.openInstallSettings(appContext)
                    return@launch
                }
                show("v${info.versionName} 설치 화면을 열었어요", 1.0)
                AppUpdater.install(appContext, file)
            } catch (e: Exception) {
                Log.w(TAG, "update failed", e)
                show("업데이트하지 못했어요: ${e.message ?: e.javaClass.simpleName}", null)
            } finally {
                UpdateLock.release()
            }
        }
    }

    private fun appendAssistantText(delta: String) {
        if (delta.isEmpty()) return
        _ui.update { state ->
            val combined = state.assistantText + delta
            state.copy(assistantText = if (combined.length > MAX_ASSISTANT_TEXT) combined.takeLast(MAX_ASSISTANT_TEXT) else combined)
        }
        if (_ui.value.state == VoiceState.SPEAKING) cancelTextClear() else scheduleTextClear()
    }

    private fun cancelTextClear() {
        synchronized(textClearLock) {
            textClearJob?.cancel()
            textClearJob = null
        }
    }

    private fun scheduleTextClear() {
        synchronized(textClearLock) {
            textClearJob?.cancel()
            textClearJob = scope.launch {
                delay(ASSISTANT_TEXT_TTL_MS)
                _ui.update { it.copy(assistantText = "") }
            }
        }
    }

    private fun addCard(card: Card) {
        cardTimers.remove(card.id)?.cancel()
        var evicted: List<String> = emptyList()
        _ui.update { state ->
            val remaining = state.cards.filterNot { it.id == card.id }
            val next = (listOf(card) + remaining).take(MAX_CARDS)
            val keptIds = next.map { it.id }.toSet()
            evicted = state.cards.map { it.id }.filter { it !in keptIds }
            state.copy(cards = next)
        }
        for (id in evicted) cardTimers.remove(id)?.cancel()
        scheduleCardTtl(card)
    }

    private fun patchCard(patch: CardPatch) {
        var removed = false
        _ui.update { state ->
            val next = CardPatcher.apply(state.cards, patch)
            removed = next.none { it.id == patch.id }
            state.copy(cards = next)
        }
        if (removed) cardTimers.remove(patch.id)?.cancel()
    }

    private fun scheduleCardTtl(card: Card) {
        val ttlSeconds = card.ttlSeconds ?: return
        if (ttlSeconds <= 0) return
        cardTimers.remove(card.id)?.cancel()
        val job = scope.launch {
            delay(ttlSeconds * 1000L)
            _ui.update { state -> state.copy(cards = removeCardInstance(state.cards, card)) }
            cardTimers.remove(card.id)
        }
        cardTimers[card.id] = job
    }

    // ---- Location ----

    private fun startLocationLoop() {
        scope.launch {
            while (isActive) {
                delay(LOCATION_INTERVAL_MS)
                requestLocationAndSend()
            }
        }
    }

    private fun hasLocationPermission(): Boolean {
        val fine = ContextCompat.checkSelfPermission(appContext, Manifest.permission.ACCESS_FINE_LOCATION)
        val coarse = ContextCompat.checkSelfPermission(appContext, Manifest.permission.ACCESS_COARSE_LOCATION)
        return fine == PackageManager.PERMISSION_GRANTED || coarse == PackageManager.PERMISSION_GRANTED
    }

    private fun locationManager(): LocationManager? =
        appContext.getSystemService(Context.LOCATION_SERVICE) as? LocationManager

    @SuppressLint("MissingPermission")
    private fun lastKnownLocationNow(): Location? {
        if (!hasLocationPermission()) return null
        val lm = locationManager() ?: return null
        var best: Location? = null
        for (provider in listOf(
            LocationManager.GPS_PROVIDER,
            LocationManager.NETWORK_PROVIDER,
            LocationManager.PASSIVE_PROVIDER
        )) {
            try {
                val loc = lm.getLastKnownLocation(provider) ?: continue
                if (best == null || loc.time > best.time) best = loc
            } catch (_: SecurityException) {
            } catch (_: Exception) {
            }
        }
        return best
    }

    @SuppressLint("MissingPermission")
    private fun requestLocationAndSend() {
        if (!hasLocationPermission()) return
        val lm = locationManager() ?: return
        if (!socket.isOnline) return
        val known = lastKnownLocationNow()
        if (known != null) {
            lastKnownLocation = known
            sendLocation(known)
        }
        val provider = when {
            lm.isProviderEnabled(LocationManager.GPS_PROVIDER) -> LocationManager.GPS_PROVIDER
            lm.isProviderEnabled(LocationManager.NETWORK_PROVIDER) -> LocationManager.NETWORK_PROVIDER
            else -> null
        } ?: return
        try {
            lm.getCurrentLocation(provider, null, appContext.mainExecutor) { fresh ->
                if (fresh != null) {
                    lastKnownLocation = fresh
                    sendLocation(fresh)
                }
            }
        } catch (_: SecurityException) {
        } catch (e: Exception) {
            Log.w(TAG, "getCurrentLocation failed", e)
        }
    }

    private fun sendLocation(location: Location) {
        if (!socket.isOnline) return
        socket.sendText(WireCodec.location(location.latitude, location.longitude, location.accuracy.toDouble()))
    }

    // ---- Settings / permissions ----

    private fun hasMicPermission(): Boolean =
        ContextCompat.checkSelfPermission(
            appContext,
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED

    private fun loadSettings(): Settings = Settings(
        serverHost = prefs.getString(KEY_HOST, DEFAULT_HOST) ?: DEFAULT_HOST,
        token = prefs.getString(KEY_TOKEN, "") ?: "",
        keepScreenOn = prefs.getBoolean(KEY_KEEP_SCREEN, true),
        showClock = prefs.getBoolean(KEY_SHOW_CLOCK, true),
    )

    companion object {
        const val DEFAULT_HOST = "100.97.34.29"
        const val PREFS = "velody_v1"
        private const val TAG = "VoiceController"
        private const val KEY_HOST = "server_host"
        private const val KEY_TOKEN = "token"
        private const val KEY_KEEP_SCREEN = "keep_screen_on"
        private const val KEY_SHOW_CLOCK = "show_clock"
        private const val MAX_CARDS = 4
        private const val UPDATE_CARD_ID = "app-update"
        private const val MAX_ASSISTANT_TEXT = 120
        private const val ASSISTANT_TEXT_TTL_MS = 6_000L
        private const val LOCATION_INTERVAL_MS = 10 * 60_000L
        private const val LEVEL_UI_INTERVAL_MS = 40L
        private val MUSIC_ACTIONS = setOf("pause", "resume", "next", "stop")
    }
}
