package io.github.yhzion.velody.phone

import android.app.KeyguardManager
import android.content.pm.PackageManager
import android.os.PowerManager
import android.os.SystemClock
import io.github.yhzion.velody.VelodyRuntime
import io.github.yhzion.velody.VelodyService
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.VoiceControllerApi
import io.github.yhzion.velody.voice.WakeState
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** One locally initiated task. A binding is not consent, and a voice correction cannot authorize a new plan. */
internal object PhoneTasks {
    private class Grant(val service: PhoneService, val owner: VoiceControllerApi, val until: Long) {
        @Volatile var revoked = false
        fun quick(): Boolean {
            val state = owner.ui.value
            return !revoked && SystemClock.elapsedRealtime() < until && VelodyRuntime.instance === owner &&
                state.powered && state.resident && state.phoneAccess && state.mode == Mode.CONTINUOUS &&
                !state.needsPermission && state.wake != WakeState.WAITING && state.wake != WakeState.UNLOCKING
        }

        fun systemReady(): Boolean =
            service.getSystemService(PowerManager::class.java).isInteractive &&
                service.getSystemService(KeyguardManager::class.java).let { !it.isKeyguardLocked && !it.isDeviceLocked } &&
                service.checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED &&
                VelodyService.notificationsAllowed(service)
    }

    @Volatile private var bound: PhoneService? = null
    @Volatile private var cancellations = 0L
    private var active: Grant? = null
    private val target = MutableStateFlow<Box?>(null)
    private val placement = MutableStateFlow<Box?>(null)
    val cursor: StateFlow<Box?> = target
    val available get() = bound != null

    fun bind(service: PhoneService) {
        if (bound !== service) {
            cancel()
            VelodyRuntime.instance?.allowPhoneTasks(false)
        }
        bound = service
    }

    fun unbind(service: PhoneService) {
        synchronized(this) {
            if (bound !== service) return
            bound = null
            cancel()
        }
        VelodyRuntime.instance?.allowPhoneTasks(false)
    }

    @Synchronized
    fun cancel() {
        cancellations++
        active?.revoked = true
        clear()
    }

    fun onSpeech(text: String) {
        if (text.isNotBlank()) cancel()
    }

    @Synchronized
    fun placed(box: Box?) {
        if (box == null || target.value == box) placement.value = box
    }

    @Synchronized
    private fun clear() {
        placement.value = null
        target.value = null
    }

    private suspend fun point(grant: Grant, box: Box): Boolean {
        synchronized(this) {
            if (!grant.quick()) return false
            if (target.value != box) {
                placement.value = null
                target.value = box
            }
        }
        return withTimeoutOrNull(500) {
            combine(target, placement) { wanted, shown -> wanted to shown }
                .first { (wanted, shown) -> wanted != box || shown == box }
                .let { (wanted, shown) -> wanted == box && shown == box }
        } == true
    }

    suspend fun run(trusted: TrustedTarget, steps: List<Step>): Result {
        val entered = cancellations
        return withContext(Dispatchers.Main.immediate) {
            val service = bound ?: return@withContext Result.NEEDS_USER
            val owner = VelodyRuntime.instance ?: return@withContext Result.REFUSED
            val grant = Grant(service, owner, SystemClock.elapsedRealtime() + 12_000L)
            val admitted = steps.size in 1..8 && grant.quick() && grant.systemReady()
            synchronized(this@PhoneTasks) {
                if (entered != cancellations) return@withContext Result.CANCELLED
                if (!admitted || bound !== service || active != null || !grant.quick()) return@withContext Result.REFUSED
                active = grant
            }
            try {
                val permitted = { bound === service && grant.quick() && grant.systemReady() }
                val port = WindowAccess(service, trusted, permitted) { action ->
                    // No controller callbacks or system checks under the commit lock.
                    synchronized(this@PhoneTasks) {
                        val wanted = target.value
                        active === grant && bound === service && grant.quick() &&
                            (wanted == null || placement.value == wanted) && action()
                    }
                }
                PhoneRunner().run(port, trusted, steps, permitted, { box ->
                    val visible = point(grant, box)
                    if (!visible && !permitted()) throw CancellationException("Phone task is no longer permitted")
                    visible
                }, ::clear)
            } finally {
                synchronized(this@PhoneTasks) {
                    clear()
                    active = null
                }
            }
        }
    }
}
