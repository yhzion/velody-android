package io.github.yhzion.velody.voice

import io.github.yhzion.velody.voice.OwnVoice.Lesson.Heard
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.PI
import kotlin.math.roundToInt
import kotlin.math.sin

class OwnVoiceTest {
    // Synthetic two-formant sweeps. [speed] and [shift] are what differs between two calls of one person.
    private fun phrase(vararg tones: Int, speed: Double = 1.0, shift: Int = 0): ShortArray {
        val length = (9 * 480 * speed).roundToInt()
        return ShortArray(tones.size * length) { n ->
            val f = tones[n / length] + shift
            val u = (n % length).toDouble() / length
            val t = 2 * PI * (n % length) / 24_000
            ((0.25 + 0.75 * sin(PI * u)) * (8500 * sin(t * (f - 60 + 70 * u)) + 3900 * sin(t * (1.7 * f + 270 - 50 * u)))).roundToInt().toShort()
        }
    }

    private fun mine(speed: Double = 1.0, shift: Int = 0) = phrase(2100, 620, 2600, 480, 1900, speed = speed, shift = shift)
    private val builtIn = phrase(410, 1410, 760, 1770, 550, 1110)
    private val near = phrase(410, 1410, 2250, 1770, 550, 1110)
    private val another = phrase(900, 3000, 450, 2700, 1300)
    private val pause = ShortArray(24_000)

    private fun detector() = WakeDetector(listOf(builtIn), listOf(near))

    private fun OwnVoice.Lesson.say(clip: ShortArray): List<Heard> = read(pause + clip + pause)

    private fun OwnVoice.Lesson.read(pcm: ShortArray): List<Heard> =
        pcm.indices.step(2400).mapNotNull { hear(pcm.copyOfRange(it, minOf(it + 2400, pcm.size)), minOf(2400, pcm.size - it)) }

    private fun WakeDetector.hears(clip: ShortArray): Boolean {
        reset()
        val pcm = pause + clip + pause
        return accept(pcm, pcm.size)
    }

    private fun taught(): OwnVoice {
        val lesson = OwnVoice.Lesson(detector())
        for ((i, call) in listOf(mine(), mine(1.1), mine(0.95, 15), mine(1.05, -15)).withIndex()) {
            assertEquals(listOf(Heard.GOOD), lesson.say(call))
            assertEquals(i + 1, lesson.count)
        }
        assertEquals(listOf(Heard.DONE), lesson.say(mine(1.0, 10)))
        return lesson.result()
    }

    @Test
    fun aTaughtCallWakesBesideTheBuiltInOneAndNothingElseDoes() {
        val detector = detector()
        assertFalse(detector.hears(mine(1.02, 5)))
        detector.own = taught()
        assertTrue(detector.hears(mine(1.02, 5)))
        assertTrue("the built-in call still counts", detector.hears(builtIn))
        assertFalse(detector.hears(near))
        assertFalse(detector.hears(another))
        detector.own = null
        assertFalse(detector.hears(mine(1.02, 5)))
    }

    @Test
    fun whatIsStoredKnowsTheSameCallsAndNothingBrokenIsRead() {
        val voice = taught()
        val bytes = voice.toBytes()
        val read = OwnVoice.read(bytes)
        assertEquals(voice.limit, read.limit, 0f)
        assertEquals(OwnVoice.CALLS, read.calls.size)
        voice.calls.zip(read.calls).forEach { (a, b) -> assertArrayEquals(a, b) }
        assertTrue(detector().also { it.own = read }.hears(mine(1.02, 5)))
        // A second of sound is 48,000 bytes: five calls as features are far less than one of them.
        assertTrue("${bytes.size}", bytes.size < 5 * 100 * WakeDetector.DIM)
        for (broken in listOf(ByteArray(0), bytes.copyOf(3), bytes.copyOf(bytes.size - 1), bytes + 0, bytes.clone().also { it[0] = 1 },
            bytes.clone().also { it[4] = 5 }, bytes.clone().also { it[4] = -1 })) {
            assertThrows(IllegalArgumentException::class.java) { OwnVoice.read(broken) }
        }
    }

    @Test
    fun aDifferentPhraseDoesNotCountAndThreeInARowStartOver() {
        val lesson = OwnVoice.Lesson(detector())
        assertEquals(listOf(Heard.GOOD), lesson.say(another)) // the first one is taken as it is
        assertEquals(listOf(Heard.DIFFERENT), lesson.say(mine()))
        assertEquals(listOf(Heard.GOOD), lesson.say(another))
        repeat(2) { assertEquals(listOf(Heard.DIFFERENT), lesson.say(mine())) }
        assertEquals(2, lesson.count)
        assertEquals(listOf(Heard.DIFFERENT), lesson.say(mine()))
        assertEquals("the first ones were the odd ones out", 0, lesson.count)
        assertEquals(listOf(Heard.GOOD), lesson.say(mine()))
        assertThrows(IllegalStateException::class.java) { lesson.result() }
    }

    @Test
    fun steadyNoiseFromTheStartIsNoCallAndHidesNone() {
        val random = java.util.Random(3)
        for (level in listOf(100, 150, 300)) {
            fun noise(count: Int) = ShortArray(count) { (random.nextGaussian() * level).roundToInt().toShort() }
            assertEquals("$level", emptyList<Heard>(), OwnVoice.Lesson(detector()).read(noise(96_000)))
            val again = detector().also { it.hears(another) } // a used detector starts over just as quietly
            again.reset()
            assertEquals("$level", listOf(Heard.GOOD), OwnVoice.Lesson(again).read(noise(12_000) + mine() + noise(36_000)))
        }
    }

    @Test
    fun aCallThatIsTooShortOrTooLongIsUnclear() {
        val lesson = OwnVoice.Lesson(detector())
        assertEquals(listOf(Heard.UNCLEAR), lesson.say(phrase(2100, 620)))
        assertEquals(listOf(Heard.UNCLEAR), lesson.say(phrase(*IntArray(13) { 700 + 150 * it })))
        assertEquals(0, lesson.count)
        assertTrue(lesson.say(ShortArray(24_000)).isEmpty())
    }
}
