package io.github.yhzion.velody.voice

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update

/** Interaction mode. Mirrors `backend/protocol.py` Mode. */
enum class Mode(val wire: String) {
    IDLE("idle"), TAP("tap"), CONTINUOUS("continuous");

    companion object {
        fun of(wire: String?): Mode = entries.firstOrNull { it.wire == wire } ?: IDLE
    }
}

/** What the assistant is doing now. Mirrors `backend/protocol.py` State. */
enum class VoiceState(val wire: String) {
    IDLE("idle"), LISTENING("listening"), THINKING("thinking"), SPEAKING("speaking");

    companion object {
        fun of(wire: String?): VoiceState = entries.firstOrNull { it.wire == wire } ?: IDLE
    }
}

enum class Connection { OFFLINE, CONNECTING, ONLINE }

data class Track(
    val id: String,
    val durationMs: Long = 0,
    val url: String? = null,
    val title: String = "",
    val artist: String = "",
    val playlist: String? = null,
    val radio: Boolean = false,
)

data class PlaylistEntry(val key: Long, val track: Track)
data class Playlist(val current: Long, val entries: List<PlaylistEntry>)

data class MusicState(
    val current: Track? = null,
    val playing: Boolean = false,
    val positionMs: Long = 0,
    val previous: Boolean = false,
    val next: Boolean = false,
    val shuffle: Boolean = false,
    val repeatOne: Boolean = false,
    val playlist: Playlist? = null,
)

/** What the boss said. Corrections of a sentence keep its [seq]. */
data class Heard(
    val text: String = "",
    val seq: Long = 0,
    /** The gateway's own number of this sentence; it counts from one again after every reconnect. */
    val sentence: Long? = null,
) {
    fun then(text: String, sentence: Long?): Heard =
        if (sentence != null && sentence == this.sentence) copy(text = text) else Heard(text, seq + 1, sentence)
}

data class ModelItem(val id: String, val name: String, val provider: String)

/** A part of Velody's work that a language model does; the gateway says which there are. */
data class ModelRole(val id: String, val title: String, val about: String)

/** One button of a question: what it shows and the answer it sends. */
data class Choice(val label: String, val answer: String)

/** A question that waits for the boss (#86). The conversation stays open and muted until it ends. */
data class Question(val id: String, val text: String, val buttons: List<Choice>)

/** The language models the boss can choose from, and the present choice for every role. */
data class ModelCatalog(
    val items: List<ModelItem> = emptyList(),
    val roles: List<ModelRole> = emptyList(),
    /** Role id to model id. */
    val current: Map<String, String> = emptyMap(),
    val error: String? = null,
    /** How often the gateway was asked, and how many of its answers are still to come. */
    val asked: Int = 0,
    val pending: Int = 0,
) {
    val loading: Boolean get() = pending > 0

    fun ask(): ModelCatalog = copy(error = null, asked = asked + 1, pending = pending + 1)

    /** Answers carry no number, but each question gets exactly one. */
    fun answer(catalog: ModelCatalog): ModelCatalog =
        catalog.copy(asked = asked, pending = (pending - 1).coerceAtLeast(0))
}

/** One thing that is read at a service, and whether he lets it be read. */
data class ConnectorRead(val id: String, val title: String, val on: Boolean)

/** A service Velody reads for him. All of it is worded by the gateway, which knows what services there are. */
data class Connector(
    val id: String,
    val name: String,
    val by: String,
    val about: String,
    /** "on", "off" (it cannot be read now) or "unknown". */
    val state: String,
    val status: String,
    val note: String,
    /** When something was last read there. */
    val read: String,
    /** What is read by this way now. */
    val reads: List<ConnectorRead>,
    val account: String = "",
    /** Why what he has just done did not work. */
    val trouble: String = "",
    /** The labels of the buttons to sign in, to sign out and to look again; without one there is no button. */
    val connect: String = "",
    val disconnect: String = "",
    val again: String = "",
    /** A text for somebody else, who has to approve. */
    val share: String = "",
)

/** As it will be once the gateway has taken the touch of a switch. */
fun List<Connector>.switched(id: String, name: String, on: Boolean): List<Connector> = map { connector ->
    if (connector.id != id) connector
    else connector.copy(reads = connector.reads.map { if (it.id == name) it.copy(on = on) else it })
}

/** The app updating itself. [progress] is null when there is nothing left to wait for. */
data class UpdateNotice(val text: String, val progress: Float? = null)

data class Settings(
    val serverHost: String = "",
    val token: String = "",
    val keepScreenOn: Boolean = true,
    val showClock: Boolean = true,
)

