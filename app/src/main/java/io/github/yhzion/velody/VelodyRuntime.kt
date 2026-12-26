package io.github.yhzion.velody

import android.content.Context
import androidx.annotation.VisibleForTesting
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceControllerApi

/** Process-wide singleton voice controller. */
object VelodyRuntime {
    @Volatile
    @VisibleForTesting
    internal var instance: VoiceControllerApi? = null

    fun controller(context: Context): VoiceControllerApi {
        instance?.let { return it }
        return synchronized(this) {
            instance ?: run {
                runCatching { io.github.yhzion.velody.cast.PhoneVolume(context.applicationContext).restore() }
                VoiceController(context.applicationContext).also { instance = it }
            }
        }
    }
}
