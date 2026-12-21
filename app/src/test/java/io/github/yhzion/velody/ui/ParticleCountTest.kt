package io.github.yhzion.velody.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ParticleCountTest {
    @Test
    fun `unknown and none particle kinds spawn nothing`() {
        assertEquals(0, particleCount("none", 1.0, 1080f, 2400f))
        assertEquals(0, particleCount("lava", 1.0, 1080f, 2400f))
        assertEquals(0, particleCount("snow", 0.0, 1080f, 2400f))
        assertEquals(0, particleCount("snow", -1.0, 1080f, 2400f))
        assertEquals(0, particleCount("snow", 1.0, 0f, 2400f))
    }

    @Test
    fun `count scales with density at the reference screen area`() {
        assertEquals(160, particleCount("snow", 1.0, 1080f, 2400f))
        assertEquals(80, particleCount("snow", 0.5, 1080f, 2400f))
        assertEquals(190, particleCount("rain", 1.0, 1080f, 2400f))
        assertEquals(240, particleCount("storm", 1.0, 1080f, 2400f))
        assertEquals(180, particleCount("stars", 1.0, 1080f, 2400f))
        assertEquals(120, particleCount("confetti", 1.0, 1080f, 2400f))
        assertEquals(70, particleCount("leaves", 1.0, 1080f, 2400f))
        assertEquals(48, particleCount("fireflies", 1.0, 1080f, 2400f))
    }

    @Test
    fun `density and screen area are clamped and tiny density still spawns one`() {
        assertEquals(160, particleCount("snow", 2.0, 1080f, 2400f))
        assertEquals(400, particleCount("snow", 1.0, 2160f, 4800f))
        assertEquals(64, particleCount("snow", 1.0, 540f, 1200f))
        assertTrue(particleCount("snow", 0.0001, 1080f, 2400f) >= 1)
        assertEquals(0, particleCount("snow", 1.0, -10f, 2400f))
    }

    @Test
    fun `lightning flash alpha stays bounded and mostly dark`() {
        assertEquals(1f, lightningFlashAlpha(0f), 0.001f)
        assertTrue(lightningFlashAlpha(0.12f) > 0f)
        assertEquals(0f, lightningFlashAlpha(3f), 0.001f)
        assertEquals(0f, lightningFlashAlpha(-3f), 0.001f)
        for (i in 0..1000) {
            val a = lightningFlashAlpha(i * 0.0137f)
            assertTrue("alpha out of range at $i: $a", a in 0f..1f)
        }
    }
}
