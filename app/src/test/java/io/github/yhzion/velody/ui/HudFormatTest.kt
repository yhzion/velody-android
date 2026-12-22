package io.github.yhzion.velody.ui

import org.junit.Assert.assertEquals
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
        assertEquals("82% 충전 중", formatBattery(82, true))
        assertEquals("100%", formatBattery(150, false))
        assertEquals("0%", formatBattery(-5, false))
    }

    @Test
    fun `the strip steps aside for a camera in a corner and ignores one in the middle`() {
        assertEquals(0 to 151, stripMargins(1925, 2076, width = 2076, reach = 268))
        assertEquals(151 to 0, stripMargins(0, 151, width = 2076, reach = 268))
        assertEquals(0 to 0, stripMargins(500, 580, width = 1080, reach = 268))
        assertEquals("the unfolded camera on the folded width", 0 to 0, stripMargins(1925, 2076, width = 1080, reach = 268))
        assertEquals("no camera", 0 to 0, stripMargins(0, 0, width = 1080, reach = 268))
    }
}
