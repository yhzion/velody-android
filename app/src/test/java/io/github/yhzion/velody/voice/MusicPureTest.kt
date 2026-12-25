package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MusicPureTest {
    @Test
    fun `server music action maps pause resume next`() {
        assertEquals(MusicCommand.PAUSE, serverMusicAction("pause"))
        assertEquals(MusicCommand.RESUME, serverMusicAction("resume"))
        assertEquals(MusicCommand.NEXT, serverMusicAction("next"))
        assertNull(serverMusicAction("stop"))
        assertNull(serverMusicAction("unknown"))
        assertNull(serverMusicAction(""))
    }

    @Test
    fun `queue additions dedupe by id within one message`() {
        val a = Track("a")
        val b = Track("b")
        assertEquals(listOf("a", "b"), musicQueueAdditions(a, listOf(a, b)).map { it.id })
        assertEquals(listOf("b"), musicQueueAdditions(null, listOf(b, b)).map { it.id })
        assertEquals(emptyList<Track>(), musicQueueAdditions(null, emptyList()))
        assertEquals(listOf("a"), musicQueueAdditions(a, listOf(a)).map { it.id })
    }

    @Test
    fun `shuffle never consumes the current song, back retraces the heard order and unshuffle restores the rest`() {
        val order = PlayOrder(kotlin.random.Random(12))
        val tracks = (1..8).map { Track("t$it") }
        order.add(tracks)
        order.toggle()
        val first = order.advance(Track("start"))!!
        val second = order.advance(first)!!
        assertFalse(first == second)
        assertEquals(first, order.back(second))
        assertEquals(second, order.advance(first))
        order.toggle()
        val rest = generateSequence { order.advance(null) }.toList()
        assertEquals(tracks - first - second, rest)
        order.clear()
        assertFalse(order.previous)
        assertNull(order.next)
    }

    @Test
    fun `even shuffled recommendations follow the requested songs`() {
        val order = PlayOrder(kotlin.random.Random(12))
        order.add(listOf(Track("requested")))
        order.toggle()
        order.add((1..6).map { Track("radio$it", radio = true) })
        order.add(listOf(Track("also")))
        assertEquals(setOf("requested", "also"), (1..2).map { order.advance(null)?.id }.toSet())
        assertTrue(order.next!!.radio)
    }

    @Test
    fun `a selection identifies an occurrence, not a song or its position before shuffle`() {
        val order = PlayOrder(kotlin.random.Random(12))
        val a = Track("a")
        val b = Track("b")
        val c = Track("c")
        order.start(a)
        order.add(listOf(b, c))
        assertEquals(b, order.advance(a))
        order.add(listOf(a))
        val list = order.playlist()!!
        assertEquals(listOf(a, b, c, a), list.entries.map { it.track })
        val first = list.entries.first().key
        val last = list.entries.last().key
        order.toggle()
        assertEquals(a, order.select(list.current, last))
        assertEquals(c, order.next)
        assertNull(order.select(list.current, first))
        assertEquals(a, order.select(last, first))
        assertEquals(b, order.next)
        assertEquals(a, order.select(first, last))
        assertEquals(b, order.advance(a))
        assertEquals(c, order.advance(b))
        assertNull(order.next)
        order.clear()
        order.start(a)
        order.add(listOf(b))
        assertNull(order.select(first, list.current))
        assertEquals(b, order.next)
    }

    @Test
    fun `a song silenced by a call goes on after it unless the boss paused it`() {
        val interruption = Interruption()
        assertFalse("nothing was silenced", interruption.end())
        interruption.begin(playing = true, passing = true)
        interruption.begin(playing = false, passing = true) // it rings, then it is answered
        assertTrue(interruption.end())
        assertFalse("only once", interruption.end())
        interruption.begin(playing = true, passing = true)
        interruption.forget()
        assertFalse("paused by the boss", interruption.end())
        interruption.begin(playing = false, passing = true)
        assertFalse("it was paused before the call", interruption.end())
        interruption.begin(playing = true, passing = false)
        assertFalse("another player took over for good", interruption.end())
    }
}