/** Everything the screen renders. Produced by the voice controller. */
data class UiState(
    val connection: Connection = Connection.OFFLINE,
    val mode: Mode = Mode.IDLE,
    val state: VoiceState = VoiceState.IDLE,
    /** 0..1 smoothed microphone level (the user's voice). */
    val micLevel: Float = 0f,
    /** 0..1 smoothed assistant playback level. */
    val voiceLevel: Float = 0f,
    /** 32 recent magnitude bins 0..1 of the user's voice. */
    val micWave: FloatArray = FloatArray(32),
    /** 32 recent magnitude bins 0..1 of the assistant's voice. */
    val voiceWave: FloatArray = FloatArray(32),
    /** The microphone is muted, he holds the screen, and what he says is really heard. */
    val hearing: Boolean = false,
    val heard: Heard = Heard(),
    val music: MusicState = MusicState(),
    val models: ModelCatalog = ModelCatalog(),
    val connectors: List<Connector> = emptyList(),
    /** The page on which he signs in to a service, until the browser has it. */
    val signIn: String? = null,
    val update: UpdateNotice? = null,
    val settings: Settings = Settings(),
    val error: String? = null,
    val needsPermission: Boolean = false,
    /** The question that waits; null when none does. */
    val question: Question? = null,
    val powered: Boolean = true,
    val resident: Boolean = false,
    val wake: WakeState = WakeState.OFF,
    /** He is teaching her his call right now; null otherwise. */
    val lesson: VoiceLesson? = null,
    /** Why the last lesson came to nothing, told where he teaches. */
    val lessonProblem: String? = null,
    /** The phone keeps calls in his voice. */
    val ownVoice: Boolean = false,
    val phoneAccess: Boolean = false,
    /** He is on a way: the screen stays on, and where the phone is, is reported as it moves. */
    val navigating: Boolean = false,
    val voiceMode: VoiceMode = VoiceMode.ALWAYS,
    /** Her voice is really heard now: by [voiceMode] and, for a headset only, by where the phone plays it. */
    val heardNow: Boolean = true,
    /** What she says, written; shown while [heardNow] is not. */
    val words: HerWords = HerWords(),
)

/** Local only. The gateway sees an idle phone until the user is present. LEARNING hears only his calls for [OwnVoice]. */
enum class WakeState { OFF, WAITING, UNLOCKING, TALKING, LEARNING }

/** [heard] of [needed] calls are good; [hint] is about the last one. */
data class VoiceLesson(val heard: Int = 0, val needed: Int = 5, val hint: LessonHint = LessonHint.NONE)

enum class LessonHint { NONE, UNCLEAR, DIFFERENT }

/** When her voice is heard. A touch of its button goes to the next one. */
enum class VoiceMode {
    ALWAYS,

    /** Only while it plays on a Bluetooth headset. */
    HEADSET,
    MUTED;

    fun next(): VoiceMode = entries[(ordinal + 1) % entries.size]
}

/** The state after [event], for the events that only change what is shown. */
fun UiState.after(event: ServerEvent): UiState = when (event) {
    is ServerEvent.Welcome -> copy(error = null)
    is ServerEvent.StateChanged -> copy(state = event.state, words = if (event.state == VoiceState.SPEAKING) words else words.pause())
    is ServerEvent.UserText -> heard.then(event.text, event.sentence).let { said ->
        // A sentence of his that is new: her answer to the one before has had its turn.
        copy(heard = said, words = if (said.seq == heard.seq) words else words.heSpoke())
    }
    is ServerEvent.Models -> copy(models = models.answer(event.catalog))
    is ServerEvent.Connectors -> copy(connectors = event.items)
    is ServerEvent.SignIn -> copy(signIn = event.url)
    is ServerEvent.Error -> copy(error = event.message.ifBlank { "Error (${event.code})" })
    is ServerEvent.Question ->
        if (event.done) (if (question?.id == event.id) copy(question = null) else this)
        else copy(question = Question(event.id, event.text, event.buttons))
    else -> this
}

/** The state after the gateway link changed. The conversation ends with the link: a new session begins idle and says nothing of it. */
fun UiState.linked(connection: Connection): UiState = when (connection) {
    Connection.ONLINE -> copy(connection = connection, error = null, heard = heard.copy(sentence = null))
    else -> copy(connection = connection, state = VoiceState.IDLE, question = null, words = words.copy(over = true, paused = true))
}

/** What the screen may ask of the controller. */
interface VoiceControllerApi {
    val ui: StateFlow<UiState>
    fun power(on: Boolean)
    fun startResident()
    fun listenForWake()

