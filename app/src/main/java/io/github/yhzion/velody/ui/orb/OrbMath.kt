package io.github.yhzion.velody.ui.orb

import kotlin.math.PI
import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.sin
import kotlin.math.sqrt

/** Number of outer latitude rings that carry the weave shell. */
const val ORB_OUTER_RINGS = 48

/** Number of inner latitude rings that ripple with Velody's voice. */
const val ORB_INNER_RINGS = 16

/** Total latitude curves woven into the sphere. */
const val ORB_THREAD_RINGS = ORB_OUTER_RINGS + ORB_INNER_RINGS

/** Samples along each outer ring. */
const val ORB_OUTER_SAMPLES = 24

/** Samples along each inner ring. */
const val ORB_INNER_SAMPLES = 16

/** Voice wave bins. */
const val ORB_WAVE_BINS = 32

/** Radius of the inner ripple shell relative to the sphere. */
const val ORB_INNER_RADIUS = 0.62f

/** Fixed viewing tilt of the sphere around X (radians). */
const val ORB_TILT = 0.36f

private const val TWO_PI = 2f * PI.toFloat()
private const val MORPH_IN = 0.8f
private const val MORPH_HOLD = 1.2f
private const val MORPH_OUT = 1.0f
private const val MORPH_TOTAL = MORPH_IN + MORPH_HOLD + MORPH_OUT

/** Outline silhouettes the orb can morph into. */
enum class OrbSilhouette { SPHERE, SNOWMAN, DROPLET }

/** Maps a scene theme and decoration to the silhouette it morphs into. */
fun silhouetteFor(theme: String, decoration: String): OrbSilhouette = when {
    theme == "christmas" || decoration == "santa_hat" -> OrbSilhouette.SNOWMAN
    theme == "rain" || theme == "storm" -> OrbSilhouette.DROPLET
    else -> OrbSilhouette.SPHERE
}

/**
 * Radial outline factor (1 = sphere) at [theta] for the given [silhouette].
 * The snowman is the radial union of a small head circle and a larger body circle.
 */
fun silhouetteRadius(silhouette: OrbSilhouette, theta: Float): Float = when (silhouette) {
    OrbSilhouette.SPHERE -> 1f
    OrbSilhouette.DROPLET -> 1f + 0.14f * sin(theta) - 0.07f * cos(2f * theta)
    OrbSilhouette.SNOWMAN -> {
        val s = sin(theta)
        val c = cos(theta)
        val head = rayCircle(s, c, -0.48f, 0.42f)
        val body = rayCircle(s, c, 0.28f, 0.70f)
        max(head, body)
    }
}

private fun rayCircle(s: Float, c: Float, cy: Float, rho: Float): Float {
    val disc = rho * rho - cy * cy * c * c
    if (disc <= 0f) return 0f
    return cy * s + sqrt(disc)
}

/**
 * Morph weight over time since a theme change: eases in over 0.8 s, holds for 1.2 s,
 * eases back to the sphere over 1.0 s. Returns 0..1.
 */
fun morphWeight(elapsed: Float): Float {
    if (elapsed <= 0f || elapsed >= MORPH_TOTAL) return 0f
    val raw = when {
        elapsed < MORPH_IN -> elapsed / MORPH_IN
        elapsed < MORPH_IN + MORPH_HOLD -> 1f
        else -> 1f - (elapsed - MORPH_IN - MORPH_HOLD) / MORPH_OUT
    }.coerceIn(0f, 1f)
    return raw * raw * (3f - 2f * raw)
}

/**
 * Pure geometry and per-frame displacement for the woven sphere.
 * Base 3D points are precomputed once; [compute] writes into reused [xy] and [depth] arrays.
 */
class OrbThreadField {
    val ringStarts: IntArray = IntArray(ORB_THREAD_RINGS)
    val ringSamples: IntArray = IntArray(ORB_THREAD_RINGS)
    val totalPoints: Int
    val xy: FloatArray
    val depth: FloatArray

    private val baseX: FloatArray
    private val baseY: FloatArray
    private val baseZ: FloatArray
    private val ringLat: FloatArray = FloatArray(ORB_THREAD_RINGS)

