package io.github.yhzion.velody.cast

import io.github.yhzion.velody.ui.Broadcast

/** Closing the viewer or reloading the web page must leave an active projection stoppable. */
internal fun nativeBroadcast(enabled: Boolean, watching: Boolean, ready: Boolean): Broadcast? =
    if (enabled || ready) Broadcast(enabled, enabled && watching) else null

/** An expired lease takes five seconds of uninterrupted proof to acquire again. */
internal class SoundSide {
    var quiet = false
        private set
    private var last: Long? = null
    private var since: Long? = null
    private var expired = false

    fun tick(ms: Long) {
        val heard = last ?: return
        if (ms - heard >= 3000) {
            quiet = false
            expired = true
            last = null
            since = null
        }
    }

    fun hear(on: Boolean, ms: Long) {
        if (!on) {
            last = null
            since = null
            expired = false
            quiet = false
            return
        }
        tick(ms)
        last = ms
        if (since == null) since = ms
        if (!expired || ms - checkNotNull(since) >= 5000) {
            expired = false
            quiet = true
        }
    }
}

internal data class Shape(val w: Int, val h: Int) {
    fun fit(limit: Int): Shape {
        require(w > 0 && h > 0)
        val side = maxOf(w, h)
        fun dimension(n: Int) = ((n.toLong() * minOf(limit, side) / side).toInt() and -2).coerceAtLeast(2)
        return Shape(dimension(w), dimension(h))
    }
}

/** How the phone is held: its display's turn, which display, and where the camera is. Coordinates are in ten-thousandths of the visible window,
 * the diameter in those of its short side; all three are 0 when no camera hole is known. */
internal data class Geometry(val turn: Int, val inner: Boolean, val x: Int = 0, val y: Int = 0, val diameter: Int = 0) {
    companion object {
        /** What is no small hole within the window is left out: a receiver drops the turn as well when one number is out of range. */
        fun of(turn: Int, inner: Boolean, window: Shape, left: Float, top: Float, right: Float, bottom: Float): Geometry {
            val x = (left + right) / 2
            val y = (top + bottom) / 2
            val wide = right - left
            val high = bottom - top
            val short = minOf(window.w, window.h)
            if (x !in 0f..window.w.toFloat() || y !in 0f..window.h.toFloat() || minOf(wide, high) <= 0 || maxOf(wide, high) >= short / 8f)
                return Geometry(turn, inner)
            return Geometry(turn, inner, (x * 10000 / window.w).toInt(), (y * 10000 / window.h).toInt(), (minOf(wide, high) * 10000 / short).toInt())
        }
    }
}

/** While the phone is folded, unfolded or turned, its window and what is captured differ for a moment. The cast stays on for so long, and the
 * receiver keeps the last picture. Gate.open still guards every packet. */
internal class Handoff {
    private var since: Long? = null
    fun hold(pending: Boolean, now: Long): Boolean {
        if (!pending) { since = null; return false }
        val start = since ?: now.also { since = it }
        return now - start < HOLD_MS
    }

    private companion object { const val HOLD_MS = 1100L }
}

/** The pictures on their way out. No decoder gets over one that was refused (the gate was closed): then they begin anew, with the settings and a
 * whole picture. */
internal class Pictures(private val send: (Kind, Long, ByteArray) -> Boolean) {
    private var begin = true
    private var gap = false

    /** The next whole picture goes out with the settings before it, and nothing before that. */
    fun again() { begin = true }

    /** True once after something was refused: a whole picture has to be asked for. */
    fun gap() = gap.also { gap = false }

    fun put(whole: Boolean, atUs: Long, picture: () -> ByteArray, settings: () -> ByteArray) {
        if (whole && begin) {
            begin = !send(Kind.VIDEO_CONFIG, atUs, settings())
            if (begin) gap = true
        }
        if (!begin && !send(if (whole) Kind.KEY else Kind.DELTA, atUs, picture())) {
            begin = true
            gap = true
        }
    }
}

/** Android supplies only one app. Refuse its frames until the visible, focused window agrees. */
internal class Gate {
    @Volatile var geometry: Geometry? = null
    @Volatile var window: Shape? = null
    @Volatile var captured: Shape? = null
    @Volatile var visible = false
    val open get() = visible && window?.let { it == captured } == true
}

internal class Load {
    var bitrate = 5_000_000
        private set
    var longSide = 1600
        private set
    private var skipping = false

    fun queued(bytes: Long): Boolean {
        val second = bitrate / 8
        if (bytes >= second) bitrate = 3_000_000
        if (bytes >= second * 3) skipping = true
        if (bytes < second / 5) skipping = false
        return !skipping
    }

    fun slow() {
        if (longSide == 1600) longSide = 1280 else bitrate = 3_000_000
    }
}

/** The app picker can start a second MainActivity before the first one is destroyed. */
internal class CastWindows<T : Any> {
    private val attached = linkedSetOf<T>()
    private val resumed = linkedSetOf<T>()
    val latest get() = attached.last()
    fun attach(window: T) { attached.add(window) }
    fun front(window: T, on: Boolean) {
        if (on && window in attached) resumed.add(window) else resumed.remove(window)
    }
    fun focused(hasFocus: (T) -> Boolean) = resumed.lastOrNull(hasFocus)
    fun detach(window: T): Boolean {
        resumed.remove(window)
        attached.remove(window)
        return attached.isEmpty()
    }
}
