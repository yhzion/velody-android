package io.github.yhzion.velody.voice

import kotlin.math.abs
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

private const val SECOND = AudioMath.SAMPLE_RATE

class WakeDetectorTest {
    /** Keeps what each utterance brought and answers [call] with whether the last one holds a call by now. */
    private class Notes(val call: (List<Float>) -> Boolean = { false }) : CallSpotter {
        val utterances = ArrayList<ArrayList<Float>>()
        var open = false

        override fun begin() {
            assertFalse("the last one was not ended", open)
            open = true
            utterances.add(ArrayList())
        }

        override fun hear(samples: FloatArray): Boolean {
            assertTrue("nobody began", open)
            samples.forEach(utterances.last()::add)
            return call(utterances.last())
        }

        override fun end() {
            open = false
        }
    }

    /** A tone as loud as [level] all the way through. */
    private fun sound(level: Int, seconds: Double) =
        ShortArray((seconds * SECOND).toInt()) { (if (it / 40 % 2 == 0) level else -level).toShort() }

    /** How many calls it hears in [pcm]. */
    private fun WakeDetector.listen(pcm: ShortArray, read: Int = SECOND / 10): Int {
        val buffer = ShortArray(read)
        return (pcm.indices step read).count { from ->
            val count = minOf(read, pcm.size - from)
            pcm.copyInto(buffer, 0, from, from + count)
            accept(buffer, count)
        }
    }

    @Test
    fun theModelRestsWhileNothingStandsOutOfTheRoom() {
        val notes = Notes()
        val ear = WakeDetector(notes)
        ear.listen(sound(30, 10.0))
        assertEquals("a quiet room", 0, notes.utterances.size)
        ear.reset()
        ear.listen(sound(3000, 10.0))
        assertEquals("a noise that was there from the start", 0, notes.utterances.size)
        ear.listen(sound(12_000, 0.5))
        assertEquals("a voice above it", 1, notes.utterances.size)
    }

    @Test
    fun aKnockIsNoUtterance() {
        val notes = Notes()
        WakeDetector(notes).listen(sound(20, 3.0) + sound(20_000, 0.05) + sound(20, 1.0))
        assertEquals(0, notes.utterances.size)
    }

    @Test
    fun theModelHearsHowAnUtteranceBeganInItsOrder() {
        val notes = Notes()
        val rising = ShortArray(SECOND) { (it * 60 / SECOND).toShort() } // too soft to stand out, and each part of it is its own
        WakeDetector(notes).listen(sound(0, 3.0) + rising + sound(5000, 0.4))
        val heard = notes.utterances.single()
        val first = heard.indexOfFirst { it > 0f }
        val speech = heard.indexOfFirst { abs(it) > 0.1f }
        val soft = heard.subList(first, speech)
        assertEquals("30 frames, the last 3 of them loud", 27 * SECOND / 50, soft.size)
        assertTrue(soft.zipWithNext().all { (a, b) -> a <= b })
    }

    @Test
    fun farAndNearComeAtOneLevelAndAPauseStaysAPause() {
        for (level in listOf(200, 1000, 9000)) {
            val notes = Notes()
            WakeDetector(notes).listen(sound(20, 3.0) + sound(level, 0.5) + sound(20, 0.2))
            val heard = notes.utterances.single()
            val speech = abs(heard[heard.size - SECOND * 3 / 10])
            assertEquals("said at $level", 0.12f, speech, 0.01f)
            assertEquals("the pause after $level", 20f / level, abs(heard.last()) / speech, 2f / level)
        }
    }

    @Test
    fun everyUtteranceIsHeardAfreshAndEndsWithAPause() {
        val notes = Notes()
        val said = sound(20, 3.0) + sound(5000, 0.6) + sound(20, 1.5)
        WakeDetector(notes).listen(said + said)
        assertEquals(2, notes.utterances.size)
        assertFalse(notes.open)
        for (heard in notes.utterances) assertTrue("silence at its end", heard.takeLast(SECOND).all { it == 0f })
    }

    /** The model gives its answer only after a pause: often that is the one it is given at the end. */
    @Test
    fun aCallIsToldOnceWhetherTheModelKnowsItEarlyOrOnlyAfterThePause() {
        val said = sound(20, 3.0) + sound(5000, 0.8) + sound(20, 1.5)
        val early = Notes { heard -> heard.count { abs(it) > 0.1f } > SECOND / 2 }
        assertEquals(2, WakeDetector(early).listen(said + said))
        assertFalse(early.open)
        val late = Notes { heard -> heard.size > SECOND && heard.takeLast(SECOND).all { it == 0f } }
        assertEquals(2, WakeDetector(late).listen(said + said))
    }

    @Test
    fun afterAResetNothingIsLeftOfWhatWasHeard() {
        val said = sound(30, 0.31) + sound(6000, 0.6) + sound(30, 1.5) // too short to push out what was kept before
        val used = Notes()
        val ear = WakeDetector(used)
        ear.listen(sound(20, 3.0) + sound(9000, 0.333)) // in the midst of a word
        assertTrue(used.open)
        ear.reset()
        assertFalse("the model lets go of it too", used.open)
        used.utterances.clear()
        ear.listen(said)
        val fresh = Notes()
        WakeDetector(fresh).listen(said)
        assertEquals(1, fresh.utterances.size)
        assertEquals(fresh.utterances, used.utterances)
    }

    @Test
    fun howMuchIsReadAtOnceMakesNoDifference() {
        val said = sound(20, 3.0) + sound(5000, 0.6) + sound(20, 1.5)
        val (all, few) = listOf(said.size, 331).map { read -> Notes().also { WakeDetector(it).listen(said, read) }.utterances }
        assertEquals(1, all.size)
        assertEquals(all, few)
    }

    /**
     * The model that is in the app, on speech made by Qwen3-TTS; what it makes of a real voice was measured on recordings that
     * are not kept. Only this class may use it: a library belongs to one class loader, and Robolectric brings its own.
     */
    @Test
    fun theModelOfTheAppKnowsTheCall() {
        val model = KoreanSpotter(null, "src/main/assets/wake")
        fun said(name: String): ShortArray {
            val bytes = requireNotNull(javaClass.getResourceAsStream("/wake/$name.pcm")).use { it.readBytes() }
            return AudioMath.bytesToShorts(bytes)
        }
        val ear = WakeDetector(model)
        val room = sound(20, 1.0)
        fun calls(name: String, loudness: Float): Int {
            val speech = said(name)
            return ear.listen(room + ShortArray(speech.size) { (speech[it] * loudness).toInt().toShort() } + room)
        }
        for (loudness in listOf(0.5f, 0.05f)) {
            assertEquals("하이 멜로디", 0, calls("near", loudness))
            assertEquals("other speech", 0, calls("other", loudness))
            assertEquals("하이 벨로디", 1, calls("call", loudness))
        }
        ear.reset()

        val call = said("call").let { speech -> FloatArray(speech.size) { speech[it] / 32768f } }
        fun halves(between: () -> Unit): Boolean {
            model.begin()
            val first = model.hear(call.copyOfRange(0, call.size / 2))
            between()
            return (model.hear(call.copyOfRange(call.size / 2, call.size)) or model.hear(FloatArray(SECOND)) or first).also { model.end() }
        }
        assertTrue("one call", halves {})
        assertFalse("two halves of different utterances", halves { model.end(); model.begin() })

        assertNotNull("no model", runCatching { KoreanSpotter(null, "src/main/assets/none") }.exceptionOrNull() as? IllegalArgumentException)
    }
}
