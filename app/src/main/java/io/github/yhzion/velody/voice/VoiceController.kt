package io.github.yhzion.velody.voice

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.CancellationSignal
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import androidx.core.content.ContextCompat
import io.github.yhzion.velody.AppUpdater
import io.github.yhzion.velody.VelodyService
import io.github.yhzion.velody.tasks.OfflinePhonePrompt
import io.github.yhzion.velody.tasks.PhoneOwnerRecognizer
import io.github.yhzion.velody.tasks.PhoneOwnerRuntime
import io.github.yhzion.velody.tasks.PhoneSystemExecutors
import io.github.yhzion.velody.tasks.PhoneTool
import io.github.yhzion.velody.tasks.ToolResult
import io.github.yhzion.velody.tasks.TaskControl
import io.github.yhzion.velody.tasks.TaskDevice
import io.github.yhzion.velody.tasks.VeloridePeer
import io.github.yhzion.velody.tasks.hasTaskVpn
import io.github.yhzion.velody.tasks.readPhoneFact
import io.github.yhzion.velody.ServiceGate
import io.github.yhzion.velody.tasks.TaskTicket
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import java.lang.ref.WeakReference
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

/** Native full-duplex voice controller: owns the gateway link, audio, interaction machine and music. */
class VoiceController internal constructor(
    context: Context,
    recognizer: PhoneOwnerRecognizer?,
    private val linkFactory: (VoiceLinkHooks) -> VoiceLink,
) : VoiceControllerApi {
    // This build has no enrolled offline speaker verifier. Fail closed rather than
    // promote a platform transcript, a hold, or a gateway event to owner evidence.
    constructor(context: Context, linkFactory: (VoiceLinkHooks) -> VoiceLink = { hooks ->
        VoiceSocket(hooks.onEvent, hooks.onAudio, hooks.onOpen, hooks.onConnection, hooks.onFailure)
    }) : this(context, null, linkFactory)

    private val appContext = context.applicationContext
    private val prefs = appContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    @Volatile private var settings: Settings = loadSettings()
    @Volatile private var powered = prefs.getBoolean(KEY_POWER, true)
    private var locating: Job? = null
    private var fix: CancellationSignal? = null

    /** Hears of every move while he is on a way ([navigate]); null otherwise. */
    @Volatile
    private var follow: LocationListener? = null
    private val machine = InteractionMachine()
    internal val audioThread = AudioThread()
    private val audio = DuplexAudio(appContext, audioThread)
    private lateinit var socket: VoiceLink
    private lateinit var musicPlayer: MusicPlayer

    private val _ui = MutableStateFlow(UiState(settings = settings))
    override val ui: StateFlow<UiState> = _ui

    /** What the gateway of this link has said it can do. */
    @Volatile
    private var features = emptySet<String>()
    @Volatile private var awaitingWelcome = 0L
    @Volatile private var binaryFirst = 0L
    private var welcomeTimeout: Job? = null
    private var earlyWelcome: ServerEvent.Welcome? = null
    private data class Greeting(val link: Long, val tools: Boolean)
    @Volatile private var greeting: Greeting? = null
    private val toolsOrigin get() = greeting?.takeIf { it.tools }?.link
    @Volatile private var phoneActivity: WeakReference<Activity>? = null
    private val phoneOwner: PhoneOwnerRuntime = PhoneOwnerRuntime(
        appContext, scope, recognizer, origin = { if (powered) socket.origin else 0L },
        canCapture = ::canCapturePhone, publish = ::phoneResult,
        rejected = ::phoneRejected,
        system = PhoneSystemExecutors(appContext, activity = { phoneActivity?.get() }),
        requestOffer = { link, id, mode ->
            link == toolsOrigin && powered && socket.sendFor(link, WireCodec.phoneToolRequest(id, mode))
        },
        ordinary = { link, samples ->
            link == toolsOrigin && powered && socket.sendBinaryFor(link, AudioMath.shortBytes(samples))
        },
    )
    private fun canCapturePhone(): Boolean = tasks.canCapturePhone()
    private fun phoneResult(result: ToolResult): Unit = tasks.phoneResult(result)
    private fun phoneRejected(link: Long, tool: PhoneTool?, current: () -> Boolean): Unit =
        tasks.phoneRejected(link, tool, current)

    internal val tasks: TaskControl = TaskControl(
        scope, origin = { if (powered) socket.origin else 0L },
        send = { link, text -> powered && socket.sendFor(link, text) }, vpn = appContext::hasTaskVpn,
        parse = { invitation, remote -> TaskDevice.parse(appContext, invitation, remote) },
        knowsPress = { WireCodec.TASK_PRESS in features },
        local = { VeloridePeer.local(appContext) },
        beforeLocalStart = { awaitTaskService(it) },
        privateRoute = { !watched && !sharing && audio.privateRoute },
        beginReading = audio::beginReading,
        interruptReading = audio::interruptReading,
        drainReading = audio::drainReading,
        revoke = { socket.revoke(it) },
        readFact = { readPhoneFact(appContext, it) },
        lookupReady = ::canShowLookup,
        readAloud = { settings.readPhoneAnswers && audio.privateRoute },
        phoneAudio = audio,
        phoneRuntime = phoneOwner,
        invalidateCapture = phoneOwner::invalidate,
        phonePrompt = { OfflinePhonePrompt(appContext) },
        phoneDevice = { DEVICE_NAME },
        phoneEligible = {
            !phoneCovered && phoneOwner.available() && settings.token.isNotBlank() &&
                powered && hasMicPermission() && !videoPlaying && !ui.value.music.playing &&
                !heSings && audio.decisionEligible && DuplexAudio.debugCapture == null && !DuplexAudio.debugMute
        },
    )

    @Volatile
    private var videoPlaying = false

    /** She has asked him to sing with the song: his voice does not turn it down then. */
    @Volatile
    private var heSings = false
    private var modelsWait: Job? = null

    /** What a sign-in page has sent back while the link was away, and when. It is a key: it stays in memory, and not for long. */
    private var signedIn: Pair<Map<String, String>, Long>? = null
    private val lastLevelUiAt = AtomicLong(0L)

    /** When her last word came or her voice last sounded, whether it was heard or not. */
    @Volatile
    private var herAt = 0L

    private var listening = false
    private var songOn = false
    private var serviceFor: Triple<Boolean, Boolean, Boolean>? = null
    private val taskService = MutableStateFlow<Pair<TaskTicket, ServiceGate.Start?>?>(null)

    private val main = Handler(Looper.getMainLooper())
    private val giveUpWay = Runnable { navigate(false) } // the gateway has been away too long to guide him
    private var heldLink = 0L
    private var holdEpoch = 0L
    private val letGo = Runnable {
        if (!powered) return@Runnable
        // The release belongs to the socket and gesture that opened this exchange.
        changeMode(InteractionMachine.Event.Release)
    }

    init {
        _ui.value = UiState(
            settings = settings,
            mode = machine.mode,
            connection = Connection.OFFLINE,
            needsPermission = !hasMicPermission(),
            powered = powered,
            voiceMode = prefs.getString(KEY_VOICE_MODE, null).let { kept -> VoiceMode.entries.firstOrNull { it.name == kept } }
                ?: VoiceMode.ALWAYS,
        )
        audio.setVoiceMode(_ui.value.voiceMode)

        socket = linkFactory(
            VoiceLinkHooks(
                onEvent = ::handleServerEvent,
                onAudio = { bytes ->
                    if (powered) {
                        // VoiceSocket delivers binary data under its own lock. Never enter
                        // the controller monitor here; a pending greeting owns this origin.
                        val waiting = awaitingWelcome
                        if (waiting != 0L) {
                            binaryFirst = waiting
                            scope.launch { greet(waiting, null) }
                        }
                        audio.enqueuePlayback(bytes)
                    }
                },
                onOpen = { handleConnected() },
                onConnection = { connection ->
                    if (!powered) return@VoiceLinkHooks
                    if (connection != Connection.ONLINE) {
                        forgetGreeting()
                        tasks.linkLost()
                    }
                    _ui.update { it.linked(connection) }
                    main.removeCallbacks(giveUpWay)
                    if (connection != Connection.ONLINE) main.postDelayed(giveUpWay, WAY_LOST_MS)
                    // The link coming back is handled by ``handleConnected``: hello first, then the audio.
                    if (connection != Connection.ONLINE) {
                        features = emptySet()
                        musicPlayer.endTurn()
                        // The conversation ends with the link: the call audio mode and the microphone go with it (#90).
                        changeMode(InteractionMachine.Event.Disconnected)
                    }
                },
                onFailure = { message ->
                    tasks.linkLost()
                    if (powered && !message.isNullOrBlank()) {
                        _ui.update { it.copy(error = "Voice server connection error: $message") }
                    }
                },
            ),
        )

        // A way (#349) is gone by car when the phone is connected to one: it says where it is again as soon as that changes.
        audio.onCar = { main.post { requestLocationAndSend() } }
        scope.launch {
            // One request per active ticket. The exchange waits for this result rather than racing
            // the collector with a second start if Android refused the first one.
            tasks.panel.map { if (it?.active == true) it.ticket else null }.distinctUntilChanged().collect { ticket ->
                synchronized(this@VoiceController) {
                    val task = tasks.panel.value?.takeIf { it.active }
                    if (task?.ticket !== ticket) return@collect
                    syncService(localStart = task?.localRun == true)
                    taskService.value = ticket?.let { it to VelodyService.request }
                }
            }
        }

        musicPlayer = MusicPlayer(
            context = appContext,
            thread = audioThread,
            baseUrl = { VoiceEndpoint.httpBase(settings.serverHost.ifBlank { DEFAULT_HOST }) ?: "" },
            sendMessage = { json -> if (powered) socket.sendText(json) },
            voiceLevel = { audio.audibleVoiceLevel },
            heSpeaks = { audio.heSpeaks && !heSings },
            onState = { musicState ->
                if (!powered) return@MusicPlayer
                if (musicState.playing && !ui.value.music.playing) tasks.cancelPhone()
                audio.setOwnSound(musicState.playing || videoPlaying)
                _ui.update { it.copy(music = musicState) }
                VelodyService.onMusicState(musicState)
                (musicState.current != null).let { if (it != songOn) syncService(songOn = it) }
            },
        )

        audio.musicLoudness = { if (videoPlaying) 1f else musicPlayer.loudness }
        audio.listener = object : DuplexAudio.Listener {
            override fun onAudioInUse(now: AudioInUse) {
                // What the phone really has now, told whenever an audio session starts or ends or its sound moves.
                if (powered) socket.sendText(WireCodec.aecho(now))
            }

            override fun onHeardNow(heard: Boolean) {
                if (!heard) {
                    phoneOwner.invalidate()
                    scope.launch { tasks.cancelPhone() } // Never take the task monitor under the audio lock.
                }
                val quiet = quietMs()
                _ui.update { it.copy(heardNow = heard, words = if (heard) it.words else it.words.unheard(quiet)) }
            }

            override fun onCapture(samples: ShortArray) {
                val route = greeting ?: return
                val link = route.link
                if (!powered || link != socket.origin) return
                if (route.tools) {
                    if (DuplexAudio.debugCapture != null || DuplexAudio.debugMute) return
                    if (machine.talking || machine.mode == Mode.CONTINUOUS) {
                        phoneOwner.capture(samples, continuous = machine.mode == Mode.CONTINUOUS)
                        return
                    }
                    // A last partial chunk may share a packet with the first muted samples.
                    if (samples.any { it != 0.toShort() }) return
                }
                socket.sendBinaryFor(link, AudioMath.shortBytes(samples))
            }

            override fun onLevels(
                micLevel: Float,
                micWave: FloatArray,
                voiceLevel: Float,
                voiceWave: FloatArray,
            ) {
                if (!powered) return
                if (voiceLevel > SOUNDING) herAt = SystemClock.elapsedRealtime()
                val now = SystemClock.elapsedRealtime()
                val reset = micLevel == 0f && voiceLevel == 0f
                val previous = lastLevelUiAt.get()
                if (!reset && now - previous < LEVEL_UI_INTERVAL_MS) return
                if (!reset && !lastLevelUiAt.compareAndSet(previous, now)) return
                lastLevelUiAt.set(now)
                musicPlayer.onVoiceLevel(audio.audibleVoiceLevel)
                _ui.update {
                    it.copy(
                        micLevel = micLevel,
                        micWave = micWave,
                        voiceLevel = voiceLevel,
                        voiceWave = voiceWave,
                        hearing = audio.hears && machine.talking,
                    )
                }
            }
        }

        // Read only now that a change is told: a headset is looked for on a thread of its own.
        _ui.update { it.copy(heardNow = audio.heardNow) }

        if (powered) start()
    }

    private fun start() {
        applyCapture()
        socket.connect(settings.serverHost.ifBlank { DEFAULT_HOST }, settings.token)
        locating = scope.launch {
            while (isActive) {
                delay(LOCATION_INTERVAL_MS)
                requestLocationAndSend()
            }
        }
    }

    @Synchronized
    override fun power(on: Boolean) {
        if (powered == on) return
        powered = on
        prefs.edit().putBoolean(KEY_POWER, on).apply()
        if (on) {
            _ui.update { it.copy(powered = true) }
            start()
            return
        }
        forgetGreeting()
        main.removeCallbacks(letGo)
        navigate(false)
        locating?.cancel()
        fix?.cancel()
        modelsWait?.cancel()
        signedIn = null
        videoPlaying = false
        heSings = false
        audio.setOwnSound(false)
        machine.onEvent(InteractionMachine.Event.Stop)
        machine.onEvent(InteractionMachine.Event.Disconnected)
        audio.setCaptureMode(CaptureMode.OFF)
        musicPlayer.stop()
        musicPlayer.endTurn()
        syncService(false, false)
        socket.sendText(WireCodec.music("stop"))
        socket.sendText(WireCodec.setMode(Mode.IDLE, "power_off", false))
        socket.sendText("""{"type":"location","off":true}""")
        socket.disconnect()
        tasks.close()
        _ui.value = UiState(settings = settings, powered = false, voiceMode = _ui.value.voiceMode, heardNow = audio.heardNow)
    }

    override fun onOrbTap() = changeMode(InteractionMachine.Event.OrbTap)

    override fun toggleMute() = askToBeHeard(InteractionMachine.Event.MuteToggle)

    @Synchronized
    override fun nextVoiceMode() {
        tasks.cancelPhone()
        val mode = _ui.value.voiceMode.next()
        prefs.edit().putString(KEY_VOICE_MODE, mode.name).apply()
        _ui.update { it.copy(voiceMode = mode) }
        audio.setVoiceMode(mode)
        musicPlayer.onVoiceLevel(audio.audibleVoiceLevel)
    }

    override fun putWordsAway() = _ui.update { it.copy(words = it.words.putAway()) }

    private fun quietMs() = SystemClock.elapsedRealtime() - herAt

    override fun onHold() {
        main.removeCallbacks(letGo)
        askToBeHeard(InteractionMachine.Event.Hold)
    }

    private fun askToBeHeard(event: InteractionMachine.Event) =
        if (hasMicPermission()) changeMode(event) else applyCapture() // which asks for the permission

    /** His last syllable is still on its way through the recorder when the finger goes up. */
    override fun onRelease() {
        if (!powered) return
        main.removeCallbacks(letGo)
        main.postDelayed(letGo, LAST_SOUND_MS)
    }

    /** He or the gateway opens or closes the conversation. The music follows before anything else:
     * opening the microphone takes a quarter of a second and more, and he may already be speaking.
     * One change at a time: his touch and the gateway's word may come together, and the music follows the later one. */
    @Synchronized
    private fun changeMode(event: InteractionMachine.Event) {
        if (!powered) return
        // A gesture during the bounded greeting wait belongs to the existing conversation.
        // Complete the one legacy greeting before sending any mode or microphone data.
        if (event == InteractionMachine.Event.Hold || event == InteractionMachine.Event.MuteToggle) {
            if (socket.isOnline && !machine.connected) {
                if (awaitingWelcome == 0L) handleConnected()
                greet(socket.origin, null)
            }
        }
        val before = machine.mode
        val transition = machine.onEvent(event)
        if (event is InteractionMachine.Event.ServerMode && event.mode == Mode.IDLE && event.reason == "turn_end") {
            // A turn end crossing a newer hold does not apply to its microphone.
            if (transition.mode == Mode.IDLE) tasks.endPhoneTurn()
        } else if (event == InteractionMachine.Event.OrbTap || event == InteractionMachine.Event.MuteToggle ||
            event == InteractionMachine.Event.Stop || event is InteractionMachine.Event.ServerMode && event.mode == Mode.IDLE
        ) tasks.cancelPhone()
        val begins = event == InteractionMachine.Event.Hold && machine.talking
        if (begins) {
            holdEpoch++
            heldLink = socket.origin
            phoneOwner.hold()
        }
        if (event == InteractionMachine.Event.Release) {
            val captured = phoneOwner.release()
            val link = heldLink
            heldLink = 0L
            if (link != 0L) {
                // Releasing a tap closes the gateway's sentence. Never flush it ahead of
                // ordinary audio still being classified, or release a replacement hold.
                val turn = holdEpoch
                if (captured == null || captured.isCompleted) socket.sendFor(link, WireCodec.release())
                else captured.invokeOnCompletion {
                    synchronized(this@VoiceController) {
                        if (powered && turn == holdEpoch) socket.sendFor(link, WireCodec.release())
                    }
                }
            }
        }
        if (transition.mode != before || begins) when (transition.mode) {
            Mode.IDLE -> musicPlayer.endTurn()
            // The gateway ends it with the idle mode. Muting begins nothing: the music stays as it is.
            Mode.TAP -> if (socket.isOnline && event != InteractionMachine.Event.MuteToggle) musicPlayer.beginTurn()
            Mode.CONTINUOUS -> if (socket.isOnline) musicPlayer.beginTurn(CONTINUOUS_TURN_MS)
        }
        applyMachine(transition)
    }

    override fun say(text: String) {
        tasks.cancelPhone()
        socket.sendText(WireCodec.say(text))
    }

    override fun answer(id: String, answer: String) {
        tasks.cancelPhone()
        socket.sendText(WireCodec.answer(id, answer))
    }

    override fun video(playing: Boolean) {
        if (!powered || playing == videoPlaying) return
        if (playing) tasks.cancelPhone()
        videoPlaying = playing
        audio.setOwnSound(playing || _ui.value.music.playing)
        socket.sendText(WireCodec.video(playing))
    }

    override fun sing(on: Boolean) {
        if (!powered) return
        if (on) tasks.cancelPhone()
        heSings = on
    }

    @Volatile private var watched = false
    @Volatile private var sharing = false
    @Volatile private var lookupSurface: Int? = null
    private var phoneCovered = false // Guarded by tasks; unrelated to legacy lookup eligibility.

    internal fun setPhoneCovered(owner: Int, covered: Boolean) = synchronized(tasks) {
        if (lookupSurface != owner || phoneCovered == covered) return@synchronized
        phoneCovered = covered
        if (covered) tasks.cancelPhone()
    }

    internal fun setLookupSurfaceReady(owner: Int, ready: Boolean, activity: Activity? = null) = synchronized(tasks) {
        val previous = lookupSurface
        val old = phoneActivity?.get()
        if (!ready && (previous != owner || activity != null && old !== activity)) return@synchronized
        if (ready && activity != null && activity.taskId != owner) return@synchronized
        phoneActivity = if (ready && activity != null) WeakReference(activity) else null
        lookupSurface = if (ready) owner else null
        if (previous != lookupSurface) phoneCovered = false
        if (previous != null && (previous != lookupSurface || old !== phoneActivity?.get())) tasks.invalidateLookup()
    }

    private fun canShowLookup(): Boolean {
        if (!powered || watched || sharing || !tasks.ownsForeground(lookupSurface ?: return false)) return false
        val lock = appContext.getSystemService(KeyguardManager::class.java) ?: return false
        return !lock.isKeyguardLocked && !lock.isDeviceLocked &&
            appContext.getSystemService(PowerManager::class.java)?.isInteractive == true
    }

    override fun onAir(on: Boolean) {
        watched = on
        audio.soundElsewhere(watched || sharing)
        if (on) tasks.invalidateLookup()
    }

    fun sharing(on: Boolean, delayMs: Long?) {
        audio.castDelayMs = delayMs
        if (sharing != on) {
            sharing = on
            audio.soundElsewhere(watched || sharing)
            if (on) tasks.invalidateLookup()
        }
    }

    override fun requestModels() = askModels(WireCodec.models())

    override fun chooseModel(slot: String, id: String) = askModels(WireCodec.setModel(slot, id))

    override fun requestConnectors() {
        socket.sendText(WireCodec.connectors())
    }

    /** Shown at once; the answer of the gateway says what it really is. */
    override fun switchConnector(id: String, name: String, on: Boolean) {
        if (socket.sendText(WireCodec.setConnector(id, name, on))) {
            _ui.update { it.copy(connectors = it.connectors.switched(id, name, on)) }
        }
    }

    override fun connect(id: String) {
        _ui.update { it.copy(signIn = null) }
        socket.sendText(WireCodec.connect(id))
    }

    override fun disconnect(id: String) {
        socket.sendText(WireCodec.disconnect(id))
    }

    override fun signInOpened() = _ui.update { it.copy(signIn = null) }

    /** The system may have ended the app while the browser was in front: then the link is not there yet. */
    @Synchronized
    override fun signedIn(answer: Map<String, String>) {
        if (!powered) return
        signedIn = if (socket.isOnline && socket.sendText(WireCodec.signedIn(answer))) null else answer to SystemClock.elapsedRealtime()
    }

    private fun askModels(message: String) {
        if (!powered) return
        modelsWait?.cancel()
        _ui.update { it.copy(models = it.models.ask()) }
        val sent = socket.sendText(message)
        modelsWait = scope.launch {
            if (sent) withTimeoutOrNull(MODELS_LIMIT_MS) {
                _ui.first { !it.models.loading || it.connection != Connection.ONLINE }
            }
            _ui.update {
                if (!it.models.loading) it
                else it.copy(models = it.models.copy(pending = 0, error = "The server isn't responding right now"))
            }
        }
    }

    override fun music(action: String) {
        tasks.cancelPhone()
        if (!powered || action !in MUSIC_ACTIONS) return
        socket.sendText(WireCodec.music(action))
        when (action) {
            "pause" -> musicPlayer.pause()
            "resume" -> musicPlayer.resume()
            "next" -> musicPlayer.next()
            "previous", "shuffle", "repeat_one" -> musicPlayer.onServerMusic(action, null, emptyList())
            "stop" -> musicPlayer.stop()
        }
    }

    /**
     * Media buttons and notification actions. The player is its own; only a stop is told, for the gateway clears the
     * song's stage. [ms] is where to seek to, or by how much.
     */
    internal fun media(action: String, ms: Long = -1) {
        tasks.cancelPhone()
        if (!powered) return
        when (action) {
            "play" -> musicPlayer.resume()
            "pause" -> musicPlayer.pause()
            "next" -> musicPlayer.next()
            "previous" -> musicPlayer.previous()
            "seek" -> if (ms >= 0) musicPlayer.seekTo(ms)
            "seek_by" -> musicPlayer.seekBy(ms)
            "stop" -> music("stop")
        }
    }

    internal fun mediaArtworkUrl(track: Track): String? {
        val base = VoiceEndpoint.httpBase(settings.serverHost.ifBlank { DEFAULT_HOST }) ?: return track.thumbnail
        return resolveMediaUrl(track.thumbnail, base)
    }

    override fun selectTrack(current: Long, entry: Long) {
        if (powered) musicPlayer.select(current, entry)
    }

    @Synchronized
    override fun updateSettings(settings: Settings) {
        val target = VoiceEndpoint.buildUrl(settings.serverHost.ifBlank { DEFAULT_HOST }, settings.token)
        if (target == null) {
            _ui.update { it.copy(error = INVALID_ADDRESS_MESSAGE) }
            return
        }
        val old = this.settings
        val changedServer = target != VoiceEndpoint.buildUrl(old.serverHost.ifBlank { DEFAULT_HOST }, old.token)
        val saved = if (changedServer) settings.copy(readPhoneAnswers = false) else settings
        if (changedServer) {
            if (powered) socket.disconnect()
            forgetGreeting()
            tasks.disablePhone()
        }
        this.settings = saved
        if (changedServer || old.readPhoneAnswers && !saved.readPhoneAnswers) tasks.invalidateLookup()
        prefs.edit()
            .putString(KEY_HOST, settings.serverHost)
            .putString(KEY_TOKEN, settings.token)
            .putBoolean(KEY_KEEP_SCREEN, settings.keepScreenOn)
            .putBoolean(KEY_SHOW_CLOCK, settings.showClock)
            .putBoolean(KEY_READ_PHONE_ANSWERS, saved.readPhoneAnswers)
            .apply()
        _ui.update { it.copy(settings = saved, error = null) }
        if (powered && changedServer) socket.connect(saved.serverHost.ifBlank { DEFAULT_HOST }, saved.token)
    }

    override fun onPermissionsChanged() {
        if (!powered) return
        tasks.cancelPhone()
        val granted = hasMicPermission()
        _ui.update { it.copy(needsPermission = !granted) }
        audio.lookForHeadset() // without the Bluetooth permission none is known
        applyCapture()
        requestLocationAndSend()
    }

    /** Called by the foreground service stop action: stop listening and return to idle. */
    fun stopFromService() {
        tasks.cancelPhone()
        if (follow != null) {
            socket.sendText(WireCodec.endNavigation())
            navigate(false)
        }
        if (machine.mode != Mode.IDLE) changeMode(InteractionMachine.Event.Stop)
        musicPlayer.stop()
        syncService(listening = false, songOn = false)
        audio.setCaptureMode(CaptureMode.OFF)
    }

    private fun applyMachine(transition: InteractionMachine.Transition) {
        _ui.update { it.copy(mode = transition.mode, hearing = it.hearing && machine.talking) }
        if (transition.sendSetMode) {
            socket.sendText(WireCodec.setMode(transition.mode, transition.reason, audio.echoReference(transition.capture)))
        }
        applyCapture()
    }

    /** The microphone follows the [machine] as it is now: two threads that changed it cannot leave the older state behind. */
    @Synchronized
    private fun applyCapture() {
        if (!powered) return
        val policy = machine.capturePolicy()
        val granted = hasMicPermission()
        val needed = !granted
        _ui.update { if (it.needsPermission == needed) it else it.copy(needsPermission = needed) }
        if (!granted) {
            audio.setCaptureMode(CaptureMode.OFF)
            syncService(false)
            return
        }
        val effective = machine.captureWhile(if (socket.isOnline) Connection.ONLINE else Connection.OFFLINE, policy)
        if (effective == CaptureMode.OFF && policy != CaptureMode.OFF) {
            // Without the gateway link there is no conversation, whoever asks for one (the link that dropped, the app
            // resuming, the mute button): the microphone and the call audio mode go. The foreground service
            // is started all the same, as before the link was watched: Android lets only a foreground app start a
            // microphone service, so it must already be there when the boss leaves the app (#90).
            audio.setCaptureMode(CaptureMode.OFF)
            syncService(true)
            return
        }
        audio.setCaptureMode(effective, inHand = machine.mode == Mode.TAP)
        syncService(effective != CaptureMode.OFF)
    }

    internal suspend fun awaitTaskService(ticket: TaskTicket, timeoutMs: Long = 4_000): ServiceGate.Start? {
        val ready = withTimeoutOrNull(timeoutMs) {
            taskService.first { it?.first === ticket }?.second?.await()
        }
        if (ready == null) taskService.value?.takeIf { it.first === ticket }?.second?.expire()
        return ready
    }

    /** The service runs while Velody listens or a song is on: without it Android mutes the song once the app is left.
     * It also runs while another app works on a task: Android freezes an app that was left, and the result would never arrive. */
    @Synchronized
    private fun syncService(listening: Boolean = this.listening, songOn: Boolean = this.songOn, localStart: Boolean = false) {
        if (!powered && (listening || songOn)) return
        this.listening = listening
        this.songOn = songOn
        val navigating = follow != null
        val following = tasks.panel.value?.active == true
        val purpose = if (listening || songOn || navigating || following) Triple(listening, songOn, navigating) else null
        if (purpose == serviceFor) {
            if (!localStart) return
            val start = VelodyService.request
            // Share a running service or a pending audio/navigation start, not another task's pending start.
            if (start?.ready == true || start?.viable == true && start !== taskService.value?.second) return
        }
        val before = serviceFor
        serviceFor = purpose
        try {
            if (purpose != null) VelodyService.start(appContext, listening, songOn, navigating) else VelodyService.stop(appContext)
        } catch (e: Exception) {
            Log.w(TAG, "foreground service update failed", e)
            serviceFor = before // what ran goes on, and is stopped when nothing needs it any more
        }
    }

    @Synchronized
    private fun handleConnected() {
        if (!powered) return
        val link = socket.origin
        if (link == 0L || awaitingWelcome == link || greeting?.link == link) return
        awaitingWelcome = link
        val welcome = earlyWelcome?.takeIf { it.origin == link }
        earlyWelcome = null
        // Rust writes Welcome before reading hello. Older links (and synchronous
        // transports) need not send one; a late Welcome never upgrades this socket.
        if (welcome != null || socket !is VoiceSocket || !phoneOwner.available()) return greet(link, welcome)
        welcomeTimeout = scope.launch {
            delay(1_000)
            greet(link, null)
        }
    }

    @Synchronized
    private fun forgetGreeting() {
        welcomeTimeout?.cancel()
        heldLink = 0L
        holdEpoch++
        awaitingWelcome = 0L
        greeting = null
        binaryFirst = 0L
        earlyWelcome = null
    }

    @Synchronized
    private fun greet(link: Long, welcome: ServerEvent.Welcome?) {
        if (!powered || link == 0L || link != socket.origin || awaitingWelcome != link) return
        welcomeTimeout?.cancel()
        earlyWelcome = null
        val androidTools = binaryFirst != link && welcome?.androidTools == true && phoneOwner.available()
        // Bind exactly what we advertise. A later Welcome cannot upgrade this socket.
        machine.onEvent(InteractionMachine.Event.Connected)
        val loc = if (locationManager()?.isLocationEnabled == true) lastKnownLocationNow() else null
        val payload = loc?.let { LocationPayload(it.latitude, it.longitude, it.accuracy.toDouble()) }
        // Hello first: it declares the reference a conversation would have. The audio session that starts next
        // reports what the phone really has, and that must come after the declaration, not before it.
        val greeted = socket.sendFor(
            link,
            WireCodec.hello(
                device = DEVICE_NAME,
                appVersion = AppUpdater.versionName(appContext).ifEmpty { "unknown" },
                mode = machine.mode,
                location = payload,
                aecho = audio.declaredEchoReference, // the conversation the gateway may open from here
                navigating = follow != null,
                androidTools = androidTools,
            ),
        )
        tasks.bind(if (greeted) link else 0L, phoneTools = greeted && androidTools)
        greeting = if (greeted) Greeting(link, androidTools) else null
        awaitingWelcome = 0L
        if (greeted && welcome != null) tasks.welcome(welcome)
        synchronized(this) {
            signedIn?.let { (answer, at) ->
                if (SystemClock.elapsedRealtime() - at < SIGNED_IN_KEPT_MS) socket.sendText(WireCodec.signedIn(answer))
            }
            signedIn = null
        }
        applyCapture()
        // The new session knows nothing of a video that is already playing.
        if (videoPlaying) socket.sendText(WireCodec.video(true))
        requestLocationAndSend()
    }

    @Synchronized
    private fun handleServerEvent(source: Long, event: ServerEvent) {
        // Decoding can straddle a reconnect. Even a non-Welcome first frame commits
        // negotiation, so reject old callbacks before inspecting the new handshake.
        if (!powered || source == 0L || source != socket.origin) return
        val waiting = awaitingWelcome
        if (waiting == source && event !is ServerEvent.Welcome) greet(source, null)
        when (event) {
            is ServerEvent.Welcome -> if (event.origin == socket.origin) {
                features = event.features.toSet()
                if (greeting?.link != event.origin) {
                    if (waiting == event.origin) greet(waiting, event)
                    else if (earlyWelcome == null) earlyWelcome = event
                }
                tasks.welcome(event)
            }

            is ServerEvent.PhoneToolOffer -> if (event.origin == source && source == toolsOrigin) {
                // Even an unrelated offer can expose an outage before the matching offer arrives.
                // Drop the private capture, not the link that must carry the revocation.
                if (!phoneOwner.available()) phoneOwner.invalidate()
                tasks.phoneOffer(event)
            }

            is ServerEvent.TaskSpeechEnd -> tasks.speechEnd(event)

            is ServerEvent.AndroidLookup -> tasks.lookup(event)

            is ServerEvent.AndroidTask -> tasks.draft(event)

            is ServerEvent.ModeChanged -> {
                if (event.mode == Mode.CONTINUOUS && event.reason == "support") tasks.cancelPhone()
                changeMode(InteractionMachine.Event.ServerMode(event.mode, event.reason))
            }

            is ServerEvent.Music -> {
                // The song is the answer: it is not played low, unless he is saying something new already.
                if (event.action == "play" && !machine.talking) musicPlayer.endTurn()
                musicPlayer.onServerMusic(event.action, event.track, event.tracks)
            }

            is ServerEvent.AssistantText -> {
                val quiet = quietMs()
                herAt = SystemClock.elapsedRealtime()
                _ui.update { it.copy(words = it.words.said(event.delta, quiet, speaking = it.state == VoiceState.SPEAKING)) }
            }
            is ServerEvent.UserText -> {
                if (machine.mode == Mode.CONTINUOUS) musicPlayer.extendTurn(CONTINUOUS_TURN_MS)
                _ui.update { it.after(event) }
            }

            is ServerEvent.AppUpdate -> installUpdate()

            is ServerEvent.Navigation -> navigate(event.on)

            else -> _ui.update { it.after(event) }
        }
    }

    /** Voice-approved self update: its progress is a small notice beside the gear. */
    private fun installUpdate() {
        scope.launch(Dispatchers.IO) {
            val outcome = if (!UpdateLock.tryAcquire()) {
                "Already updating"
            } else {
                try {
                    downloadAndInstall()
                } catch (e: Exception) {
                    Log.w(TAG, "update failed", e)
                    "Update failed"
                } finally {
                    UpdateLock.release()
                }
            }
            val last = UpdateNotice(outcome)
            _ui.update { it.copy(update = last) }
            delay(NOTICE_MS)
            _ui.update { if (it.update === last) it.copy(update = null) else it }
        }
    }

    /** Fetches the release manifest, verifies the APK, opens the installer. Returns how it ended. */
    private fun downloadAndInstall(): String {
        fun show(text: String, progress: Float) = _ui.update { it.copy(update = UpdateNotice(text, progress)) }
        show("Checking", 0f)
        val info = AppUpdater.fetchLatest()
        if (info == null || !AppUpdater.hasUpdate(info, AppUpdater.versionCode(appContext))) {
            return "Up to date"
        }
        var shown = -1L
        val file = AppUpdater.download(appContext, info) { read, total ->
            val percent = if (total > 0) read * 100 / total else 0
            if (percent != shown) {
                shown = percent
                show("Updating", percent / 100f)
            }
        }
        if (!AppUpdater.canInstall(appContext)) {
            AppUpdater.openInstallSettings(appContext)
            return "Allow installs"
        }
        AppUpdater.install(appContext, file)
        return "Installer opened"
    }

    // ---- Location ----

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
        return best?.takeIf { System.currentTimeMillis() - it.time in 0..2 * LOCATION_INTERVAL_MS }
    }

    @Synchronized
    @SuppressLint("MissingPermission")
    private fun requestLocationAndSend() {
        if (!powered || !socket.isOnline || follow != null) return // on a way every move is reported anyway
        fix?.cancel()
        fix = null
        val lm = locationManager()
        if (!hasLocationPermission() || lm == null || !lm.isLocationEnabled) {
            socket.sendText("""{"type":"location","off":true}""")
            return
        }
        val recent = lastKnownLocationNow()
        recent?.let(::sendLocation)
        val provider = when {
            lm.isProviderEnabled(LocationManager.NETWORK_PROVIDER) -> LocationManager.NETWORK_PROVIDER
            lm.isProviderEnabled(LocationManager.GPS_PROVIDER) -> LocationManager.GPS_PROVIDER
            else -> null
        } ?: return unavailable(recent)
        try {
            val request = CancellationSignal()
            fix = request
            lm.getCurrentLocation(provider, request, appContext.mainExecutor) { fresh ->
                if (!request.isCanceled) {
                    if (fresh == null) unavailable(recent) else sendLocation(fresh)
                }
            }
        } catch (_: SecurityException) {
            unavailable(null)
        } catch (e: Exception) {
            unavailable(recent)
            Log.w(TAG, "getCurrentLocation failed", e)
        }
    }

    /** On a way the phone says where it is about once a second, also with the app behind another; then no longer. */
    @Synchronized
    @SuppressLint("MissingPermission")
    private fun navigate(on: Boolean) {
        val lm = locationManager() ?: return
        val following = follow
        if (!on) {
            if (following == null) return
            follow = null
            lm.removeUpdates(following)
        } else {
            if (following != null) return
            val provider = listOf(LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER)
                .firstOrNull { hasLocationPermission() && lm.isLocationEnabled && lm.isProviderEnabled(it) }
                ?: return unavailable(null)
            fix?.cancel()
            val listener = LocationListener { if (follow != null) sendLocation(it) }
            try {
                lm.requestLocationUpdates(provider, WAY_INTERVAL_MS, 0f, appContext.mainExecutor, listener)
            } catch (e: Exception) {
                Log.w(TAG, "location updates failed", e)
                return unavailable(null)
            }
            follow = listener
            lastKnownLocationNow()?.let(::sendLocation)
        }
        _ui.update { it.copy(navigating = on) }
        syncService()
    }

    private fun unavailable(recent: Location?) {
        if (recent == null && powered && socket.isOnline) socket.sendText("""{"type":"location","off":true}""")
    }

    @Synchronized
    private fun sendLocation(location: Location) {
        if (!powered || !socket.isOnline) return
        if (!hasLocationPermission() || locationManager()?.isLocationEnabled != true) return unavailable(null)
        socket.sendText(
            WireCodec.location(
                location.latitude, location.longitude, location.accuracy.toDouble(),
                speed = if (location.hasSpeed()) location.speed.toDouble() else null,
                heading = if (location.hasBearing()) location.bearing.toDouble() else null,
                car = audio.inACar,
            ),
        )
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
        readPhoneAnswers = prefs.getBoolean(KEY_READ_PHONE_ANSWERS, false),
    )

    companion object {
        const val DEFAULT_HOST = "100.97.34.29"
        const val PREFS = "velody_v1"

        /** The gateway and the stage server recognise this phone by the same name. */
        val DEVICE_NAME = "${Build.MANUFACTURER} ${Build.MODEL}".trim()
        private const val TAG = "VoiceController"
        private const val KEY_HOST = "server_host"
        private const val KEY_TOKEN = "token"
        private const val KEY_KEEP_SCREEN = "keep_screen_on"
        private const val KEY_SHOW_CLOCK = "show_clock"
        private const val KEY_READ_PHONE_ANSWERS = "read_phone_answers"
        private const val KEY_POWER = "powered"
        private const val KEY_VOICE_MODE = "voice_mode"

        /** A voice level above this is her voice, not the silence she sends between words. */
        private const val SOUNDING = 0.02f
        private const val LOCATION_INTERVAL_MS = 7 * 60_000L
        private const val WAY_INTERVAL_MS = 1_000L
        private const val WAY_LOST_MS = 10 * 60_000L
        private const val LEVEL_UI_INTERVAL_MS = 33L
        private const val LAST_SOUND_MS = 250L

        /** Choosing a model includes a real trial answer from it. */
        private const val MODELS_LIMIT_MS = 60_000L
        private const val NOTICE_MS = 8_000L

        /** What a sign-in page gives is good for about this long. */
        private const val SIGNED_IN_KEPT_MS = 10 * 60_000L

        /** A continuous conversation has no end of turn: the music stays low this long after it opened or he was heard. */
        private const val CONTINUOUS_TURN_MS = 10_000L
        private val MUSIC_ACTIONS = setOf("pause", "resume", "next", "previous", "shuffle", "repeat_one", "stop")
    }
}
