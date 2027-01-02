package io.github.yhzion.velody.voice

import org.json.JSONArray
import org.json.JSONObject

data class LocationPayload(val lat: Double, val lon: Double, val accuracy: Double)

enum class PhoneToolMode(val wire: String) {
    READ("read"),
    WRITE("write"),
    ;

    companion object {
        fun of(wire: String): PhoneToolMode? = values().firstOrNull { it.wire == wire }
    }
}

enum class PhoneToolApproval(val wire: String) {
    APPROVED("approved"),
    DECLINED("declined"),
    REVOKED("revoked"),
}

enum class PhoneToolResult(val wire: String) {
    VERIFIED("verified"),
    UNVERIFIED("unverified"),
    FAILED("failed"),
    DENIED("denied"),
    UNAVAILABLE("unavailable"),
    AMBIGUOUS("ambiguous"),
    CANCELLED("cancelled"),
}


/** Everything the gateway can send over the text channel. Unknown types are dropped. */
sealed interface ServerEvent {
    data class Welcome(
        val session: String, val serverVersion: String, val features: List<String>,
        val taskSpeech: Boolean = false, val origin: Long = 0L, val androidTools: Boolean = false,

    ) : ServerEvent
    data class ModeChanged(val mode: Mode, val reason: String) : ServerEvent
    data class StateChanged(val state: VoiceState) : ServerEvent
    data class UserText(val text: String, val sentence: Long?) : ServerEvent

    /** What she is saying, piece by piece as it is spoken. */
    data class AssistantText(val delta: String) : ServerEvent
    data class Models(val catalog: ModelCatalog) : ServerEvent
    data class Connectors(val items: List<Connector>) : ServerEvent
    data class SignIn(val url: String) : ServerEvent
    data class Music(val action: String, val track: Track?, val tracks: List<Track>) : ServerEvent
    data class Error(val code: String, val message: String) : ServerEvent
    data class Pong(val t: Long) : ServerEvent
    data class AppUpdate(val version: String) : ServerEvent

    /** Where the phone is, is to be reported as it moves ([on]), or no longer. */
    data class Navigation(val on: Boolean) : ServerEvent

    /** A question with its buttons, or with [done] the end of the question [id]. */
    data class Question(val id: String, val text: String, val buttons: List<Choice>, val done: Boolean) : ServerEvent

    /** A lookup cannot be promoted to a task, even if this phone cannot answer it. */
    class AndroidLookup(val id: String, val text: String, val origin: Long) : ServerEvent

    /** Not speech or an instruction. Only the phone owner can turn this draft into a request. */
    class AndroidTask(val id: String, val action: String, val text: String, val origin: Long) : ServerEvent
    class TaskSpeechEnd(val id: String, val origin: Long) : ServerEvent
    /** An opaque phone-tool decision offered on a mutually negotiated line. */
    data class PhoneToolOffer(
        val id: String, val nonce: String, val mode: PhoneToolMode, val origin: Long,
    ) : ServerEvent

}

/** Phone <-> gateway JSON wire codec. Mirrors backend/protocol.py. */
object WireCodec {
    const val SERVER_PORT = 8121
    const val STAGE_PORT = 8122
    const val VOICE_PATH = "/v1/voice"

    // ---- Phone -> gateway ----

    fun hello(
        device: String,
        appVersion: String,
        mode: Mode,
        location: LocationPayload?,
        aecho: Boolean = false,
        navigating: Boolean = false,
        // Retained for callers of the earlier feature-list API; native tools require the explicit welcome boolean.
        features: List<String> = emptyList(),
        androidTools: Boolean = false,
    ): String {
        val obj = JSONObject()
            .put("type", "hello")
            .put("device", device)
            .put("app_version", appVersion)
            .put("mode", mode.wire)
            .put("wake", false) // a phone that says nothing of it waits for "헤이 벨로디"; this one is muted or in a conversation
            .put("aecho", aecho)
            .put("navigation", true) // this phone can report where it is as it moves
            .put("android_tasks", true)
            .put("android_lookups", true)
            .apply { if (androidTools) put("android_tools", true) }

            .put("navigating", navigating)
            .put(
                "location",
                if (location == null) JSONObject.NULL
                else JSONObject()
                    .put("lat", location.lat)
                    .put("lon", location.lon)
                    .put("accuracy", location.accuracy),
            )
        return obj.toString()
    }

