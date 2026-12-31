package io.github.yhzion.velody.ui

import android.content.Context
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.view.accessibility.AccessibilityManager
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged

/** So long after the last finger has left the screen the controls go. */
internal const val STANDBY_MS = 8_000L

/** Whether the native controls are out of the way because nobody has touched the screen for a while. */
@Stable
internal class Standby {
    var hidden by mutableStateOf(false)
        private set

    /** Compared by identity, so that even a touch too short to be seen begins the wait anew. */
    private class Touch(val down: Boolean)

    private val touch = MutableStateFlow(Touch(false))

    fun touched(down: Boolean) {
        if (down == touch.value.down) return
        touch.value = Touch(down)
        if (down) hidden = false
    }

    /** A key, or a song that starts: shows the controls and begins the wait anew. A finger on the screen stays there. */
    fun wake() {
        touch.value = Touch(touch.value.down)
        hidden = false
    }

    /** Hides the controls whenever the screen is left alone, until a touch or the return of [moved]. Shows them when it ends. */
    suspend fun watch(moved: suspend () -> Unit) {
        try {
            touch.collectLatest { last ->
                while (!last.down) {
                    delay(STANDBY_MS)
                    if (touch.value !== last) break // a finger came at this very moment
                    hidden = true
                    moved()
                    hidden = false
                }
            }
        } finally {
            hidden = false
        }
    }
}

/**
 * Hides nothing while not [enabled], while the app is not in front, or while the screen is explored by touch: what is not
 * there cannot be found by a finger that listens.
 */
@Composable
internal fun rememberStandby(enabled: Boolean, standby: Standby = remember { Standby() }): Standby {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(standby, enabled, context, lifecycle) {
        if (!enabled) return@LaunchedEffect
        combine(lifecycle.currentStateFlow, touchExploration(context)) { state, explored ->
            state.isAtLeast(Lifecycle.State.RESUMED) && !explored
        }.distinctUntilChanged().collectLatest { active ->
            if (active) standby.watch { awaitLift(context) }
        }
    }
    return standby
}

/** Sees every finger on what it is applied to and takes none of them away from what lies there. */
internal fun Modifier.standbyTouches(standby: Standby): Modifier = pointerInput(standby) {
    awaitPointerEventScope {
        try {
            while (true) standby.touched(awaitPointerEvent(PointerEventPass.Initial).changes.any { it.pressed })
        } finally {
            standby.touched(false) // gone from the screen with the finger still on it
        }
    }
}

private fun touchExploration(context: Context): Flow<Boolean> = callbackFlow {
    val manager = context.getSystemService(AccessibilityManager::class.java)
    val listener = AccessibilityManager.TouchExplorationStateChangeListener { trySend(it) }
    manager.addTouchExplorationStateChangeListener(listener)
    trySend(manager.isTouchExplorationEnabled)
    awaitClose { manager.removeTouchExplorationStateChangeListener(listener) }
}

/** Returns when the phone is picked up or tilted; the sensor runs only until then. Without a sensor it never returns. */
private suspend fun awaitLift(context: Context) {
    val sensors = context.getSystemService(SensorManager::class.java)
    val sensor = sensors?.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) ?: awaitCancellation()
    val lifted = CompletableDeferred<Unit>()
    val listener = object : SensorEventListener {
        private val lift = Lift()

        override fun onSensorChanged(event: SensorEvent) {
            if (lift.moved(event.values, event.timestamp)) lifted.complete(Unit)
        }

        override fun onAccuracyChanged(sensor: Sensor, accuracy: Int) = Unit
    }
    try {
        sensors.registerListener(listener, sensor, SensorManager.SENSOR_DELAY_UI)
        lifted.await()
    } finally {
        sensors.unregisterListener(listener)
    }
}

/**
 * Tells a phone that is picked up or tilted from one that lies on a humming table: what it feels now, smoothed, against
 * what it has felt for the last seconds. A sudden tilt of about nine degrees is enough. Goes by the time of the readings,
 * because they come faster than asked for when another app wants them faster.
 */
internal class Lift {
    private val now = FloatArray(3)
    private val rest = FloatArray(3)
    private var at = Long.MIN_VALUE

    /** [values] in m/s² along the three axes, [timeNs] when they were measured. */
    fun moved(values: FloatArray, timeNs: Long): Boolean {
        if (at == Long.MIN_VALUE) {
            values.copyInto(now, endIndex = 3)
            values.copyInto(rest, endIndex = 3)
            at = timeNs
            return false
        }
        val seconds = (timeNs - at) / 1e9f
        at = timeNs
        val quick = seconds / (NOW_S + seconds)
        val slow = seconds / (REST_S + seconds)
        var apart = 0f
        for (i in 0..2) {
            now[i] += (values[i] - now[i]) * quick
            rest[i] += (values[i] - rest[i]) * slow
            val d = now[i] - rest[i]
            apart += d * d
        }
        return apart > MOVED * MOVED
    }

    private companion object {
        const val NOW_S = 0.2f
        const val REST_S = 4f

        /** In m/s². */
        const val MOVED = 1.2f
    }
}
