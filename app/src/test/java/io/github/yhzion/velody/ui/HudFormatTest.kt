package io.github.yhzion.velody.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class HudFormatTest {
    @Test
    fun `clock formats as zero padded 24 hour time`() {
        assertEquals("09:05", formatClock(9, 5))
        assertEquals("00:00", formatClock(0, 0))
        assertEquals("23:59", formatClock(23, 59))
        assertEquals("00:00", formatClock(24, 60))
        assertEquals("23:03", formatClock(-1, 3))
    }

    @Test
    fun `battery text clamps percent and marks charging`() {
        assertEquals("82%", formatBattery(82, false))
        assertEquals("충전 중 82%", formatBattery(82, true))
        assertEquals("100%", formatBattery(150, false))
        assertEquals("0%", formatBattery(-5, false))
    }

    @Test
    fun `caption fades out after hold and fade window`() {
        assertEquals(1f, captionAlpha(0L, 6000L, 1200L), 0.0001f)
        assertEquals(1f, captionAlpha(6000L, 6000L, 1200L), 0.0001f)
        assertEquals(0.5f, captionAlpha(6600L, 6000L, 1200L), 0.0001f)
        assertEquals(0f, captionAlpha(7200L, 6000L, 1200L), 0.0001f)
        assertEquals(0f, captionAlpha(99_000L, 6000L, 1200L), 0.0001f)
        assertEquals(1f, captionAlpha(-10L, 6000L, 1200L), 0.0001f)
        assertEquals(0f, captionAlpha(150L, 100L, 0L), 0.0001f)
    }

    @Test
    fun `track duration formats as minutes and seconds`() {
        assertEquals("0:00", formatDurationMs(0L))
        assertEquals("0:00", formatDurationMs(-500L))
        assertEquals("0:07", formatDurationMs(7_000L))
        assertEquals("1:05", formatDurationMs(65_000L))
        assertEquals("3:20", formatDurationMs(200_000L))
    }

    @Test
    fun `rolling assistant tail keeps the newest text within the limit`() {
        assertEquals("짧은 문장", rollingTail("짧은 문장", 20))
        assertEquals("…마바사", rollingTail("가나다라마바사", 4))
        assertEquals("", rollingTail("anything", 0))
        assertTrue(rollingTail("가나다라마바사", 4).length <= 4)
    }
}
