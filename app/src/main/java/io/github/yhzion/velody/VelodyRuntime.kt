package io.github.yhzion.velody

import android.content.Context
import androidx.annotation.VisibleForTesting
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceControllerApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow

/** Process-wide singleton voice controller. */
object VelodyRuntime {
    private val current = MutableStateFlow<VoiceControllerApi?>(null)
    internal val controllers: StateFlow<VoiceControllerApi?> = current

    internal var instance: VoiceControllerApi?
        get() = current.value
        @VisibleForTesting set(value) { current.value = value }

    fun controller(context: Context): VoiceControllerApi {
        instance?.let { return it }
        return synchronized(this) {
            instance ?: VoiceController(context.applicationContext).also { current.value = it }
        }
    }
}
