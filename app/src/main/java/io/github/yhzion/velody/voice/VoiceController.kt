package io.github.yhzion.velody.voice

import android.Manifest
import android.annotation.SuppressLint
import android.app.ActivityManager
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.CancellationSignal
import android.os.SystemClock
import android.util.Log
import androidx.core.content.ContextCompat
import io.github.yhzion.velody.AppUpdater
import io.github.yhzion.velody.VelodyService
import io.github.yhzion.velody.cast.Caster
import io.github.yhzion.velody.phone.PhoneTasks
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import java.util.UUID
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
class VoiceController(
    context: Context,
    private val linkFactory: (VoiceLinkHooks) -> VoiceLink = { hooks ->
        VoiceSocket(hooks.onEvent, hooks.onAudio, hooks.onOpen, hooks.onConnection, hooks.onFailure)
    },
) : VoiceControllerApi {
    private val appContext = context.applicationContext
    private val prefs = appContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    private var settings: Settings = loadSettings()
    @Volatile private var powered = prefs.getBoolean(KEY_POWER, true)
    private var generation = UUID.randomUUID().toString()
    private var microphoneReady = false
    private var updateJob: Job? = null
    @Volatile private var uplink: VoiceLink? = null
    // When both are needed, take the controller monitor before this lock.
    private val captureSend = Any()
    private var captureEpoch = Any() // rejects an uplink install queued for an earlier connection
    private val relockPosted = AtomicBoolean(false)
    private var locating: Job? = null
    private var fix: CancellationSignal? = null

    /** Hears of every move while he is on a way ([navigate]); null otherwise. */
    @Volatile
    private var follow: LocationListener? = null
    private val machine = InteractionMachine()
    internal val audioThread = AudioThread()
    private val audio = DuplexAudio(appContext, audioThread)
    @Volatile private lateinit var socket: VoiceLink
    private lateinit var musicPlayer: MusicPlayer

    private val _ui = MutableStateFlow(UiState(settings = settings))
    override val ui: StateFlow<UiState> = _ui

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
    private var serviceGeneration: String? = null
    private var serviceNotice: Triple<WakeState, Boolean, Boolean>? = null

    private val main = Handler(Looper.getMainLooper())
    private val standby = Standby(appContext, main, audioThread, this)
    private val giveUpWay = Runnable { navigate(false) } // the gateway has been away too long to guide him
    private val letGo = Runnable {
        if (!powered) return@Runnable
        // Whatever has become of the mode meanwhile: the gateway keeps an exchange open for as long as he holds.
        if (machine.held) socket.sendText(WireCodec.release())
        changeMode(InteractionMachine.Event.Release)
    }
    /** A minute without a good call: he is not teaching now. */
    private val lessonLimit = Runnable { endLesson() }

    init {
        _ui.value = UiState(
            settings = settings,
            mode = machine.mode,
            connection = Connection.OFFLINE,
            needsPermission = !hasMicPermission(),
            powered = powered,
            voiceMode = prefs.getString(KEY_VOICE_MODE, null).let { kept -> VoiceMode.entries.firstOrNull { it.name == kept } }
                ?: VoiceMode.ALWAYS,
            ownVoice = standby.own() != null,
        )
        audio.setVoiceMode(_ui.value.voiceMode)

        socket = newLink(generation)

        // A way (#349) is gone by car when the phone is connected to one: it says where it is again as soon as that changes.
        audio.onCar = { main.post { requestLocationAndSend() } }

        musicPlayer = MusicPlayer(
            context = appContext,
            thread = audioThread,
            baseUrl = { VoiceEndpoint.httpBase(settings.serverHost.ifBlank { DEFAULT_HOST }) ?: "" },
            sendMessage = { json -> if (powered) socket.sendText(json) },
            voiceLevel = { audio.audibleVoiceLevel },
            heSpeaks = { audio.heSpeaks && !heSings },
            onState = { musicState ->
                if (!powered) return@MusicPlayer
                audio.setOwnSound(musicState.playing || videoPlaying)
                _ui.update { it.copy(music = musicState) }
                (musicState.current != null).let { if (it != songOn) syncService(songOn = it) }
            },
        )

        audio.musicLoudness = { if (videoPlaying) 1f else musicPlayer.loudness }
        audio.onLocalAudio = standby::accept
        audio.onLocalReset = standby::reset
        audio.onLocalFailure = standby::failure
        audio.onLocalBusy = standby::busy
        audio.listener = object : DuplexAudio.Listener {
            override fun onAudioInUse(now: AudioInUse) {
                // What the phone really has now, told whenever an audio session starts or ends or its sound moves.
                uplink?.sendText(WireCodec.aecho(now))
            }

            override fun onHeardNow(heard: Boolean) {
                val quiet = quietMs()
                _ui.update { it.copy(heardNow = heard, words = if (heard) it.words else it.words.unheard(quiet)) }
            }

            override fun onCapture(samples: ShortArray) {
                synchronized(captureSend) {
                    if (!canTalk()) {
                        if (_ui.value.wake == WakeState.TALKING && !standby.present() && relockPosted.compareAndSet(false, true)) {
                            main.post { returnIfRelocked() }
                        }
                        return
                    }
                    val link = uplink ?: return
                    if (link.isOnline) link.sendBinary(AudioMath.shortBytes(samples))
                }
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

    private inline fun current(id: String, block: () -> Unit) = synchronized(this) {
        if (powered && id == generation) block()
    }

    private fun newLink(id: String) = linkFactory(
        VoiceLinkHooks(
            onEvent = { event -> current(id) { handleServerEvent(event) } },
            onAudio = { bytes -> current(id) { if (canTalk()) audio.enqueuePlayback(bytes) } },
            onOpen = { current(id) { handleConnected() } },
            onConnection = { connection -> current(id) {
                _ui.update { it.linked(connection) }
                main.removeCallbacks(giveUpWay)
                if (connection != Connection.ONLINE) {
                    synchronized(captureSend) {
                        uplink = null
                        captureEpoch = Any()
                    }
                    standby.invalidateDetections()
                    allowPhoneTasks(false)
                    if (_ui.value.wake == WakeState.TALKING || _ui.value.wake == WakeState.UNLOCKING) returnToStandby()
                    main.postDelayed(giveUpWay, WAY_LOST_MS)
                    musicPlayer.endTurn()
                    changeMode(InteractionMachine.Event.Disconnected)
                } else syncService()
            } },
            onFailure = { message -> current(id) {
                if (!message.isNullOrBlank()) _ui.update { it.copy(error = "Voice server connection error: $message") }
            } },
        ),
    )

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

    override fun power(on: Boolean) = setPower(on, "power_off")

    @Synchronized
    private fun setPower(on: Boolean, reason: String) {
        if (powered == on) return
        synchronized(captureSend) {
            powered = on
            if (!on) uplink = null
        }
        generation = UUID.randomUUID().toString()
        val change = prefs.edit().putBoolean(KEY_POWER, on).remove(KEY_NOTICE)
        if (on) {
            change.apply()
            socket = newLink(generation)
            _ui.update { it.copy(powered = true) }
            start()
            return
        }
        audio.setCaptureMode(CaptureMode.OFF)
        PhoneTasks.cancel()
        microphoneReady = false
        _ui.update { it.copy(powered = false, resident = false, wake = WakeState.OFF, lesson = null, phoneAccess = false) }
        standby.end()
        if (!change.commit()) Log.e(TAG, "could not persist power-off")
        main.removeCallbacks(giveUpWay)
        main.removeCallbacks(letGo)
        main.removeCallbacks(lessonLimit)
        updateJob?.cancel()
        val wasNavigating = follow != null
        navigate(false)
        locating?.cancel()
        fix?.cancel()
        modelsWait?.cancel()
        signedIn = null
        videoPlaying = false
        heSings = false
        watched = false
        sharing = false
        audio.soundElsewhere(false)
        audio.setOwnSound(false)
        machine.onEvent(InteractionMachine.Event.Stop)
        machine.onEvent(InteractionMachine.Event.Disconnected)
        audio.flushPlayback()
        musicPlayer.stop()
        musicPlayer.endTurn()
        syncService(false, false)
        VelodyService.clearIdle(appContext)
        if (Build.VERSION.SDK_INT >= 37) {
            if (Looper.myLooper() == main.looper) Caster.stopFor(this)
            else main.post { Caster.stopFor(this) }
        }
        if (wasNavigating) socket.sendText(WireCodec.endNavigation())
        socket.sendText(WireCodec.music("stop"))
        socket.sendText(WireCodec.setMode(Mode.IDLE, reason, false))
        socket.sendText("""{"type":"location","off":true}""")
        socket.disconnect()
        _ui.update { UiState(settings = settings, powered = false, voiceMode = it.voiceMode,
            heardNow = audio.heardNow, ownVoice = it.ownVoice) }
    }

    override fun onOrbTap() = changeMode(InteractionMachine.Event.OrbTap)

    @Synchronized
    override fun toggleMute() {
        PhoneTasks.cancel()
        if (_ui.value.wake != WakeState.OFF || (_ui.value.resident && machine.mode == Mode.CONTINUOUS)) mute()
        else askToBeHeard(InteractionMachine.Event.MuteToggle)
    }

    @Synchronized
    override fun mute() {
        if (!powered) return
        if (_ui.value.wake != WakeState.OFF) muteStandby()
        else if (machine.mode == Mode.CONTINUOUS) {
            if (_ui.value.resident) changeMode(InteractionMachine.Event.Stop)
            else changeMode(InteractionMachine.Event.MuteToggle)
        }
    }

    @Synchronized
    override fun nextVoiceMode() {
        val mode = _ui.value.voiceMode.next()
        prefs.edit().putString(KEY_VOICE_MODE, mode.name).apply()
        _ui.update { it.copy(voiceMode = mode) }
        audio.setVoiceMode(mode)
        musicPlayer.onVoiceLevel(audio.audibleVoiceLevel)
    }

    override fun putWordsAway() = _ui.update { it.copy(words = it.words.putAway()) }

    private fun quietMs() = SystemClock.elapsedRealtime() - herAt

    override fun onHold() {
        if (_ui.value.wake != WakeState.OFF) return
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
        val before = machine.mode
        if (event != InteractionMachine.Event.Disconnected &&
            (_ui.value.wake == WakeState.WAITING || _ui.value.wake == WakeState.UNLOCKING || _ui.value.wake == WakeState.LEARNING)) return
        val transition = machine.onEvent(event)
        if (transition.mode != Mode.CONTINUOUS && _ui.value.phoneAccess) allowPhoneTasks(false)
        if (transition.mode == Mode.IDLE && _ui.value.wake == WakeState.TALKING) {
            returnToStandby()
            return
        }
        val begins = event == InteractionMachine.Event.Hold && machine.talking
        if (transition.mode != before || begins) when (transition.mode) {
            Mode.IDLE -> musicPlayer.endTurn()
            // The gateway ends it with the idle mode. Muting begins nothing: the music stays as it is.
            Mode.TAP -> if (socket.isOnline && event != InteractionMachine.Event.MuteToggle) musicPlayer.beginTurn()
            Mode.CONTINUOUS -> if (socket.isOnline) musicPlayer.beginTurn(CONTINUOUS_TURN_MS)
        }
        applyMachine(transition)
    }

    override fun say(text: String) {
        socket.sendText(WireCodec.say(text))
    }

    override fun answer(id: String, answer: String) {
        socket.sendText(WireCodec.answer(id, answer))
    }

    override fun video(playing: Boolean) {
        if (!powered || playing == videoPlaying) return
        videoPlaying = playing
        audio.setOwnSound(playing || _ui.value.music.playing)
        socket.sendText(WireCodec.video(playing))
    }

    override fun sing(on: Boolean) {
        if (powered) heSings = on
    }

    private var watched = false
    private var sharing = false

    override fun onAir(on: Boolean) {
        watched = on
        audio.soundElsewhere(watched || sharing)
    }

    fun sharing(on: Boolean, delayMs: Long?) {
        audio.castDelayMs = delayMs
        if (sharing != on) {
            sharing = on
            audio.soundElsewhere(watched || sharing)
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

    override fun selectTrack(current: Long, entry: Long) {
        if (powered) musicPlayer.select(current, entry)
    }

    @Synchronized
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
        if (powered && (settings.serverHost != old.serverHost || settings.token != old.token)) {
            allowPhoneTasks(false)
            if (_ui.value.wake != WakeState.OFF) muteStandby()
            synchronized(captureSend) { uplink = null }
            signedIn = null
            updateJob?.cancel()
            microphoneReady = false
            generation = UUID.randomUUID().toString()
            socket.disconnect()
            socket = newLink(generation)
            if (_ui.value.resident && serviceFor == null) {
                prefs.edit().putString(KEY_NOTICE, generation).apply()
                VelodyService.idle(appContext, generation)
            }
            socket.connect(settings.serverHost.ifBlank { DEFAULT_HOST }, settings.token)
            applyCapture()
        }
    }

    @Synchronized
    override fun onPermissionsChanged() {
        if (!powered) return
        val granted = hasMicPermission()
        _ui.update { it.copy(needsPermission = !granted) }
        audio.lookForHeadset() // without the Bluetooth permission none is known
        applyCapture()
        requestLocationAndSend()
    }

    @Synchronized
    override fun allowPhoneTasks(allow: Boolean) {
        val granted = allow && powered && _ui.value.resident && machine.mode == Mode.CONTINUOUS &&
            standby.present() && hasMicPermission() && PhoneTasks.available
        _ui.update { it.copy(phoneAccess = granted) }
        if (!granted) PhoneTasks.cancel()
    }

    @Synchronized
    override fun listenForWake() {
        if (!powered || _ui.value.wake == WakeState.LEARNING ||
            (_ui.value.resident && (machine.mode != Mode.IDLE || _ui.value.wake != WakeState.OFF)) || !standby.present()) return
        if (!hasMicPermission() || !VelodyService.notificationsAllowed(appContext)) {
            _ui.update { it.copy(error = "Allow the microphone and notifications before starting.") }
            return
        }
        microphoneReady = false
        serviceFor = null // a new promotion is needed even if an ordinary conversation already runs the service
        _ui.update { it.copy(resident = true, error = null, lessonProblem = null) }
        enterStandby()
    }

    /** He teaches her his call. It needs neither the gateway nor the service: the app is in front, and the microphone is his. */
    @Synchronized
    override fun teachVoice() {
        if (!powered || _ui.value.wake != WakeState.OFF || machine.mode != Mode.IDLE ||
            !hasMicPermission() || !standby.present() || !inForeground()) return
        machine.localOnly() // what the gateway has not answered yet is no answer to a lesson
        _ui.update { it.copy(wake = WakeState.LEARNING, lesson = VoiceLesson(), lessonProblem = null) }
        standby.beginLesson()
        main.postDelayed(lessonLimit, LESSON_LIMIT_MS)
        applyCapture()
        showLesson()
    }

    @Synchronized
    override fun endLesson() {
        if (_ui.value.wake == WakeState.LEARNING) finishLesson()
    }

    @Synchronized
    override fun forgetVoice() {
        standby.forget()
    }

    /** Release the recorder before unregistering or writing anything. The gateway hears nothing. */
    @Synchronized
    private fun finishLesson() {
        audio.setCaptureMode(CaptureMode.OFF)
        main.removeCallbacks(lessonLimit)
        standby.end()
        _ui.update { it.copy(wake = WakeState.OFF, lesson = null) }
        showLesson()
    }

    /** The resident notice says what the microphone does, with or without a service behind it. */
    private fun showLesson() {
        if (!_ui.value.resident) return
        if (serviceFor == null) idleNotice() else syncService()
    }

    private fun idleNotice() = VelodyService.idle(appContext, generation, _ui.value.takeIf { it.wake == WakeState.LEARNING })

    /** What his last call was worth, on main. One that was heard before the lesson ended belongs to no lesson. */
    @Synchronized
    internal fun lessonHeard(token: Any, heard: OwnVoice.Lesson.Heard, count: Int, own: OwnVoice?) {
        if (!powered || _ui.value.wake != WakeState.LEARNING || !standby.listening(token)) return
        if (own != null) {
            finishLesson()
            standby.keep(own)
            return
        }
        if (heard == OwnVoice.Lesson.Heard.GOOD) {
            main.removeCallbacks(lessonLimit)
            main.postDelayed(lessonLimit, LESSON_LIMIT_MS)
        }
        _ui.update {
            it.copy(lesson = VoiceLesson(count, hint = when (heard) {
                OwnVoice.Lesson.Heard.GOOD, OwnVoice.Lesson.Heard.DONE -> LessonHint.NONE
                OwnVoice.Lesson.Heard.UNCLEAR -> LessonHint.UNCLEAR
                OwnVoice.Lesson.Heard.DIFFERENT -> LessonHint.DIFFERENT
            }))
        }
    }

    /** From the audio thread: his voice is in the file, or could not be. */
    internal fun voiceKept(kept: Boolean) = _ui.update {
        if (kept) it.copy(ownVoice = true, lessonProblem = null)
        else it.copy(lessonProblem = "Your voice could not be saved. Try again.")
    }

    internal fun voiceForgotten() = _ui.update { it.copy(ownVoice = false, lessonProblem = null) }

    /** A local wake grant never survives an explicit mute. Do not reconnect it after a link failure. */
    private fun muteStandby() {
        if (_ui.value.wake == WakeState.LEARNING) return finishLesson()
        standby.end()
        PhoneTasks.cancel()
        _ui.update { it.copy(wake = WakeState.OFF) }
        changeMode(InteractionMachine.Event.Stop)
    }

    @Synchronized
    internal fun returnToStandby() {
        if (!powered) return
        if (_ui.value.wake == WakeState.LEARNING) return finishLesson() // the screen went off
        if (_ui.value.wake != WakeState.TALKING && _ui.value.wake != WakeState.UNLOCKING) return
        enterStandby()
    }

    @Synchronized
    private fun returnIfRelocked() {
        try {
            if (_ui.value.wake == WakeState.TALKING && !standby.present()) returnToStandby()
        } finally {
            relockPosted.set(false)
        }
    }

    private fun enterStandby() {
        PhoneTasks.cancel()
        standby.end()
        main.removeCallbacks(letGo)
        synchronized(captureSend) {
            _ui.update { it.copy(wake = WakeState.WAITING, hearing = false, question = null, words = HerWords(), signIn = null,
                phoneAccess = false, heard = Heard(), state = VoiceState.IDLE, mode = Mode.IDLE) }
        }
        val closing = machine.mode != Mode.IDLE || machine.held
        machine.localOnly()
        if (closing && socket.isOnline) socket.sendText(WireCodec.setMode(Mode.IDLE, "service_stop", false))
        musicPlayer.endTurn()
        audio.flushPlayback()
        standby.begin()
        applyCapture()
    }

    @Synchronized
    internal fun detectedWake(token: Any, source: Any) {
        if (!powered || _ui.value.wake != WakeState.WAITING || !standby.listening(token, source) || !linkReady()) return
        if (!hasMicPermission() || !VelodyService.notificationsAllowed(appContext)) return stopFromService()
        _ui.update { it.copy(wake = WakeState.UNLOCKING) }
        applyCapture()
        if (powered) standby.requestUnlock()
    }

    @Synchronized
    internal fun finishWake(token: Any, unlocked: Boolean, until: Long) {
        if (!standby.consume(token) || !powered || _ui.value.wake != WakeState.UNLOCKING) return
        if (!unlocked || !standby.present() || !linkReady()) return returnToStandby()
        if (!hasMicPermission() || !VelodyService.notificationsAllowed(appContext)) return stopFromService()
        if (SystemClock.elapsedRealtime() >= until) return returnToStandby()
        _ui.update { it.copy(wake = WakeState.TALKING) }
        changeMode(InteractionMachine.Event.MuteToggle)
    }

    @Synchronized
    internal fun wakeUnavailable(token: Any) {
        if (!powered || !standby.listening(token)) return
        if (_ui.value.wake == WakeState.LEARNING) {
            finishLesson()
            _ui.update { it.copy(lessonProblem = "The microphone is unavailable. Try again.") }
            return
        }
        muteStandby()
        _ui.update { it.copy(error = "Wake detection unavailable. Start it again in settings.") }
    }

    internal fun linkReady(): Boolean = socket.isOnline && uplink === socket

    private fun inForeground(): Boolean = ActivityManager.RunningAppProcessInfo().let {
        ActivityManager.getMyMemoryState(it)
        it.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND
    }

    private fun canTalk(): Boolean {
        if (!powered) return false
        return when (_ui.value.wake) {
            WakeState.OFF -> true
            WakeState.WAITING, WakeState.UNLOCKING, WakeState.LEARNING -> false
            WakeState.TALKING -> standby.present() && hasMicPermission()
        }
    }

    fun stopFromService() = setPower(false, "service_stop")

    @Synchronized
    override fun startResident() {
        if (!powered || _ui.value.resident || _ui.value.wake == WakeState.LEARNING) return
        if (!hasMicPermission() || !VelodyService.notificationsAllowed(appContext)) {
            _ui.update { it.copy(error = "Allow the microphone and notifications before starting.") }
            return
        }
        _ui.update { it.copy(resident = true, error = null, lessonProblem = null) }
        microphoneReady = false
        serviceFor = null
        if (machine.mode != Mode.CONTINUOUS) changeMode(InteractionMachine.Event.MuteToggle)
        else applyCapture()
    }

    internal fun promotion(id: String) = current(id) {
        if (!_ui.value.resident || !listening) return@current
        microphoneReady = true
        applyCapture()
    }

    @Synchronized
    internal fun notificationStop(id: String) {
        if (powered && (id == generation || prefs.getString(KEY_NOTICE, null) == id)) stopFromService()
    }

    internal fun notificationDismissed(id: String, ticket: Long) = current(id) {
        if (_ui.value.resident && listening && VelodyService.sameRecording(ticket)) {
            if (_ui.value.wake != WakeState.OFF) muteStandby() else changeMode(InteractionMachine.Event.Stop)
        }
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
        val wake = _ui.value.wake
        if (wake == WakeState.LEARNING) {
            if (granted) audio.setCaptureMode(CaptureMode.LOCAL) // no microphone service; a song keeps its service
            else finishLesson()
            return
        }
        if (_ui.value.resident && (!granted || !VelodyService.notificationsAllowed(appContext))) {
            stopFromService()
            return
        }
        if (!granted) {
            audio.setCaptureMode(CaptureMode.OFF)
            syncService(false)
            return
        }
        if (wake == WakeState.WAITING || wake == WakeState.UNLOCKING) {
            syncService(true)
            val local = powered && microphoneReady && wake == WakeState.WAITING
            audio.setCaptureMode(if (local) CaptureMode.LOCAL else CaptureMode.OFF)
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
        val capturing = effective != CaptureMode.OFF
        syncService(capturing)
        if (!powered || (_ui.value.resident && capturing && !microphoneReady)) {
            audio.setCaptureMode(CaptureMode.OFF)
            return
        }
        audio.setCaptureMode(effective, inHand = machine.mode == Mode.TAP)
    }

    /** The service runs while Velody listens or a song is on: without it Android mutes the song once the app is left. */
    @Synchronized
    private fun syncService(listening: Boolean? = null, songOn: Boolean? = null) {
        val keepListening = listening ?: this.listening
        val keepSong = songOn ?: this.songOn
        if (!powered && (keepListening || keepSong)) return
        this.listening = keepListening
        this.songOn = keepSong
        val navigating = follow != null
        val purpose = if (keepListening || keepSong || navigating) Triple(keepListening, keepSong, navigating) else null
        val state = _ui.value
        val notice = if (!state.resident) null
            else Triple(state.wake, state.connection == Connection.ONLINE, state.mode == Mode.CONTINUOUS)
        val same = purpose == serviceFor && (purpose == null || serviceGeneration == generation)
        if (same && (purpose == null || notice == serviceNotice)) return
        serviceNotice = notice
        serviceGeneration = generation
        serviceFor = purpose
        try {
            if (!keepListening) microphoneReady = false
            if (purpose != null) {
                prefs.edit().putString(KEY_NOTICE, generation).apply()
                // New words never restart the service: from the background Android may refuse that and end the conversation.
                if (same) VelodyService.refresh(appContext, this, generation, keepListening, keepSong, navigating)
                else VelodyService.start(appContext, this, generation, keepListening, keepSong, navigating, state.resident)
            } else {
                VelodyService.stop(appContext)
                if (_ui.value.resident) idleNotice()
            }
        } catch (e: Exception) {
            Log.w(TAG, "foreground service update failed", e)
            VelodyService.stop(appContext)
            serviceFor = null
            if (_ui.value.resident) stopFromService()
        }
    }

    @Synchronized
    private fun handleConnected() {
        if (!powered) return
        machine.onEvent(InteractionMachine.Event.Connected)
        val loc = if (locationManager()?.isLocationEnabled == true) lastKnownLocationNow() else null
        val payload = loc?.let { LocationPayload(it.latitude, it.longitude, it.accuracy.toDouble()) }
        // Hello first: it declares the reference a conversation would have. The audio session that starts next
        // reports what the phone really has, and that must come after the declaration, not before it.
        socket.sendText(
            WireCodec.hello(
                device = DEVICE_NAME,
                appVersion = AppUpdater.versionName(appContext).ifEmpty { "unknown" },
                mode = machine.mode,
                location = payload,
                aecho = audio.declaredEchoReference, // the conversation the gateway may open from here
                navigating = follow != null,
            ),
        )
        synchronized(this) {
            signedIn?.let { (answer, at) ->
                if (SystemClock.elapsedRealtime() - at < SIGNED_IN_KEPT_MS) socket.sendText(WireCodec.signedIn(answer))
            }
            signedIn = null
        }
        val link = socket
        val epoch = captureEpoch
        audioThread.run {
            synchronized(captureSend) {
                if (powered && socket === link && captureEpoch === epoch && link.isOnline) uplink = link
            }
        }
        applyCapture()
        // The new session knows nothing of a video that is already playing.
        if (videoPlaying) socket.sendText(WireCodec.video(true))
        requestLocationAndSend()
    }

    @Synchronized
    private fun handleServerEvent(event: ServerEvent) {
        if (!powered) return
        if (!canTalk()) when (event) {
            is ServerEvent.Welcome, is ServerEvent.Models, is ServerEvent.Connectors -> Unit
            // What already runs goes on or ends as the gateway says, once and for all. Nothing new starts behind the lock.
            is ServerEvent.Navigation -> if (event.on) return
            is ServerEvent.Music -> if (event.action != "queue" && event.action != "pause" && event.action != "stop") return
            else -> return
        }
        when (event) {
            is ServerEvent.ModeChanged -> {
                if (_ui.value.resident && machine.mode != Mode.CONTINUOUS && event.mode == Mode.CONTINUOUS) return
                if (_ui.value.resident && machine.mode == Mode.IDLE && event.mode == Mode.TAP) {
                    // Muted reports play in front only: Android refuses a background microphone service start.
                    if (_ui.value.wake != WakeState.OFF || machine.held || !inForeground()) return
                }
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
                PhoneTasks.onSpeech(event.text)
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
        if (updateJob?.isActive == true) return
        val id = generation
        updateJob = scope.launch(Dispatchers.IO) {
            val outcome = if (!UpdateLock.tryAcquire()) {
                "Already updating"
            } else {
                try {
                    downloadAndInstall(id) ?: return@launch
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (e: Exception) {
                    Log.w(TAG, "update failed", e)
                    "Update failed"
                } finally {
                    UpdateLock.release()
                }
            }
            val last = UpdateNotice(outcome)
            current(id) { _ui.update { it.copy(update = last) } }
            delay(NOTICE_MS)
            _ui.update { if (it.update === last) it.copy(update = null) else it }
        }
    }

    /** Fetches the release manifest, verifies the APK, opens the installer. Returns how it ended. */
    private suspend fun downloadAndInstall(id: String): String? {
        fun show(text: String, progress: Float) = current(id) { _ui.update { it.copy(update = UpdateNotice(text, progress)) } }
        show("Checking", 0f)
        val info = AppUpdater.fetchLatest()
        if (!synchronized(this) { powered && id == generation }) return null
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
            current(id) { AppUpdater.openInstallSettings(appContext) }
            return "Allow installs"
        }
        current(id) { AppUpdater.install(appContext, file) }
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
                if (fix === request && !request.isCanceled) {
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
            try {
                lm.removeUpdates(following)
            } catch (e: SecurityException) {
                Log.w(TAG, "location access revoked during shutdown", e)
            }
        } else {
            if (following != null) return
            val provider = listOf(LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER)
                .firstOrNull { hasLocationPermission() && lm.isLocationEnabled && lm.isProviderEnabled(it) }
                ?: return unavailable(null)
            fix?.cancel()
            val id = generation
            val listener = LocationListener { location -> current(id) { if (follow != null) sendLocation(location) } }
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
        private const val KEY_POWER = "powered"
        private const val KEY_NOTICE = "notice_session"

        internal fun stopIfDormant(context: Context, id: String) {
            val stored = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            if (stored.getString(KEY_NOTICE, null) == id) {
                if (!stored.edit().putBoolean(KEY_POWER, false).remove(KEY_NOTICE).commit()) {
                    Log.e(TAG, "could not persist power-off")
                }
                VelodyService.clearIdle(context)
            }
        }
        private const val KEY_VOICE_MODE = "voice_mode"

        /** A voice level above this is her voice, not the silence she sends between words. */
        private const val SOUNDING = 0.02f
        private const val LOCATION_INTERVAL_MS = 7 * 60_000L
        private const val WAY_INTERVAL_MS = 1_000L
        private const val WAY_LOST_MS = 10 * 60_000L
        private const val LEVEL_UI_INTERVAL_MS = 33L
        private const val LAST_SOUND_MS = 250L
        private const val LESSON_LIMIT_MS = 60_000L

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
