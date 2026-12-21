package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.Block
import org.junit.Assert.assertEquals
import org.junit.Test

class BlockRowsTest {
    private val m = Block.Metric("기온", "-3", "°C")
    private val t = Block.Text("맑음")

    @Test
    fun `consecutive metrics share rows so charts stay on screen`() {
        assertEquals(listOf(listOf(0, 1), listOf(2, 3), listOf(4)), blockRows(listOf(m, m, m, m, t), 2))
    }

    @Test
    fun `a lone metric and non-metric blocks keep their own rows in order`() {
        assertEquals(listOf(listOf(0), listOf(1, 2), listOf(3), listOf(4)), blockRows(listOf(t, m, m, m, t), 2))
    }

    @Test
    fun `wide screens fit more metrics per row`() {
        assertEquals(listOf(listOf(0, 1, 2, 3)), blockRows(listOf(m, m, m, m), 4))
        assertEquals(emptyList<List<Int>>(), blockRows(emptyList(), 2))
    }
}
