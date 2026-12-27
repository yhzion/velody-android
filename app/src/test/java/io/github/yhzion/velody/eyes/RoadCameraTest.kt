package io.github.yhzion.velody.eyes

import java.nio.ByteBuffer
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class RoadCameraTest {
    @Test
    fun `a frame is the length of its head, the head and the picture`() {
        val frame = eyeFrame(512.5f, 90, byteArrayOf(1, 2, 3))
        val length = ByteBuffer.wrap(frame).int
        val head = JSONObject(String(frame, 4, length))
        assertEquals(512.5, head.getDouble("focal"), 1e-9)
        assertEquals(90, head.getInt("turn"))
        assertArrayEquals(byteArrayOf(1, 2, 3), frame.copyOfRange(4 + length, frame.size))
    }

    @Test
    fun `the picture of the back camera is turned to stand upright however the phone is held`() {
        assertEquals("held upright", 90, uprightTurn(sensor = 90, display = 0))
        assertEquals("on its left side", 0, uprightTurn(sensor = 90, display = 90))
        assertEquals("on its right side", 180, uprightTurn(sensor = 90, display = 270))
    }

    @Test
    fun `the focal length in pixels comes from the lens and the part of the sensor the picture is cut from`() {
        assertEquals(480f, focalPixels(6f, sensorWidth = 8f, sensorHeight = 6f, width = 640, height = 480), 0.01f)
        assertEquals("a wider sensor is cut at its sides", 480f, focalPixels(6f, 10f, 6f, 640, 480), 0.01f)
        assertEquals("a wider picture uses all of its width", 480f, focalPixels(6f, 8f, 6f, 640, 360), 0.01f)
    }
}
