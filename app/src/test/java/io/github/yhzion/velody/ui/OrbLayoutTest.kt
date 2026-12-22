package io.github.yhzion.velody.ui

import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class OrbLayoutTest {
    @Test
    fun `orb is centered and large when no cards are present`() {
        val layout = orbLayout(1080f, 2400f, 0f)
        assertEquals(540f, layout.centerX, 0.01f)
        assertEquals(2400f * 0.45f, layout.centerY, 0.01f)
        assertEquals(1080f * 0.21f, layout.radius, 0.01f)
    }

    @Test
    fun `orb glides up and shrinks when cards are present`() {
        val idle = orbLayout(1080f, 2400f, 0f)
        val cards = orbLayout(1080f, 2400f, 1f)
        assertEquals(idle.centerX, cards.centerX, 0.01f)
        assertTrue("orb should move up", cards.centerY < idle.centerY)
        assertTrue("orb should shrink", cards.radius < idle.radius)
        assertEquals(2400f * 0.16f, cards.centerY, 0.01f)
        assertEquals(1080f * 0.11f, cards.radius, 0.01f)
    }

    @Test
    fun `fraction interpolates linearly and clamps`() {
        val idle = orbLayout(1080f, 2400f, 0f)
        val cards = orbLayout(1080f, 2400f, 1f)
        val half = orbLayout(1080f, 2400f, 0.5f)
        assertEquals((idle.centerY + cards.centerY) / 2f, half.centerY, 0.01f)
        assertEquals((idle.radius + cards.radius) / 2f, half.radius, 0.01f)
        assertEquals(cards, orbLayout(1080f, 2400f, 5f))
        assertEquals(idle, orbLayout(1080f, 2400f, -3f))
    }

    @Test
    fun `orb stays on screen in compact layout and handles empty size`() {
        val compact = orbLayout(1080f, 2400f, 1f)
        assertTrue(compact.centerY - compact.radius > 0f)
        assertEquals(OrbLayout(0f, 0f, 0f), orbLayout(0f, 2400f, 0f))
        assertEquals(OrbLayout(0f, 0f, 0f), orbLayout(1080f, 0f, 1f))
    }

    @Test
    fun `bottom reserve leaves room only for lyrics, not a song card`() {
        assertEquals(14.dp, musicBottomReserveDp(hasLyrics = false))
        assertEquals(LYRIC_STAGE_HEIGHT + 24.dp, musicBottomReserveDp(hasLyrics = true))
    }
}