    fun setMode(mode: Mode, reason: String, aecho: Boolean? = null): String =
        JSONObject().put("type", "set_mode").put("mode", mode.wire).put("reason", reason)
            .apply { if (aecho != null) put("aecho", aecho) }.toString()

    /** He has let go of the screen: his words are whole, and until he holds it again only silence comes. */
    fun release(): String = JSONObject().put("type", "release").toString()

    /** Whether the phone's conversation audio cancels Velody's own voice right now (#90), and with which microphone and output. */
    fun aecho(now: AudioInUse): String = JSONObject().put("type", "aecho").put("aecho", now.cancelsEcho)
        .apply {
            if (now.mic != null) put("mic", now.mic)
            if (now.output != null) put("output", now.output)
            if (now.inCar) put("car", true)
        }.toString()

    /** The boss touched a button of the question [id]. */
    fun answer(id: String, answer: String): String =
        JSONObject().put("type", "answer").put("id", id).put("answer", answer).toString()

    internal fun androidLookupDone(id: String, speak: Boolean = false): String {
        require(taskId(id))
        return JSONObject().put("type", "android_lookup_done").put("id", id)
            .apply { if (speak) put("speak", true) }.toString()
    }

    /** State is always content-free. Reading an approved answer has a separate message and lifetime.
     * [press]: it is blocked before a button that he presses himself. Only for a gateway with the feature [TASK_PRESS]. */
    internal fun androidTaskState(id: String, state: String, press: Boolean = false): String {
        require(taskId(id) && (state == "active" || state in taskOutcomes) && (!press || state == "blocked"))
        return JSONObject().put("type", "android_task_state").put("id", id).put("state", state)
            .apply { if (press) put("reason", "press") }.toString()
    }

    internal const val TASK_PRESS = "android_task_press"

    private const val ANSWER_LIMIT = 300
    private const val REMAINDER = " 나머지는 화면에 있어요."

    internal fun androidTaskAnswer(id: String, text: String): String {
        require(taskId(id) && taskText(text))
        val words = if (text.length <= ANSWER_LIMIT) text else {
            val room = ANSWER_LIMIT - REMAINDER.length
            val end = text.lastIndexOfAny(charArrayOf('.', '!', '?', '。', '！', '？', '\n'), room - 1)
            val cut = when {
                end >= 0 -> end + 1
                text[room - 1].isHighSurrogate() -> room - 1
                else -> room
            }
            text.substring(0, cut).trimEnd() + REMAINDER
        }
        return JSONObject().put("type", "android_task_answer").put("id", id).put("text", words).toString()
    }

    internal fun phoneToolRequest(id: String, mode: PhoneToolMode): String {
        require(taskId(id))
        return JSONObject().put("type", "phone_request").put("id", id).put("authorization", mode.wire).toString()
    }

    internal fun phoneToolReady(id: String, nonce: String, mode: PhoneToolMode): String =
        phoneToolFrame("phone_ready", id, nonce).put("authorization", mode.wire).toString()

    internal fun phoneToolApproval(id: String, nonce: String, approval: PhoneToolApproval): String =
        phoneToolFrame("phone_approval", id, nonce).put("authorization", approval.wire).toString()

    internal fun phoneToolCompletion(id: String, nonce: String, result: PhoneToolResult): String =
        phoneToolFrame("phone_completion", id, nonce).put("result", result.wire).toString()

    private fun phoneToolFrame(kind: String, id: String, nonce: String): JSONObject {
        require(taskId(id) && taskId(nonce))
        return JSONObject().put("type", kind).put("id", id).put("nonce", nonce)
    }


    internal val taskOutcomes = setOf("verified", "reply", "blocked", "uncertain", "cancelled", "declined")

    private fun taskId(id: String) = id.length in 1..64 && id.all { it in '!'..'~' }

