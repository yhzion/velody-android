package io.github.yhzion.velody.cast

import android.content.Context
import android.media.AudioManager
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class PhoneVolumeTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val audio = context.getSystemService(AudioManager::class.java)
    private val volume = PhoneVolume(context)
    private var level: Int
        get() = audio.getStreamVolume(AudioManager.STREAM_MUSIC)
        set(value) = audio.setStreamVolume(AudioManager.STREAM_MUSIC, value, 0)

    @Test fun leaveAnUnrelatedLevelAlone() {
        level = 6
        volume.restore()
        assertEquals(6, level)
    }

    @Test fun muteAndRestore() {
        level = 7
        volume.silence()
        assertEquals(0, level)
        volume.restore()
        assertEquals(7, level)
    }

    @Test fun repeatedLeaseKeepsOriginal() {
        level = 7
        volume.silence()
        volume.silence()
        volume.restore()
        assertEquals(7, level)
    }

    @Test fun processRestartRestoresOnlyOnce() {
        level = 6
        volume.silence()
        PhoneVolume(context).restore()
        assertEquals(6, level)
        level = 4
        PhoneVolume(context).restore()
        assertEquals(4, level)
    }

    @Test fun heartbeatRepairsVolumeKey() {
        level = 7
        volume.silence()
        level = 3
        volume.silence()
        assertEquals(0, level)
        volume.restore()
        assertEquals(7, level)
    }
}
