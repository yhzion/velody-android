package io.github.yhzion.velody.voice

import org.json.JSONArray
import org.json.JSONObject

data class LocationPayload(val lat: Double, val lon: Double, val accuracy: Double)

sealed interface CardOp {
    data class AppendBlock(val block: Block) : CardOp
    data class SetBlock(val index: Int, val block: Block) : CardOp
    data class Set(val key: String, val value: String) : CardOp
    data object Remove : CardOp
}

data class CardPatch(val id: String, val ops: List<CardOp>)

/** Everything the gateway can send over the text channel. Unknown types are dropped. */
sealed interface ServerEvent {
    data class Welcome(val session: String, val serverVersion: String, val features: List<String>) : ServerEvent
    data class ModeChanged(val mode: Mode, val reason: String) : ServerEvent
    data class StateChanged(val state: VoiceState) : ServerEvent
    data class AssistantText(val delta: String) : ServerEvent
    data class UserText(val text: String, val final: Boolean) : ServerEvent
    data class CardReceived(val card: Card) : ServerEvent
    data class CardPatched(val patch: CardPatch) : ServerEvent
    data class SceneChanged(val scene: Scene) : ServerEvent
    data class Music(val action: String, val track: Track?, val tracks: List<Track>) : ServerEvent
    data class Error(val code: String, val message: String) : ServerEvent
    data class Pong(val t: Long) : ServerEvent
    data class AppUpdate(val version: String) : ServerEvent
}

/** Phone <-> gateway JSON wire codec. Mirrors backend/protocol.py. */
object WireCodec {
    const val SERVER_PORT = 8121
    const val VOICE_PATH = "/v1/voice"

    // ---- Phone -> gateway ----

