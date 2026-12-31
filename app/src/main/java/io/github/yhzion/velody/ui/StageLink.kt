package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Heard
import io.github.yhzion.velody.voice.Choice
import io.github.yhzion.velody.voice.MusicState
import io.github.yhzion.velody.voice.Playlist
import io.github.yhzion.velody.voice.Question
import io.github.yhzion.velody.voice.Settings
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceEndpoint
import io.github.yhzion.velody.voice.WireCodec
import io.github.yhzion.velody.voice.optText
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import org.json.JSONObject
import kotlin.math.roundToInt

/** Where the generated screen lives. Only this origin may fill the page or speak to the app. */
data class StageAddress(private val base: HttpUrl, private val device: String, private val token: String) {
    val origin: String = base.toString().trimEnd('/')

    private val page: HttpUrl = base.newBuilder()
        .addQueryParameter("app", "1")
        .addQueryParameter("device", device)
        .apply { if (token.isNotBlank()) addQueryParameter("token", token) }
        .build()

    val url: String = page.toString()
    /** Where the camera's pictures of the road go while he is on a way (#349). */
    val eyes: String = base.newBuilder().encodedPath("/eyes")
        .addQueryParameter("device", device)
        .addQueryParameter("token", token)
        .build().toString()

    val cast: String = base.newBuilder().port(io.github.yhzion.velody.BuildConfig.CAST_PORT).encodedPath("/cast")
        .addQueryParameter("device", device)
        .addQueryParameter("token", token)
        .build().toString()

    /** Whether [url] is the page's own address: a page that goes there wants to begin anew, with the files the server has now. */
    fun isPage(url: String): Boolean = url.toHttpUrlOrNull() == page

    /** Whether [url] is the stage itself; a link to anywhere else opens outside. */
    fun owns(url: String): Boolean {
        val it = url.toHttpUrlOrNull() ?: return false
        return it.scheme == base.scheme && it.host == base.host && it.port == base.port
    }

    /** Clear text is for the configured host alone; whatever the page borrows from elsewhere comes encrypted. */
    fun mayLoad(url: String): Boolean {
        val it = url.toHttpUrlOrNull() ?: return true
        return it.isHttps || it.host == base.host
    }

    /**
     * The one thing the page may open inside itself is a YouTube player; what the player opens within
     * itself ([from] names who asks) is its own business.
     */
    fun mayFrame(url: String, from: String?): Boolean =
        url.toHttpUrlOrNull() == null || owns(url) || isPlayer(url) || from != null && isPlayer(from)

    private fun isPlayer(url: String): Boolean {
        val it = url.toHttpUrlOrNull() ?: return false
        return it.isHttps && it.topPrivateDomain() in PLAYERS
    }

    /** [text] fit for the system log: the web engine quotes whole addresses, and the page's holds the token. */
    fun redact(text: String): String = text.replace(TOKEN, "token=…")

    companion object {
        /** Null until the phone knows a usable server. The token may be empty: the servers let a phone he has named to them in without it. */
        fun of(settings: Settings, device: String): StageAddress? =
            VoiceEndpoint.stageBase(settings.serverHost.ifBlank { VoiceController.DEFAULT_HOST })
                ?.let { StageAddress(it, device, settings.token) }

        private val TOKEN = Regex("token=[^&\\s'\"]+")
        private val PLAYERS = setOf("youtube.com", "youtube-nocookie.com")
    }
}

/** Whether showing this screen on the web page is switched on, and whether anybody watches there now. */
internal data class Broadcast(val enabled: Boolean, val watching: Boolean)

/** What the page can tell the app. */
sealed interface PageMessage {
    data object Ready : PageMessage
    data object Tap : PageMessage
    data class Say(val text: String) : PageMessage
    data class Music(val action: String) : PageMessage
    data class SelectTrack(val current: Long, val entry: Long) : PageMessage
    data class Browsing(val open: Boolean) : PageMessage
    data class Video(val playing: Boolean) : PageMessage

    /** She holds the microphone out to him in a song, or no longer does. */
    data class Sing(val on: Boolean) : PageMessage

    /** This screen and all sound of the phone go to a computer at a talk, or no longer do. */
    data class OnAir(val on: Boolean) : PageMessage

    /** How the web page that shows this screen stands; only a page that knows of it says so. */
    data class Casting(val enabled: Boolean, val watching: Boolean) : PageMessage

    /**
     * Whether the controls may go; the app owns the idle timer. [idle]: the page has no content that needs them.
     * [song]: a song is loaded and nothing on the page waits for him, so they may go while it sounds.
     */
    data class Standby(val idle: Boolean, val song: Boolean = false) : PageMessage

    /** He touched a button of the question [id]: the answer is bound to it. */
    data class Answer(val id: String, val answer: String) : PageMessage

    /** The colour that reads well on the present sky, for the few native signs above it. */
    data class Ink(val color: Long) : PageMessage

    companion object {
        fun parse(json: String): PageMessage? = try {
            val obj = JSONObject(json)
            when (obj.optText("type")) {
                "ready" -> Ready
                "tap" -> Tap
                "say" -> obj.optText("text").trim().ifEmpty { null }?.let { Say(it) }
                "music" -> Music(obj.optText("action"))
                "selectTrack" -> SelectTrack(obj.getLong("current"), obj.getLong("entry")).takeIf { it.current > 0 && it.entry > 0 }
                "browsing" -> Browsing(obj.getBoolean("open"))
                "video" -> Video(obj.getBoolean("playing"))
                "sing" -> Sing(obj.getBoolean("on"))
                "onair" -> OnAir(obj.getBoolean("on"))
                // Real booleans alone: getBoolean would also take the word "true".
                "broadcast" -> Casting(obj.get("enabled") as Boolean, obj.get("watching") as Boolean)
                "standby" -> Standby(obj.get("idle") as Boolean, obj.has("song") && obj.get("song") as Boolean)
                "answer" -> obj.optText("answer").trim().ifEmpty { null }?.let { Answer(obj.optText("id"), it) }
                "ink" -> WireCodec.parseColor(obj.optText("color"))?.let { Ink(it) }
                else -> null
            }
        } catch (_: Exception) {
            null
        }
    }
}

