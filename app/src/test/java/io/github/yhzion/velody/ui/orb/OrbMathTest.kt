package io.github.yhzion.velody.ui.orb

import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class OrbMathTest {
    private fun maxRadius(f: OrbThreadField, inner: Boolean): Float {
        var m = 0f
        for (ring in 0 until ORB_THREAD_RINGS) {
            if ((ring >= ORB_OUTER_RINGS) != inner) continue
            val start = f.ringStarts[ring]
            for (s in 0 until f.ringSamples[ring]) {
                val i = start + s
                val x = f.xy[2 * i]
                val y = f.xy[2 * i + 1]
                m = max(m, sqrt(x * x + y * y))
            }
        }
        return m
    }

    @Test
    fun `weave uses 48 to 72 latitude curves split into outer and inner shells`() {
        assertEquals(48, ORB_OUTER_RINGS)
        assertEquals(16, ORB_INNER_RINGS)
        assertEquals(64, ORB_THREAD_RINGS)
        assertTrue(ORB_THREAD_RINGS in 48..72)
        val f = OrbThreadField()
        assertEquals(ORB_THREAD_RINGS, f.ringSamples.size)
        assertEquals(ORB_OUTER_RINGS, f.ringSamples.count { it == ORB_OUTER_SAMPLES })
        assertEquals(ORB_INNER_RINGS, f.ringSamples.count { it == ORB_INNER_SAMPLES })
        assertEquals(ORB_THREAD_RINGS, f.ringStarts.size)
    }

    @Test
    fun `idle threads stay on the unit sphere and span it vertically`() {
        val f = OrbThreadField()
        val zero = FloatArray(32)
        f.compute(0f, 0f, zero, 0f, zero)
        var maxR = 0f
        var minY = 10f
        var maxY = -10f
        for (i in 0 until f.totalPoints) {
            val x = f.xy[2 * i]
            val y = f.xy[2 * i + 1]
            val r = sqrt(x * x + y * y)
            assertTrue("point $i outside sphere: $r", r <= 1.02f)
            assertTrue("depth $i out of range", f.depth[i] in -1.01f..1.01f)
            maxR = max(maxR, r)
            minY = min(minY, y)
            maxY = max(maxY, y)
        }
        assertTrue(maxR > 0.85f)
        assertTrue(maxY - minY > 1.5f)
    }

    @Test
    fun `boss voice displaces outer threads and velody voice ripples inner threads`() {
        val f = OrbThreadField()
        val zero = FloatArray(32)
        val spike = FloatArray(32) { if (it == 4) 1f else 0f }
        f.compute(0f, 0f, zero, 0f, zero)
        val idleOuter = maxRadius(f, inner = false)
        val idleInner = maxRadius(f, inner = true)

        f.compute(0f, 1f, spike, 0f, zero)
        val bossOuter = maxRadius(f, inner = false)
        val bossInner = maxRadius(f, inner = true)
        assertTrue("boss voice should displace outer threads", bossOuter > idleOuter + 0.05f)
        assertEquals("inner threads stay calm while boss speaks", idleInner, bossInner, 1e-4f)

        f.compute(0f, 0f, zero, 1f, spike)
        val velodyInner = maxRadius(f, inner = true)
        val velodyOuter = maxRadius(f, inner = false)
        assertTrue("velody voice should ripple inner threads", velodyInner > idleInner + 0.02f)
        assertEquals("outer threads stay calm while velody speaks", idleOuter, velodyOuter, 1e-4f)
    }

    @Test
    fun `phase moves the weave shimmer`() {
        val f = OrbThreadField()
        val zero = FloatArray(32)
        f.compute(0f, 0f, zero, 0f, zero)
        val first = f.xy.copyOf()
        f.compute(1.1f, 0f, zero, 0f, zero)
        var diff = 0f
        for (i in first.indices) diff = max(diff, kotlin.math.abs(first[i] - f.xy[i]))
        assertTrue("phase should change thread points, diff=$diff", diff > 0.01f)
    }
}