    internal fun taskText(text: String): Boolean {
        if (text.length !in 1..1600 || text.isBlank() || text.contains("vr1:", ignoreCase = true)) return false
        var i = 0
        while (i < text.length) {
            val c = text[i++]
            if (c != '\n' && c.isISOControl()) return false
            if (c.isLowSurrogate()) return false
            if (c.isHighSurrogate() && (i == text.length || !text[i++].isLowSurrogate())) return false
        }
        return true
    }

    /** [speed] in m/s and [heading] in degrees from north, where the fix has them. */
    fun location(lat: Double, lon: Double, accuracy: Double, speed: Double? = null, heading: Double? = null, car: Boolean = false): String =
        JSONObject().put("type", "location").put("lat", lat).put("lon", lon).put("accuracy", accuracy)
            .putOpt("speed", speed).putOpt("heading", heading).apply { if (car) put("car", true) }.toString()

    /** He has ended the way on the phone itself. */
    fun endNavigation(): String = JSONObject().put("type", "navigation").put("on", false).toString()

    fun say(text: String): String = JSONObject().put("type", "say").put("text", text).toString()

    fun video(playing: Boolean): String = JSONObject().put("type", "video").put("playing", playing).toString()

    fun models(): String = JSONObject().put("type", "models").toString()

    fun setModel(slot: String, id: String): String =
        JSONObject().put("type", "set_model").put("slot", slot).put("id", id).toString()

    fun connectors(): String = JSONObject().put("type", "connectors").toString()

    fun setConnector(id: String, name: String, on: Boolean): String =
        JSONObject().put("type", "set_connector").put("id", id).put("name", name).put("on", on).toString()

    fun connect(id: String): String = JSONObject().put("type", "connect").put("id", id).toString()

    fun disconnect(id: String): String = JSONObject().put("type", "disconnect").put("id", id).toString()

    fun signedIn(answer: Map<String, String>): String = JSONObject(answer).put("type", "signed_in").toString()

    fun music(action: String): String =
        JSONObject().put("type", "music").put("action", action).toString()

    fun playback(trackId: String, positionMs: Long, playing: Boolean, remaining: Int? = null,
                 next: String? = null, playlist: String? = null): String =
        JSONObject()
            .put("type", "playback")
            .put("track_id", trackId)
            .put("position_ms", positionMs)
            .put("playing", playing)
            .putOpt("remaining", remaining)
            .putOpt("next_id", next)
            .putOpt("playlist", playlist)
            .toString()

    fun ping(t: Long): String = JSONObject().put("type", "ping").put("t", t).toString()

    // ---- Gateway -> phone ----

