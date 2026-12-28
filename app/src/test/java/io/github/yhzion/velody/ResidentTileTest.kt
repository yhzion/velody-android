package io.github.yhzion.velody

import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ResidentTileTest {
    @Test
    fun `even a stale tile can only stop an existing session`() {
        val original = VelodyRuntime.instance
        try {
            val tile = ResidentTile()
            val controller = object : PreviewVoiceController(UiState(resident = true)) {
                override fun startResident() {
                    error("A tile cannot start the microphone")
                }
            }
            VelodyRuntime.instance = controller
            tile.onClick()
            assertFalse(controller.ui.value.powered)
            tile.onClick()
            assertFalse(controller.ui.value.powered)

            VelodyRuntime.instance = null
            tile.onClick()
            assertNull(VelodyRuntime.instance)
        } finally {
            VelodyRuntime.instance = original
        }
    }
}
