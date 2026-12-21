package io.github.yhzion.velody.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ChartInterpolationTest {
    @Test
    fun `bar values grow linearly from zero to full value`() {
        val values = listOf(10.0, 20.0, 5.0)
        assertEquals(listOf(0.0, 0.0, 0.0), interpolateValues(values, 0f))
        assertEquals(listOf(5.0, 10.0, 2.5), interpolateValues(values, 0.5f))
        assertEquals(values, interpolateValues(values, 1f))
        assertEquals(values, interpolateValues(values, 2f))
        assertEquals(listOf(0.0, 0.0, 0.0), interpolateValues(values, -1f))
        assertEquals(emptyList<Double>(), interpolateValues(emptyList(), 1f))
    }

    @Test
    fun `line chart maps min to bottom and max to top`() {
        val points = lineChartPoints(listOf(0.0, 10.0), 1f, width = 100f, height = 50f)
        assertEquals(2, points.size)
        assertEquals(0f, points[0].first, 0.001f)
        assertEquals(50f, points[0].second, 0.001f)
        assertEquals(100f, points[1].first, 0.001f)
        assertEquals(0f, points[1].second, 0.001f)

        val padded = lineChartPoints(listOf(0.0, 10.0), 1f, width = 100f, height = 50f, padding = 10f)
        assertEquals(10f, padded[0].first, 0.001f)
        assertEquals(40f, padded[0].second, 0.001f)
        assertEquals(90f, padded[1].first, 0.001f)
        assertEquals(10f, padded[1].second, 0.001f)
    }

    @Test
    fun `line chart draws its path progressively`() {
        assertTrue(lineChartPoints(emptyList(), 1f, 100f, 100f).isEmpty())
        assertTrue(lineChartPoints(listOf(1.0, 2.0), 0f, 100f, 100f).isEmpty())
        assertTrue(lineChartPoints(listOf(1.0, 2.0), 0.5f, 0f, 100f).isEmpty())

        val half = lineChartPoints(listOf(0.0, 10.0, 0.0), 0.5f, width = 100f, height = 100f)
        assertEquals(2, half.size)
        assertEquals(0f, half[0].first, 0.001f)
        assertEquals(100f, half[0].second, 0.001f)
        assertEquals(50f, half[1].first, 0.001f)
        assertEquals(0f, half[1].second, 0.001f)

        val partial = lineChartPoints(listOf(0.0, 10.0, 0.0), 0.25f, width = 100f, height = 100f)
        assertEquals(2, partial.size)
        assertEquals(25f, partial[1].first, 0.001f)
        assertEquals(50f, partial[1].second, 0.001f)
    }

    @Test
    fun `line chart handles flat data and single point`() {
        val flat = lineChartPoints(listOf(5.0, 5.0), 1f, 100f, 100f)
        assertEquals(2, flat.size)
        assertEquals(50f, flat[0].second, 0.001f)
        assertEquals(50f, flat[1].second, 0.001f)

        val single = lineChartPoints(listOf(7.0), 1f, 100f, 60f)
        assertEquals(1, single.size)
        assertEquals(50f, single[0].first, 0.001f)
        assertEquals(30f, single[0].second, 0.001f)
    }

    @Test
    fun `metric numbers count up from zero to the final text`() {
        assertEquals("1,234", countUpDisplay("1,234", 1f))
        assertEquals("0", countUpDisplay("1,234", 0f))
        assertEquals("617", countUpDisplay("1,234", 0.5f))
        assertEquals("1,500", countUpDisplay("2,000", 0.75f))
        assertEquals("1.8", countUpDisplay("3.5", 0.5f))
        assertEquals("6%", countUpDisplay("12%", 0.5f))
        assertEquals("-20", countUpDisplay("-40", 0.5f))
        assertEquals("₩500", countUpDisplay("₩2,000", 0.25f))
        assertEquals("맑음", countUpDisplay("맑음", 0.5f))
        assertEquals("1,234", countUpDisplay("1,234", 4f))
    }
}
