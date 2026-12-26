package io.github.yhzion.velody.cast

import okio.Buffer
import okio.ByteString
import org.json.JSONObject

internal enum class Kind(val code: Int) { VIDEO_CONFIG(1), KEY(2), DELTA(3), AUDIO_CONFIG(4), AUDIO(5) }
internal sealed interface CastOrder {
    data class Wanted(val on: Boolean) : CastOrder
    data class Hears(val on: Boolean, val delayMs: Long?) : CastOrder
    data class Clock(val id: Long) : CastOrder
    data object Key : CastOrder
}

internal object CastCodec {
    fun packet(kind: Kind, atUs: Long, body: ByteArray): ByteString =
        Buffer().writeByte(kind.code).writeLong(atUs).write(body).readByteString()

    fun videoConfig(width: Int, height: Int, csd: ByteArray): ByteArray =
        Buffer().writeShort(width).writeShort(height).write(csd).readByteArray()

    fun state(on: Boolean) = """{"type":"state","on":$on}"""
    fun quiet(on: Boolean, at: Long) = """{"type":"quiet","on":$on,"at":$at}"""
    fun clock(id: Long, at: Long) = """{"type":"clock","id":$id,"at":$at}"""

    fun parse(text: String): CastOrder? {
        if (text.length > 4096) return null
        val m = runCatching { JSONObject(text) }.getOrNull() ?: return null
        val on = m.opt("on") as? Boolean
        return when (m.opt("type") as? String) {
            "wanted" -> CastOrder.Wanted(on ?: return null)
            "hears" -> CastOrder.Hears(on ?: return null, (m.opt("delayMs") as? Number)?.toLong()?.takeIf { it in 0..10000 })
            "key" -> CastOrder.Key
            "clock" -> when (val id = m.opt("id")) {
                is Int -> CastOrder.Clock(id.toLong())
                is Long -> CastOrder.Clock(id)
                else -> null
            }
            else -> null
        }
    }
}

internal fun nowUs() = System.nanoTime() / 1000
