package io.github.yhzion.velody.cast

import android.content.Context
import android.media.AudioManager

/** Keep the original level until a successful restore, even across process death. */
internal class PhoneVolume(context: Context) {
    private val audio = context.getSystemService(AudioManager::class.java)
    private val saved = context.getSharedPreferences("cast_volume", Context.MODE_PRIVATE)
    private val stream = AudioManager.STREAM_MUSIC
    fun silence() {
        if (!saved.contains("original")) {
            check(saved.edit().putInt("original", audio.getStreamVolume(stream)).commit())
        }
        if (audio.getStreamVolume(stream) != 0) audio.setStreamVolume(stream, 0, 0)
        check(audio.getStreamVolume(stream) == 0)
    }

    fun restore() {
        val level = saved.getInt("original", -1)
        if (level < 0) return
        audio.setStreamVolume(stream, level, 0)
        if (audio.getStreamVolume(stream) == level) saved.edit().remove("original").commit()
    }
}
