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

/** Android supplies only one app. Refuse its frames until the visible, focused window agrees. */
internal class Gate {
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
