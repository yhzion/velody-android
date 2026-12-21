package io.github.yhzion.velody.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class RevealTimelineTest {
    @Test
    fun `block i becomes visible at t greater than or equal to i times stagger`() {
        assertEquals(0, visibleBlockCount(0, 1000L, 280L))
        assertEquals(0, visibleBlockCount(4, -1L, 280L))
        assertEquals(1, visibleBlockCount(4, 0L, 280L))
        assertEquals(1, visibleBlockCount(4, 279L, 280L))
        assertEquals(2, visibleBlockCount(4, 280L, 280L))
        assertEquals(3, visibleBlockCount(4, 560L, 280L))
        assertEquals(4, visibleBlockCount(4, 840L, 280L))
        assertEquals(4, visibleBlockCount(4, 100_000L, 280L))
    }

    @Test
    fun `block reveal fraction ramps from zero to one over duration`() {
        assertEquals(0f, blockRevealFraction(0, 0L, 280L, 520L), 0.0001f)
        assertEquals(0f, blockRevealFraction(1, 100L, 280L, 520L), 0.0001f)
        assertEquals(0f, blockRevealFraction(1, 280L, 280L, 520L), 0.0001f)
        assertEquals(0.5f, blockRevealFraction(1, 540L, 280L, 520L), 0.0001f)
        assertEquals(1f, blockRevealFraction(1, 800L, 280L, 520L), 0.0001f)
        assertEquals(1f, blockRevealFraction(1, 10_000L, 280L, 520L), 0.0001f)
        assertEquals(0f, blockRevealFraction(-1, 1000L, 280L, 520L), 0.0001f)
    }

    @Test
    fun `total reveal covers all blocks including the last duration`() {
        assertEquals(0L, totalRevealMs(0, 280L, 520L))
        assertEquals(520L, totalRevealMs(1, 280L, 520L))
        assertEquals(1360L, totalRevealMs(4, 280L, 520L))
    }

    @Test
    fun `list items cascade one after another`() {
        // item 0 starts at 0, item 1 at 90, item 2 at 180
        assertEquals(0.3125f, listItemRevealFraction(0, 100L, 90L, 320L), 0.0001f)
        assertEquals(0.03125f, listItemRevealFraction(1, 100L, 90L, 320L), 0.0001f)
        assertEquals(0f, listItemRevealFraction(2, 100L, 90L, 320L), 0.0001f)
        assertEquals(1f, listItemRevealFraction(2, 180L + 400L, 90L, 320L), 0.0001f)
        assertTrue(listItemRevealFraction(1, 100L, 90L, 320L) < listItemRevealFraction(0, 100L, 90L, 320L))
    }
}