/** Tells the page how warm the phone is (PowerManager's thermal status, 3 is severe). */
internal fun heatScript(status: Int): String = """window.velody.receive({"type":"heat","status":$status})"""

/**
 * Tells the page what is new. Each kind of message is compared with the last one told, so silence costs
 * nothing and a moving voice does not repeat the music; all news of one tick travels in one script.
 */
class StageFeed {
    private val told = HashMap<String, String>()
    private var playlist: Playlist? = null

    /** A page that has just drawn its first frame knows nothing, but words said before it are no longer news. */
    fun restart(ui: UiState) {
        told.clear()
        playlist = null
        told["heard"] = heard(ui.heard)
        told["music"] = music(MusicState())
        if (ui.question == null) told["question"] = question(null) // a waiting question, though, is news to it
    }

    /** The script that brings the page up to date, or null when it already is. */
    fun next(ui: UiState, visible: Boolean): String? {
        val news = StringBuilder()
        news.tell("visible", """{"type":"visible","on":$visible}""")
        if (visible) { // out of sight only that fact matters; the rest is told on return
            news.tell("link", """{"type":"link","online":${ui.connection == Connection.ONLINE}}""")
            news.tell("voice", voice(ui))
            news.tell("music", music(ui.music))
            if (playlist !== ui.music.playlist) {
                playlist = ui.music.playlist
                playlist?.let { news.tell("playlist", listing(it)) } ?: told.remove("playlist")
            }
            news.tell("heard", heard(ui.heard))
            news.tell("question", question(ui.question))
        }
        return if (news.isEmpty()) null else "for(const m of[$news])window.velody.receive(m)"
    }

    /** Follows [ui] and sends at most one script per tick, always from the newest state. Out of sight it does not even listen. */
    @OptIn(ExperimentalCoroutinesApi::class)
    suspend fun follow(ui: StateFlow<UiState>, visible: Flow<Boolean>, send: (String) -> Unit) {
        val states = visible.flatMapLatest { on -> if (on) ui.map { it to true } else flowOf(ui.value to false) }
        states.conflate().collect { (state, on) ->
            next(state, on)?.let {
                send(it)
                delay(TICK_MS)
            }
        }
    }

    private fun StringBuilder.tell(kind: String, message: String) {
        if (told.put(kind, message) == message) return
        if (isNotEmpty()) append(',')
        append(message)
    }

    private fun voice(ui: UiState): String = buildString(480) {
        append("""{"type":"voice","state":"""").append(ui.state.wire)
        append("""","mode":"""").append(ui.mode.wire)
        append("""","mic":""").level(ui.micLevel)
        append(""","voice":""").level(ui.voiceLevel)
        append(""","micWave":[""").levels(ui.micWave)
        append("""],"voiceWave":[""").levels(ui.voiceWave)
        append("]}")
    }

    private fun listing(list: Playlist): String {
        val entries = org.json.JSONArray()
        for ((key, track) in list.entries) {
            entries.put(JSONObject().put("key", key).put("id", track.id).put("title", track.title)
                .put("artist", track.artist).put("duration", track.durationMs))
        }
        return JSONObject().put("type", "playlist").put("current", list.current).put("entries", entries).toString()
    }

    private fun music(music: MusicState): String =
        """{"type":"music","id":${JSONObject.quote(music.current?.id.orEmpty())},""" +
                """"entry":${music.playlist?.current},""" +
                """"title":${JSONObject.quote(music.current?.title.orEmpty())},"artist":${JSONObject.quote(music.current?.artist.orEmpty())},"radio":${music.current?.radio == true},""" +
                """"position":${music.positionMs},"playing":${music.playing},"previous":${music.previous},"next":${music.next},"shuffle":${music.shuffle},"repeatOne":${music.repeatOne}}"""

    /** The waiting question with its buttons lies above whatever the page shows; "done" takes it off. */
    private fun question(question: Question?): String {
        if (question == null) return """{"type":"question","id":"","done":true}"""
        val buttons = org.json.JSONArray()
        for (button in question.buttons) {
            buttons.put(JSONObject().put("label", button.label).put("answer", button.answer))
        }
        return JSONObject().put("type", "question").put("id", question.id).put("text", question.text).put("buttons", buttons).toString()
    }

    private fun heard(heard: Heard): String =
        """{"type":"heard","text":${JSONObject.quote(heard.text)},"seq":${heard.seq}}"""

    private fun StringBuilder.levels(values: FloatArray) {
        for (i in values.indices) {
            if (i > 0) append(',')
            level(values[i])
        }
    }

    /** Hundredths: finer than the eye, and coarse enough that a quiet room is silence. */
    private fun StringBuilder.level(value: Float): StringBuilder {
        val n = (value * 100).roundToInt().coerceIn(0, 100)
        return when {
            n == 0 -> append('0')
            n == 100 -> append('1')
            n < 10 -> append("0.0").append(n)
            else -> append("0.").append(n)
        }
    }

    companion object {
        /** About thirty times a second. */
        const val TICK_MS = 33L
    }
}