    init {
        var cursor = 0
        for (ring in 0 until ORB_THREAD_RINGS) {
            val inner = ring >= ORB_OUTER_RINGS
            val samples = if (inner) ORB_INNER_SAMPLES else ORB_OUTER_SAMPLES
            val local = if (inner) ring - ORB_OUTER_RINGS else ring
            val count = if (inner) ORB_INNER_RINGS else ORB_OUTER_RINGS
            val maxLat = if (inner) 64f else 78f
            val latDeg = if (count <= 1) 0f else -maxLat + 2f * maxLat * local / (count - 1)
            val lat = latDeg * PI.toFloat() / 180f
            ringStarts[ring] = cursor
            ringSamples[ring] = samples
            ringLat[ring] = lat
            cursor += samples
        }
        totalPoints = cursor
        xy = FloatArray(totalPoints * 2)
        depth = FloatArray(totalPoints)
        baseX = FloatArray(totalPoints)
        baseY = FloatArray(totalPoints)
        baseZ = FloatArray(totalPoints)
        for (ring in 0 until ORB_THREAD_RINGS) {
            val lat = ringLat[ring]
            val cosLat = cos(lat)
            val sinLat = sin(lat)
            val samples = ringSamples[ring]
            val start = ringStarts[ring]
            for (s in 0 until samples) {
                val lon = s.toFloat() / samples * TWO_PI
                val i = start + s
                baseX[i] = cosLat * cos(lon)
                baseY[i] = sinLat
                baseZ[i] = cosLat * sin(lon)
            }
        }
    }

    /**
     * Projects and displaces every thread point for the given [phase] (seconds), voice levels and
     * wave bins. [silhouette] with [morphWeight] scales the outer weave outline. Writes into [xy]
     * (x,y pairs) and [depth] (z for front/back shading) without allocating.
     */
    fun compute(
        phase: Float,
        micLevel: Float,
        micWave: FloatArray,
        voiceLevel: Float,
        voiceWave: FloatArray,
        silhouette: OrbSilhouette,
        morphWeight: Float,
    ) {
        val mic = micLevel.coerceIn(0f, 1f)
        val voice = voiceLevel.coerceIn(0f, 1f)
        val weight = morphWeight.coerceIn(0f, 1f)
        val spin = phase * 0.35f
        val cosS = cos(spin)
        val sinS = sin(spin)
        val cosT = cos(ORB_TILT)
        val sinT = sin(ORB_TILT)
        for (ring in 0 until ORB_THREAD_RINGS) {
            val inner = ring >= ORB_OUTER_RINGS
            val samples = ringSamples[ring]
            val start = ringStarts[ring]
            val lat = ringLat[ring]
            for (s in 0 until samples) {
                val i = start + s
                val x0 = baseX[i]
                val y0 = baseY[i]
                val z0 = baseZ[i]
                val x1 = x0 * cosS + z0 * sinS
                val z1 = -x0 * sinS + z0 * cosS
                val y2 = y0 * cosT - z1 * sinT
                val z2 = y0 * sinT + z1 * cosT
                val bin = s * ORB_WAVE_BINS / samples
                val wave = (if (inner) voiceWave else micWave).getOrElse(bin) { 0f }.coerceIn(0f, 1f)
                var scale: Float
                if (inner) {
                    val ripple = 0.78f + 0.22f * sin(phase * 2.4f + s * 0.8f)
                    val shimmer = 0.010f * sin(phase * 0.9f + lat * 2.2f + s * 0.6f)
                    scale = ORB_INNER_RADIUS * (1f + voice * (0.08f + 0.42f * wave) * ripple + shimmer)
                } else {
                    val shimmer = 0.006f * sin(phase * 0.8f + lat * 1.7f + s * 0.35f)
                    scale = 1f + mic * (0.05f + 0.34f * wave) + shimmer
                    if (weight > 0f) {
                        val theta = atan2(y2, x1)
                        scale *= 1f + weight * (silhouetteRadius(silhouette, theta) - 1f)
                    }
                }
                xy[2 * i] = x1 * scale
                xy[2 * i + 1] = y2 * scale
                depth[i] = z2
            }
        }
    }
}
