package io.github.yhzion.velody.ui.orb

import kotlin.math.PI
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class OrbMathTest {
    private val twoPi = 2f * PI.toFloat()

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
        f.compute(0f, 0f, zero, 0f, zero, OrbSilhouette.SPHERE, 0f)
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
        f.compute(0f, 0f, zero, 0f, zero, OrbSilhouette.SPHERE, 0f)
        val idleOuter = maxRadius(f, inner = false)
        val idleInner = maxRadius(f, inner = true)

        f.compute(0f, 1f, spike, 0f, zero, OrbSilhouette.SPHERE, 0f)
        val bossOuter = maxRadius(f, inner = false)
        val bossInner = maxRadius(f, inner = true)
        assertTrue("boss voice should displace outer threads", bossOuter > idleOuter + 0.05f)
        assertEquals("inner threads stay calm while boss speaks", idleInner, bossInner, 1e-4f)

        f.compute(0f, 0f, zero, 1f, spike, OrbSilhouette.SPHERE, 0f)
        val velodyInner = maxRadius(f, inner = true)
        val velodyOuter = maxRadius(f, inner = false)
        assertTrue("velody voice should ripple inner threads", velodyInner > idleInner + 0.02f)
        assertEquals("outer threads stay calm while velody speaks", idleOuter, velodyOuter, 1e-4f)
    }

    @Test
    fun `phase moves the weave shimmer`() {
        val f = OrbThreadField()
        val zero = FloatArray(32)
        f.compute(0f, 0f, zero, 0f, zero, OrbSilhouette.SPHERE, 0f)
        val first = f.xy.copyOf()
        f.compute(1.1f, 0f, zero, 0f, zero, OrbSilhouette.SPHERE, 0f)
        var diff = 0f
        for (i in first.indices) diff = max(diff, kotlin.math.abs(first[i] - f.xy[i]))
        assertTrue("phase should change thread points, diff=$diff", diff > 0.01f)
    }

    @Test
    fun `morph weight eases in holds and eases out`() {
        assertEquals(0f, morphWeight(-0.2f), 1e-4f)
        assertEquals(0f, morphWeight(0f), 1e-4f)
        assertTrue(morphWeight(0.4f) in 0.4f..0.6f)
        assertEquals(1f, morphWeight(0.8f), 1e-4f)
        assertEquals(1f, morphWeight(1.4f), 1e-4f)
        assertEquals(1f, morphWeight(2.0f), 1e-4f)
        assertTrue(morphWeight(2.5f) in 0.4f..0.6f)
        assertEquals(0f, morphWeight(3.0f), 1e-4f)
        assertEquals(0f, morphWeight(8f), 1e-4f)
        assertEquals(morphWeight(0.4f), morphWeight(2.5f), 1e-3f)
    }

    @Test
    fun `silhouette radius is one for sphere and snowman has head body and waist`() {
        for (i in 0..24) {
            assertEquals(1f, silhouetteRadius(OrbSilhouette.SPHERE, i * twoPi / 24f), 1e-5f)
        }
        val top = silhouetteRadius(OrbSilhouette.SNOWMAN, -PI.toFloat() / 2f)
        val bottom = silhouetteRadius(OrbSilhouette.SNOWMAN, PI.toFloat() / 2f)
        assertTrue("snowman body should be wider than head: top=$top bottom=$bottom", bottom > top)
        assertTrue(top in 0.82f..0.95f)
        assertTrue(bottom in 0.92f..1.05f)
        var waist = 10f
        for (i in 0..90) {
            val theta = -PI.toFloat() / 2f + i / 90f * PI.toFloat() / 2f
            waist = min(waist, silhouetteRadius(OrbSilhouette.SNOWMAN, theta))
        }
        assertTrue("snowman should have a waist, min=$waist", waist < top - 0.2f)
    }

    @Test
    fun `droplet silhouette is fuller at the bottom than the top`() {
        val top = silhouetteRadius(OrbSilhouette.DROPLET, -PI.toFloat() / 2f)
        val bottom = silhouetteRadius(OrbSilhouette.DROPLET, PI.toFloat() / 2f)
        assertTrue(bottom > top + 0.15f)
        assertTrue(top > 0.8f)
        assertTrue(bottom < 1.3f)
    }

    @Test
    fun `silhouette morph pulls the outer weave toward snowman proportions`() {
        val f = OrbThreadField()
        val zero = FloatArray(32)
        f.compute(0f, 0f, zero, 0f, zero, OrbSilhouette.SPHERE, 0f)
        var sphereTop = 10f
        var sphereBottom = -10f
        for (ring in 0 until ORB_OUTER_RINGS) {
            val start = f.ringStarts[ring]
            for (s in 0 until f.ringSamples[ring]) {
                val y = f.xy[2 * (start + s) + 1]
                sphereTop = min(sphereTop, y)
                sphereBottom = max(sphereBottom, y)
            }
        }
        f.compute(0f, 0f, zero, 0f, zero, OrbSilhouette.SNOWMAN, 1f)
        var morphedTop = 10f
        var morphedBottom = -10f
        for (ring in 0 until ORB_OUTER_RINGS) {
            val start = f.ringStarts[ring]
            for (s in 0 until f.ringSamples[ring]) {
                val y = f.xy[2 * (start + s) + 1]
                morphedTop = min(morphedTop, y)
                morphedBottom = max(morphedBottom, y)
            }
        }
        val sphereRatio = -sphereTop / sphereBottom
        val morphedRatio = -morphedTop / morphedBottom
        assertTrue("snowman should be bottom-heavy: $morphedRatio vs $sphereRatio", morphedRatio < sphereRatio - 0.04f)
        assertTrue("morph must visibly change threads", kotlin.math.abs(morphedTop - sphereTop) > 0.03f)
    }

    @Test
    fun `theme maps to silhouette`() {
        assertEquals(OrbSilhouette.SPHERE, silhouetteFor("default", "none"))
        assertEquals(OrbSilhouette.SNOWMAN, silhouetteFor("christmas", "none"))
        assertEquals(OrbSilhouette.SNOWMAN, silhouetteFor("default", "santa_hat"))
        assertEquals(OrbSilhouette.DROPLET, silhouetteFor("rain", "none"))
        assertEquals(OrbSilhouette.DROPLET, silhouetteFor("storm", "none"))
        assertEquals(OrbSilhouette.SPHERE, silhouetteFor("snow", "none"))
        assertEquals(OrbSilhouette.SPHERE, silhouetteFor("night", "none"))
    }
}
