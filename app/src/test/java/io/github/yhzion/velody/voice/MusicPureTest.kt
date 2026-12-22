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
