package io.github.yhzion.velody

import android.content.Context
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.VoiceControllerApi

/** Process-wide singleton voice controller. */
object VelodyRuntime {
    @Volatile
    private var instance: VoiceControllerApi? = null

    fun controller(context: Context): VoiceControllerApi {
        instance?.let { return it }
        return synchronized(this) {
            instance ?: VoiceController(context.applicationContext).also { instance = it }
        }
    }
}
