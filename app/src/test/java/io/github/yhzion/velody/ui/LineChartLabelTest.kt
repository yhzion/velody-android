package io.github.yhzion.velody.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class LineChartLabelTest {
    @Test
    fun `ends and range carry values so the chart reads without guessing`() {
        val points = listOf("01시" to -3.2, "06시" to -4.6, "12시" to 2.4)
        assertEquals(LineChartLabels("01시 -3°C", "최저 -5 · 최고 2", "12시 2°C"), lineChartLabels(points, "°C"))
    }

    @Test
    fun `decimals survive when the data is fractional and small`() {
        val points = listOf("월" to 0.25, "화" to 0.75)
        assertEquals(LineChartLabels("월 0.3", "최저 0.3 · 최고 0.8", "화 0.8"), lineChartLabels(points, null))
    }
}