    fun decodeServerEvent(text: String, origin: Long = 0): ServerEvent? = try {
        val obj = JSONObject(text)
        when (obj.optText("type")) {
            "android_lookup" -> {
                val id = obj.opt("id")
                val question = obj.opt("text")
                if (obj.length() == 3 && id is String && taskId(id) && question is String && taskText(question)) {
                    ServerEvent.AndroidLookup(id, question, origin)
                } else null
            }

            "android_task" -> {
                val id = obj.opt("id")
                val action = obj.opt("action")
                val draft = obj.opt("text")
                if (obj.length() == 4 && id is String && taskId(id) && draft is String && taskText(draft) &&
                    action is String && (action == "start" || action == "guide" || action == "cancel")
                ) ServerEvent.AndroidTask(id, action, draft, origin) else null
            }

            "android_task_speech_end" -> {
                val id = obj.opt("id")
                if (obj.length() == 2 && id is String && taskId(id)) ServerEvent.TaskSpeechEnd(id, origin) else null
            }

            "phone_offer" -> {
                val fields = strictStringObject(text)
                val id = fields?.get("id")
                val nonce = fields?.get("nonce")
                val mode = fields?.get("authorization")?.let(PhoneToolMode::of)
                if (fields != null && fields.get("type") == "phone_offer" && fields.size == 4 &&
                    id != null && nonce != null && mode != null && taskId(id) && taskId(nonce)
                ) ServerEvent.PhoneToolOffer(id, nonce, mode, origin) else null
            }

            "welcome" -> ServerEvent.Welcome(
                session = obj.optText("session"),
                serverVersion = obj.optText("server_version"),
                features = obj.optJSONArray("features").stringList(),
                taskSpeech = obj.opt("android_task_speech") == true,
                androidTools = obj.opt("android_tools") == true,
                origin = origin,
            )

            "mode" -> ServerEvent.ModeChanged(
                mode = Mode.of(obj.optText("mode")),
                reason = obj.optText("reason"),
            )

            "state" -> ServerEvent.StateChanged(VoiceState.of(obj.optText("state")))

            "assistant_text" -> obj.optText("delta").takeIf { it.isNotEmpty() }?.let { ServerEvent.AssistantText(it) }

            "user_text" -> ServerEvent.UserText(
                text = obj.optText("text"),
                sentence = if (obj.has("seq")) obj.getLong("seq") else null,
            )

            "music" -> ServerEvent.Music(
                action = obj.optText("action"),
                track = parseTrack(obj.optJSONObject("track")),
                tracks = obj.optJSONArray("tracks").trackList(),
            )

            "error" -> ServerEvent.Error(
                code = obj.optText("code"),
                message = obj.optText("message"),
            )

            "pong" -> ServerEvent.Pong(obj.optLong("t", 0L))

            "question" -> ServerEvent.Question(
                id = obj.optText("id"),
                text = obj.optText("text"),
                buttons = obj.optJSONArray("buttons").choiceList(),
                done = obj.optBoolean("done", false),
            )

            "app_update" -> ServerEvent.AppUpdate(obj.optText("version"))

            "navigation" -> ServerEvent.Navigation(obj.optBoolean("on", false))

            "models" -> {
                val current = obj.optJSONObject("current")
                ServerEvent.Models(
                    ModelCatalog(
                        items = obj.optJSONArray("items").modelList(),
                        roles = obj.optJSONArray("roles").roleList(),
                        current = current?.keys()?.asSequence()?.associateWith { current.optText(it) }.orEmpty(),
                        error = obj.stringOrNull("error"),
                    ),
                )
            }

            "connectors" -> ServerEvent.Connectors(obj.optJSONArray("items").connectorList())

            // Only a page on a line nobody else can read is opened.
            "sign_in" -> obj.optText("url").takeIf { it.startsWith("https://") }?.let { ServerEvent.SignIn(it) }

            else -> null
        }
    } catch (_: Exception) {
        null
    }

    fun parseTrack(obj: JSONObject?): Track? {
        if (obj == null) return null
        val id = obj.optText("id")
        if (id.isEmpty()) return null
        return Track(
            id = id,
            durationMs = obj.optLong("duration_ms", 0L),
            url = obj.stringOrNull("url"),
            title = obj.optText("title"),
            artist = obj.optText("artist"),
            playlist = obj.stringOrNull("playlist"),
            radio = obj.optBoolean("radio"),
            thumbnail = (obj.opt("thumbnail") as? String)?.takeIf { it.isNotEmpty() },
        )
    }

    /** "#rrggbb" (or "#aarrggbb") -> opaque/ARGB Long. Returns null for invalid input. */
    fun parseColor(hex: String?): Long? {
        val trimmed = hex?.trim() ?: return null
        if (!trimmed.startsWith("#")) return null
        val s = trimmed.substring(1)
        if (s.length != 6 && s.length != 8) return null
        if (!s.all { it.isDigit() || it.lowercaseChar() in 'a'..'f' }) return null
        val raw = s.toLongOrNull(16) ?: return null
        return if (s.length == 6) 0xFF000000L or raw else raw
    }
}