    /** Learns his call in front of him, with the microphone muted before and after. It ends by itself. */
    fun teachVoice()
    fun endLesson()
    fun forgetVoice()
    fun allowPhoneTasks(allow: Boolean)

    /** Short tap on Velody: ends the exchange that is open, or turns to her in a continuous conversation. */
    fun onOrbTap()

    /** The microphone is muted or not. Unmuted, the conversation is continuous. */
    fun toggleMute()

    /** Mutes without ever turning the microphone on. */
    fun mute()
    fun nextVoiceMode()

    /** He has put her written words away, or has had the time to read them. */
    fun putWordsAway()

    /** While the microphone is muted he is heard from [onHold] to [onRelease]. */
    fun onHold()
    fun onRelease()

    /** The boss touched something on the page that speaks for him. */
    fun say(text: String)

    /** The boss touched a button of the question [id]. The answer is bound to it and is not speech. */
    fun answer(id: String, answer: String)
    fun music(action: String)
    fun selectTrack(current: Long, entry: Long)

    /** A video with sound started or stopped on the page. */
    fun video(playing: Boolean)

    /** In a song she holds the microphone out to him ([on]), or no longer does. */
    fun sing(on: Boolean)

    /** The sound of the phone comes out of a computer in the room ([on]), or out of the phone again. */
    fun onAir(on: Boolean)
    fun requestModels()

    /** [slot] is "mind" or "screen". */
    fun chooseModel(slot: String, id: String)
    fun requestConnectors()

    /** He touched the switch of [name] at the service [id]. */
    fun switchConnector(id: String, name: String, on: Boolean)

    /** He wants to sign in to the service [id]: the page comes as [UiState.signIn]. */
    fun connect(id: String)
    fun disconnect(id: String)

    /** The browser has the page. */
    fun signInOpened()

    /** What the page has sent back, as it came. */
    fun signedIn(answer: Map<String, String>)
    fun updateSettings(settings: Settings)
    fun onPermissionsChanged()
}

/** Static controller for previews and UI tests. */
open class PreviewVoiceController(initial: UiState = UiState()) : VoiceControllerApi {
    private val state = MutableStateFlow(initial)
    override val ui: StateFlow<UiState> = state
    fun set(value: UiState) {
        state.value = value
    }

    override fun power(on: Boolean) {
        state.value = state.value.copy(powered = on, resident = false, wake = WakeState.OFF, phoneAccess = false)
    }
    override fun startResident() { state.value = state.value.copy(resident = true, mode = Mode.CONTINUOUS) }
    override fun listenForWake() {
        state.value = state.value.copy(resident = true, wake = WakeState.WAITING, mode = Mode.IDLE)
    }
    override fun teachVoice() { state.update { it.copy(wake = WakeState.LEARNING, lesson = VoiceLesson()) } }
    override fun endLesson() { state.update { if (it.lesson == null) it else it.copy(wake = WakeState.OFF, lesson = null) } }
    override fun forgetVoice() { state.update { it.copy(ownVoice = false) } }
    override fun allowPhoneTasks(allow: Boolean) { state.value = state.value.copy(phoneAccess = allow) }
    override fun onOrbTap() {}
    override fun toggleMute() {}
    override fun mute() {
        state.update { it.copy(wake = WakeState.OFF, mode = Mode.IDLE, phoneAccess = false, lesson = null) }
    }
    override fun nextVoiceMode() {
        val mode = state.value.voiceMode.next()
        state.value = state.value.copy(voiceMode = mode, heardNow = mode == VoiceMode.ALWAYS)
    }
    override fun putWordsAway() { state.value = state.value.copy(words = state.value.words.putAway()) }
    override fun onHold() {}
    override fun onRelease() {}
    override fun say(text: String) {}
    val answers = mutableListOf<Pair<String, String>>()
    override fun answer(id: String, answer: String) {
        answers.add(id to answer)
    }
    override fun music(action: String) {}
    override fun selectTrack(current: Long, entry: Long) {}
    override fun video(playing: Boolean) {}
    override fun sing(on: Boolean) {}
    override fun onAir(on: Boolean) {}
    override fun requestModels() {}
    override fun chooseModel(slot: String, id: String) {}
    override fun requestConnectors() {}
    override fun switchConnector(id: String, name: String, on: Boolean) {}
    override fun connect(id: String) {}
    override fun disconnect(id: String) {}
    override fun signInOpened() {
        state.value = state.value.copy(signIn = null)
    }

    override fun signedIn(answer: Map<String, String>) {}
    override fun updateSettings(settings: Settings) {
        state.value = state.value.copy(settings = settings)
    }

    override fun onPermissionsChanged() {}
}
