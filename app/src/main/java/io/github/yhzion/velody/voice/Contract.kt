package io.github.yhzion.velody.voice

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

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

sealed interface Block {
    data class Text(val text: String, val size: String = "m") : Block
    data class Metric(val label: String, val value: String, val unit: String? = null, val trend: String? = null) : Block
    data class BarChart(val items: List<Pair<String, Double>>, val unit: String? = null) : Block
    data class LineChart(val points: List<Pair<String, Double>>, val unit: String? = null) : Block
    data class ListBlock(val items: List<ListItem>) : Block
    data class Actions(val actions: List<CardAction>) : Block
    data class Progress(val value: Double, val label: String) : Block
}

data class ListItem(val title: String, val subtitle: String? = null, val status: String? = null)
data class CardAction(val id: String, val label: String, val style: String = "secondary")

data class Card(
    val id: String,
    val kind: String,
    val title: String,
    val subtitle: String? = null,
    val accent: String? = null,
    val blocks: List<Block> = emptyList(),
    val ttlSeconds: Int? = null,
)

data class Scene(
    val id: String = "default",
    val theme: String = "default",
    val bg: List<Long> = listOf(0xFF05060AL, 0xFF0B1020L),
    val orb: List<Long> = listOf(0xFF7CD6F4L, 0xFF9B8CFFL, 0xFFFF9EC7L),
    val text: Long = 0xFFF2F4FFL,
    val accent: Long = 0xFF7CD6F4L,
    val particles: String = "none",
    val density: Double = 0.0,
    val speed: Double = 0.5,
    val wind: Double = 0.0,
    val orbShape: String = "sphere",
    val energy: Double = 0.5,
    val font: String = "sans",
    val decoration: String = "none",
    val lightning: Boolean = false,
    val vignette: Double = 0.3,
    val caption: String? = null,
)

data class LyricLine(val timeMs: Long, val text: String)

data class Track(
    val id: String,
    val title: String,
    val artist: String,
    val durationMs: Long = 0,
    val url: String? = null,
    val thumbnail: String? = null,
    val lyrics: List<LyricLine> = emptyList(),
)

data class MusicState(
    val offer: List<Track> = emptyList(),
    val current: Track? = null,
    val queue: List<Track> = emptyList(),
    val playing: Boolean = false,
    val positionMs: Long = 0,
)

data class Settings(
    val serverHost: String = "",
    val token: String = "",
    val wakeEnabled: Boolean = true,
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
    val assistantText: String = "",
    val userText: String = "",
    val userTextSeq: Long = 0,
    val cards: List<Card> = emptyList(),
    val scene: Scene = Scene(),
    val music: MusicState = MusicState(),
    val settings: Settings = Settings(),
    val error: String? = null,
    val needsPermission: Boolean = false,
)

/** What the screen may ask of the controller. */
interface VoiceControllerApi {
    val ui: StateFlow<UiState>

    /** Short tap on the orb: push-to-talk exchange, or leave continuous mode. */
    fun onOrbTap()

    /** Long press on the orb: enter continuous conversation. */
    fun onOrbLongPress()
    fun onCardAction(cardId: String, actionId: String)
    fun dismissCard(cardId: String)
    fun music(action: String)
    fun updateSettings(settings: Settings)
    fun onPermissionsChanged()
}

/** Static controller for previews and UI tests. */
class PreviewVoiceController(initial: UiState = UiState()) : VoiceControllerApi {
    private val state = MutableStateFlow(initial)
    override val ui: StateFlow<UiState> = state
    fun set(value: UiState) {
        state.value = value
    }

    override fun onOrbTap() {}
    override fun onOrbLongPress() {}
    override fun onCardAction(cardId: String, actionId: String) {}
    override fun dismissCard(cardId: String) {
        state.value = state.value.copy(cards = state.value.cards.filterNot { it.id == cardId })
    }

    override fun music(action: String) {}
    override fun updateSettings(settings: Settings) {
        state.value = state.value.copy(settings = settings)
    }

    override fun onPermissionsChanged() {}
}
