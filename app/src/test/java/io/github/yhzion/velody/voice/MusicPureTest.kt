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
        val a = Track("a", "A", "artist")
        val b = Track("b", "B", "artist")
        assertEquals(listOf("a", "b"), musicQueueAdditions(a, listOf(a, b)).map { it.id })
        assertEquals(listOf("b"), musicQueueAdditions(null, listOf(b, b)).map { it.id })
        assertEquals(emptyList<Track>(), musicQueueAdditions(null, emptyList()))
        assertEquals(listOf("a"), musicQueueAdditions(a, listOf(a)).map { it.id })
    }

    @Test
    fun `starts new playlist when offer pending or no current track`() {
        assertTrue(startsNewPlaylist(offerPending = true, hasCurrent = true))
        assertTrue(startsNewPlaylist(offerPending = false, hasCurrent = false))
        assertTrue(startsNewPlaylist(offerPending = true, hasCurrent = false))
        assertFalse(startsNewPlaylist(offerPending = false, hasCurrent = true))
    }
}