/** Strict flat JSON object with string values, used where duplicate keys and non-JSON quoting must fail closed. */
private fun strictStringObject(text: String): Map<String, String>? {
    var at = 0

    fun whitespace() {
        while (at < text.length && text[at] in " \t\r\n") at++
    }

    fun string(): String? {
        if (at >= text.length || text[at] != '"') return null
        val start = at++
        var escaped = false
        while (at < text.length) {
            val c = text[at++]
            if (c < ' ') return null
            if (escaped) {
                escaped = false
                continue
            }
            if (c == '\\') {
                escaped = true
                continue
            }
            if (c == '"') {
                val token = text.substring(start, at)
                return try {
                    JSONObject("{\"value\":$token}").getString("value")
                } catch (_: Exception) {
                    null
                }
            }
        }
        return null
    }

    whitespace()
    if (at >= text.length || text[at++] != '{') return null
    whitespace()
    val fields = mutableMapOf<String, String>()
    if (at < text.length && text[at] == '}') {
        at++
        whitespace()
        return if (at == text.length) fields else null
    }
    while (at < text.length) {
        whitespace()
        val key = string() ?: return null
        whitespace()
        if (at >= text.length || text[at++] != ':') return null
        whitespace()
        val value = string() ?: return null
        if (fields.put(key, value) != null) return null
        whitespace()
        if (at >= text.length) return null
        when (text[at++]) {
            ',' -> {}
            '}' -> {
                whitespace()
                return if (at == text.length) fields else null
            }
            else -> return null
        }
    }
    return null
}

/** String getter that behaves the same on Android's org.json and the JVM org.json for JSON null. */
internal fun JSONObject.optText(key: String): String {
    if (!has(key) || isNull(key)) return ""
    return optString(key)
}

internal fun JSONArray.optText(index: Int): String {
    if (isNull(index)) return ""
    return optString(index)
}

internal fun JSONObject.stringOrNull(key: String): String? {
    if (!has(key) || isNull(key)) return null
    val value = optString(key)
    return value.ifEmpty { null }
}

internal fun JSONArray?.stringList(): List<String> {
    val arr = this ?: return emptyList()
    val out = ArrayList<String>(arr.length())
    for (i in 0 until arr.length()) out.add(arr.optText(i))
    return out
}

internal fun JSONArray?.trackList(): List<Track> {
    val arr = this ?: return emptyList()
    val out = ArrayList<Track>(arr.length())
    for (i in 0 until arr.length()) WireCodec.parseTrack(arr.optJSONObject(i))?.let { out.add(it) }
    return out
}

internal fun JSONArray?.choiceList(): List<Choice> {
    val arr = this ?: return emptyList()
    val out = ArrayList<Choice>(arr.length())
    for (i in 0 until arr.length()) {
        val item = arr.optJSONObject(i) ?: continue
        val answer = item.optText("answer")
        if (answer.isNotEmpty()) out.add(Choice(item.optText("label").ifEmpty { answer }, answer))
    }
    return out
}

internal fun JSONArray?.modelList(): List<ModelItem> {
    val arr = this ?: return emptyList()
    val out = ArrayList<ModelItem>(arr.length())
    for (i in 0 until arr.length()) {
        val item = arr.optJSONObject(i) ?: continue
        out.add(ModelItem(item.optText("id"), item.optText("name"), item.optText("provider")))
    }
    return out.distinctBy { it.id }
}

internal fun JSONArray?.roleList(): List<ModelRole> =
    objects().map { ModelRole(it.optText("id"), it.optText("title"), it.optText("about")) }.distinctBy { it.id }

internal fun JSONArray?.connectorList(): List<Connector> = objects().map { item ->
    Connector(
        id = item.optText("id"),
        name = item.optText("name"),
        by = item.optText("by"),
        about = item.optText("about"),
        state = item.optText("state"),
        status = item.optText("status"),
        note = item.optText("note"),
        read = item.optText("read"),
        reads = item.optJSONArray("reads").objects()
            .map { ConnectorRead(it.optText("id"), it.optText("title"), it.optBoolean("on", false)) },
        account = item.optText("account"),
        trouble = item.optText("trouble"),
        connect = item.optText("connect"),
        disconnect = item.optText("disconnect"),
        again = item.optText("again"),
        share = item.optText("share"),
    )
}.distinctBy { it.id }

private fun JSONArray?.objects(): List<JSONObject> {
    val arr = this ?: return emptyList()
    return (0 until arr.length()).mapNotNull { arr.optJSONObject(it) }
}
