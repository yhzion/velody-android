package io.github.yhzion.velody.voice

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Recorders that follow each other: what he says is heard once, whole and in order. Time is counted in samples. */
class MicRelayTest {
    private val block = AudioMath.SAMPLE_RATE / 10
    private val ms = AudioMath.SAMPLE_RATE / 1000

    private val heard = ArrayList<Short>()
    private val taken = ArrayList<String>()
    private val relay = MicRelay<String>({ samples, count -> for (i in 0 until count) heard.add(samples[i]) }, { old, by -> taken.add("$old>$by") })

    /** What sounds at [t]: words of 700 ms with pauses of 500 ms, every sample of a word another one than its neighbours. */
    private fun words(t: Long): Short = if (t < 0 || t % (1200 * ms) >= 700 * ms) 0 else (3000 + t % 25_000).toInt().toShort()

    /** Words with gaps too short for a pause. */
    private fun chatter(t: Long): Short = if (t % (400 * ms) < 250 * ms) talk(t) else 0

    /** One sound without a gap. */
    private fun talk(t: Long): Short = (3000 + t % 25_000).toInt().toShort()

    /** A recorder that began at [from] and hears everything [behind] samples late; its reads return up to [jitter] late. */
    private inner class Recorder(val name: String, val from: Long, val behind: Int = 0, val jitter: Int = 0, val delivers: (Long) -> Boolean = { true }, val sound: (Long) -> Short) {
        var at = from
        val due get() = at + block + if ((at / block) % 3 == 0L) 0 else jitter

        fun read(during: () -> Unit = {}) {
            val now = due
            val end = at + block
            val readEpoch = relay.captureEpoch
            val samples = ShortArray(block) { sound(at + it - behind) }
            during()
            relay.push(name, samples, block, now, readEpoch, delivers(end))
            at = end
        }
    }

    /** Lets the recorders read in the order their blocks are due, until [end]. */
    private fun run(end: Long, vararg recorders: Recorder) {
        while (true) recorders.filter { it.due <= end }.minByOrNull { it.due }?.read() ?: return
    }

    private fun sound(count: Int, of: (Long) -> Short) = ShortArray(count) { of(it.toLong()) }

    @Test
    fun `when the phone stops after drain a stalled headset hands over silence then speech`() {
        relay.begin("phone")
        relay.begin("headset", otherPlace = true)
        val headset = Recorder("headset", 0, sound = { if (it < block) -12_345 else talk(it) })
        relay.reading = true
        headset.read() // Less than SETTLE: the block is held until the phone exits.
        relay.reading = false
        assertEquals("headset", relay.coming)
        assertTrue(heard.isEmpty())

        relay.end("phone")
        assertEquals(listOf("phone>headset"), taken)
        assertArrayEquals(ShortArray(block), heard.toShortArray())
        headset.read()
        assertArrayEquals(sound(2 * block) { if (it < block) 0 else talk(it) }, heard.toShortArray())
    }

    @Test
    fun `the active recorder silences reads crossing either edge or the whole answer without losing adjacent speech`() {
        relay.begin("phone")
        val phone = Recorder("phone", 0, sound = ::talk)
        phone.read()
        phone.read { relay.reading = true }
        phone.read()
        phone.read { relay.reading = false }
        phone.read {
            relay.reading = true
            relay.reading = false
        }
        phone.read()
        assertArrayEquals(sound(6 * block) { if (it < block || it >= 5 * block) talk(it) else 0 }, heard.toShortArray())
    }

    @Test
    fun `a second recorder of the same microphone goes on at the sample where the first one ends`() {
        relay.begin("idle")
        val idle = Recorder("idle", 0, jitter = 7 * ms, sound = ::talk)
        run(500L * ms, idle)
        relay.begin("call")
        run(3000L * ms, idle, Recorder("call", 533L * ms, jitter = 11 * ms, sound = ::talk))
        assertEquals(listOf("idle>call"), taken)
        assertTrue(heard.size > 2800 * ms)
        assertArrayEquals(sound(heard.size, ::talk), heard.toShortArray())
    }

    @Test
    fun `a Bluetooth microphone that comes late and is behind takes over in a pause and no word is lost, cut or said twice`() {
        for (behind in listOf(0, 60, 150, 250)) for (link in 700..1900 step 100) {
            heard.clear()
            taken.clear()
            val relay = "phone$behind/$link" to "headset$behind/$link"
            this.relay.heard?.let(this.relay::end)
            this.relay.begin(relay.first)
            val phone = Recorder(relay.first, 0, sound = ::words)
            run(200L * ms, phone)
            this.relay.begin(relay.second, otherPlace = true)
            // Until its link stands it records with the phone's own microphone, which must not be taken for its own.
            val headset = Recorder(relay.second, 250L * ms, behind * ms, delivers = { it > link * ms }, sound = ::words)
            run(8000L * ms, phone, headset)
            assertEquals(listOf("${relay.first}>${relay.second}"), taken)
            val expected = sound(8000 * ms, ::words).filter { it.toInt() != 0 }
            val got = heard.filter { it.toInt() != 0 }
            assertEquals("behind $behind, link after $link", expected.take(got.size), got)
            assertTrue("no hole: ${heard.size}", heard.size >= 7800 * ms)
        }
    }

    @Test
    fun `while he speaks without a pause the phone's microphone stays, and only a noise without end is cut short`() {
        relay.begin("phone")
        val phone = Recorder("phone", 0, sound = ::chatter)
        relay.begin("headset", otherPlace = true)
        val headset = Recorder("headset", 0, sound = ::chatter)
        run(9_900L * ms, phone, headset)
        assertEquals(emptyList<String>(), taken)
        run(10_500L * ms, phone, headset)
        assertEquals(listOf("phone>headset"), taken)
        assertArrayEquals(sound(heard.size, ::chatter), heard.toShortArray())
    }

    @Test
    fun `a recorder that never delivers is never heard, and one that breaks leaves the word to the next`() {
        relay.begin("phone")
        val phone = Recorder("phone", 0, sound = ::talk)
        relay.begin("headset", otherPlace = true)
        run(20_000L * ms, phone, Recorder("headset", 0, delivers = { false }, sound = { 1 }))
        assertEquals(emptyList<String>(), taken)
        assertArrayEquals(sound(heard.size, ::talk), heard.toShortArray())
        relay.end("phone")
        assertEquals("headset", relay.heard)
        assertEquals(listOf("phone>headset"), taken)
    }

    @Test
    fun `a recorder that stops without a word is replaced with nothing missing but its own silence`() {
        relay.begin("phone")
        val phone = Recorder("phone", 0, sound = ::talk)
        run(1000L * ms, phone)
        relay.begin("headset", otherPlace = true)
        run(3000L * ms, Recorder("headset", 1100L * ms, sound = ::talk)) // the phone's delivers no more
        assertEquals(listOf("phone>headset"), taken)
        val hole = 3000 * ms - heard.size
        assertTrue("hole of ${hole / ms} ms", hole <= 100 * ms)
    }
}
