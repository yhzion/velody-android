package io.github.yhzion.velody.ui

import java.time.LocalDateTime
import org.junit.Assert.assertEquals
import org.junit.Test

class HudFormatTest {
    @Test
    fun `clock is one line of 24 hours that rolls the day at midnight and keeps its width`() {
        assertEquals("2026.12.26(Sat) 00:09", formatClock(LocalDateTime.of(2026, 12, 26, 0, 9)))
        val night = LocalDateTime.of(2026, 12, 31, 23, 59, 59)
        assertEquals("2026.12.31(Thu) 23:59", formatClock(night))
        assertEquals("2027.01.01(Fri) 00:00", formatClock(night.plusSeconds(1)))
        assertEquals("2027.01.03(Sun) 09:05", formatClock(LocalDateTime.of(2027, 1, 3, 9, 5)))
    }

    @Test
    fun `battery text clamps percent and marks charging`() {
        assertEquals("82%", formatBattery(82, false))
        assertEquals("82% charging", formatBattery(82, true))
        assertEquals("100%", formatBattery(150, false))
        assertEquals("0%", formatBattery(-5, false))
    }

    @Test
    fun `the strip steps aside for a camera in a corner and ignores one in the middle`() {
        assertEquals(0 to 151, stripMargins(1925, 2076, width = 2076, reach = 268))
        assertEquals(151 to 0, stripMargins(0, 151, width = 2076, reach = 268))
        assertEquals(0 to 0, stripMargins(500, 580, width = 1080, reach = 268))
        assertEquals("the unfolded camera on the folded width", 0 to 0, stripMargins(1925, 2076, width = 1080, reach = 268))
        assertEquals("the folded screen shown at 320 dp", 0 to 0, stripMargins(500, 580, width = 1080, reach = 371))
        assertEquals("no camera", 0 to 0, stripMargins(0, 0, width = 1080, reach = 268))
    }
}