    fun hello(
        device: String,
        appVersion: String,
        mode: Mode,
        wake: Boolean,
        location: LocationPayload?,
    ): String {
        val obj = JSONObject()
            .put("type", "hello")
            .put("device", device)
            .put("app_version", appVersion)
            .put("mode", mode.wire)
            .put("wake", wake)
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

    /** [micNoise] (RMS 0..1) is the noise floor the phone measured while listening for the wake call. */
    fun setMode(mode: Mode, reason: String, micNoise: Float? = null): String =
        JSONObject().put("type", "set_mode").put("mode", mode.wire).put("reason", mode.let { reason })
            .apply { if (micNoise != null) put("mic_noise", micNoise.toDouble()) }.toString()

    fun location(lat: Double, lon: Double, accuracy: Double): String =
        JSONObject().put("type", "location").put("lat", lat).put("lon", lon).put("accuracy", accuracy).toString()

    fun cardAction(cardId: String, action: String, value: Any? = null): String =
        JSONObject()
            .put("type", "card_action")
            .put("card_id", cardId)
            .put("action", action)
            .put("value", value ?: JSONObject.NULL)
            .toString()

    fun music(action: String): String =
        JSONObject().put("type", "music").put("action", action).toString()

    fun playback(trackId: String, positionMs: Long, playing: Boolean): String =
        JSONObject()
            .put("type", "playback")
            .put("track_id", trackId)
            .put("position_ms", positionMs)
            .put("playing", playing)
            .toString()

    fun ping(t: Long): String = JSONObject().put("type", "ping").put("t", t).toString()

    // ---- Gateway -> phone ----

    fun decodeServerEvent(text: String): ServerEvent? = try {
        val obj = JSONObject(text)
        when (obj.optText("type")) {
            "welcome" -> ServerEvent.Welcome(
                session = obj.optText("session"),
                serverVersion = obj.optText("server_version"),
                features = obj.optJSONArray("features").stringList(),
            )

            "mode" -> ServerEvent.ModeChanged(
                mode = Mode.of(obj.optText("mode")),
                reason = obj.optText("reason"),
            )

            "state" -> ServerEvent.StateChanged(VoiceState.of(obj.optText("state")))

            "assistant_text" -> ServerEvent.AssistantText(obj.optText("delta"))

            "user_text" -> ServerEvent.UserText(
                text = obj.optText("text"),
                final = obj.optBoolean("final", false),
            )

            "card" -> parseCard(obj.optJSONObject("card"))?.let { ServerEvent.CardReceived(it) }

            "card_patch" -> parseCardPatch(obj)?.let { ServerEvent.CardPatched(it) }

            "scene" -> parseScene(obj.optJSONObject("scene"))?.let { ServerEvent.SceneChanged(it) }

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

            "app_update" -> ServerEvent.AppUpdate(obj.optText("version"))

            else -> null
        }
    } catch (_: Exception) {
        null
    }

    fun parseCard(obj: JSONObject?): Card? {
        if (obj == null) return null
        val id = obj.optText("id")
        if (id.isEmpty()) return null
        val blocks = ArrayList<Block>()
        val arr = obj.optJSONArray("blocks")
        if (arr != null) {
            for (i in 0 until arr.length()) {
                parseBlock(arr.optJSONObject(i))?.let { blocks.add(it) }
            }
        }
        val ttl = if (obj.has("ttl_s") && !obj.isNull("ttl_s")) obj.optInt("ttl_s", 0) else null
        return Card(
            id = id,
            kind = obj.optText("kind"),
            title = obj.optText("title"),
            subtitle = obj.stringOrNull("subtitle"),
            accent = obj.stringOrNull("accent"),
            blocks = blocks,
            ttlSeconds = ttl,
        )
    }

    fun parseBlock(obj: JSONObject?): Block? {
        if (obj == null) return null
        return when (obj.optText("type")) {
            "text" -> Block.Text(
                text = obj.optText("text"),
                size = obj.optText("size").ifEmpty { "m" },
            )

            "metric" -> Block.Metric(
                label = obj.optText("label"),
                value = obj.optText("value"),
                unit = obj.stringOrNull("unit"),
                trend = obj.stringOrNull("trend"),
            )

            "bar_chart" -> {
                val items = ArrayList<Pair<String, Double>>()
                val arr = obj.optJSONArray("items")
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val item = arr.optJSONObject(i) ?: continue
                        items.add(item.optText("label") to item.optDouble("value", 0.0))
                    }
                }
                Block.BarChart(items, obj.stringOrNull("unit"))
            }

            "line_chart" -> {
                val points = ArrayList<Pair<String, Double>>()
                val arr = obj.optJSONArray("points")
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val point = arr.optJSONObject(i) ?: continue
                        points.add(point.optText("x") to point.optDouble("y", 0.0))
                    }
                }
                Block.LineChart(points, obj.stringOrNull("unit"))
            }

            "list" -> {
                val items = ArrayList<ListItem>()
                val arr = obj.optJSONArray("items")
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val item = arr.optJSONObject(i) ?: continue
                        items.add(
                            ListItem(
                                title = item.optText("title"),
                                subtitle = item.stringOrNull("subtitle"),
                                status = item.stringOrNull("status"),
                            ),
                        )
                    }
                }
                Block.ListBlock(items)
            }

            "actions" -> {
                val actions = ArrayList<CardAction>()
                val arr = obj.optJSONArray("actions")
                if (arr != null) {
                    for (i in 0 until arr.length()) {
                        val item = arr.optJSONObject(i) ?: continue
                        actions.add(
                            CardAction(
                                id = item.optText("id"),
                                label = item.optText("label"),
                                style = item.optText("style").ifEmpty { "secondary" },
                            ),
                        )
                    }
                }
                Block.Actions(actions)
            }

            "progress" -> Block.Progress(
                value = obj.optDouble("value", 0.0).finiteOr(0.0),
                label = obj.optText("label"),
            )

            else -> null
        }
    }

    fun parseCardPatch(obj: JSONObject): CardPatch? {
        val id = obj.optText("id")
        if (id.isEmpty()) return null
        val ops = ArrayList<CardOp>()
        val arr = obj.optJSONArray("ops")
        if (arr != null) {
            for (i in 0 until arr.length()) {
                val op = arr.optJSONObject(i) ?: continue
                when (op.optText("op")) {
                    "append_block" -> parseBlock(op.optJSONObject("block"))?.let { ops.add(CardOp.AppendBlock(it)) }
                    "set_block" -> {
                        val index = op.optInt("index", -1)
                        val block = parseBlock(op.optJSONObject("block"))
                        if (index >= 0 && block != null) ops.add(CardOp.SetBlock(index, block))
                    }

                    "set" -> {
                        val key = op.optText("key")
                        if (key.isNotEmpty() && op.has("value") && !op.isNull("value")) {
                            ops.add(CardOp.Set(key, scalarString(op.opt("value"))))
                        }
                    }

                    "remove" -> ops.add(CardOp.Remove)
                }
            }
        }
        return CardPatch(id, ops)
    }

    fun parseScene(obj: JSONObject?): Scene? {
        if (obj == null) return null
        val def = Scene()
        val palette = obj.optJSONObject("palette")
        val bg = palette?.optJSONArray("bg").colorList(def.bg)
        val orb = palette?.optJSONArray("orb").colorList(def.orb)
        val particles = obj.optJSONObject("particles")
        val orbObj = obj.optJSONObject("orb")
        val typography = obj.optJSONObject("typography")
        val ambient = obj.optJSONObject("ambient")
        return Scene(
            id = obj.optText("id").ifEmpty { def.id },
            theme = obj.optText("theme").ifEmpty { def.theme },
            bg = bg,
            orb = orb,
            text = parseColor(palette?.stringOrNull("text")) ?: def.text,
            accent = parseColor(palette?.stringOrNull("accent")) ?: def.accent,
            particles = particles?.optText("kind").orEmpty().ifEmpty { def.particles },
            density = particles?.optDouble("density", def.density)?.finiteOr(def.density) ?: def.density,
            speed = particles?.optDouble("speed", def.speed)?.finiteOr(def.speed) ?: def.speed,
            wind = particles?.optDouble("wind", def.wind)?.finiteOr(def.wind) ?: def.wind,
            orbShape = orbObj?.optText("shape").orEmpty().ifEmpty { def.orbShape },
            energy = orbObj?.optDouble("energy", def.energy)?.finiteOr(def.energy) ?: def.energy,
            font = typography?.optText("font").orEmpty().ifEmpty { def.font },
            decoration = typography?.optText("decoration").orEmpty().ifEmpty { def.decoration },
            lightning = ambient?.optBoolean("lightning", def.lightning) ?: def.lightning,
            vignette = ambient?.optDouble("vignette", def.vignette)?.finiteOr(def.vignette) ?: def.vignette,
            caption = obj.stringOrNull("caption"),
        )
    }

    fun parseTrack(obj: JSONObject?): Track? {
        if (obj == null) return null
        val id = obj.optText("id")
        if (id.isEmpty()) return null
        val lyrics = ArrayList<LyricLine>()
        val arr = obj.optJSONArray("lyrics")
        if (arr != null) {
            for (i in 0 until arr.length()) {
                val line = arr.optJSONObject(i) ?: continue
                lyrics.add(LyricLine(line.optLong("t_ms", 0L), line.optText("text")))
            }
        }
        lyrics.sortBy { it.timeMs }
        return Track(
            id = id,
            title = obj.optText("title"),
            artist = obj.optText("artist"),
            durationMs = obj.optLong("duration_ms", 0L),
            url = obj.stringOrNull("url"),
            thumbnail = obj.stringOrNull("thumbnail"),
            lyrics = lyrics,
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

    private fun scalarString(value: Any?): String = when (value) {
        null, JSONObject.NULL -> ""
        is String -> value
        else -> value.toString()
    }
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

internal fun Double.finiteOr(fallback: Double): Double = if (isFinite()) this else fallback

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

internal fun JSONArray?.colorList(fallback: List<Long>): List<Long> {
    val arr = this ?: return fallback
    val out = ArrayList<Long>(arr.length())
    for (i in 0 until arr.length()) WireCodec.parseColor(arr.optText(i))?.let { out.add(it) }
    return if (out.isEmpty()) fallback else out
}
