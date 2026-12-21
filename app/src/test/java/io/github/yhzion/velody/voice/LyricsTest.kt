package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Test

class LyricsTest {
    private val lines = listOf(
        LyricLine(0L, "도입"),
        LyricLine(1000L, "첫 소절"),
        LyricLine(2500L, "둘째 소절"),
        LyricLine(2500L, "같은 시각"),
        LyricLine(9000L, "끝"),
    )

    @Test
    fun emptyLyricsReturnMinusOne() {
        assertEquals(-1, Lyrics.indexAt(emptyList(), 0L))
    }

    @Test
    fun beforeFirstLineReturnsMinusOne() {
        assertEquals(-1, Lyrics.indexAt(listOf(LyricLine(500L, "a")), 0L))
        assertEquals(-1, Lyrics.indexAt(listOf(LyricLine(500L, "a")), 499L))
        assertEquals(-1, Lyrics.indexAt(lines, -100L))
    }

    @Test
    fun exactAndBetweenPositionsPickTheLastLineAtOrBefore() {
        assertEquals(0, Lyrics.indexAt(lines, 0L))
        assertEquals(0, Lyrics.indexAt(lines, 999L))
        assertEquals(1, Lyrics.indexAt(lines, 1000L))
        assertEquals(1, Lyrics.indexAt(lines, 2499L))
        assertEquals(3, Lyrics.indexAt(lines, 2500L)) // same timestamp -> last of the duplicates
        assertEquals(3, Lyrics.indexAt(lines, 2501L))
        assertEquals(3, Lyrics.indexAt(lines, 8999L))
        assertEquals(4, Lyrics.indexAt(lines, 9000L))
        assertEquals(4, Lyrics.indexAt(lines, 999_999L))
    }

    @Test
    fun singleLine() {
        val one = listOf(LyricLine(100L, "only"))
        assertEquals(-1, Lyrics.indexAt(one, 99L))
        assertEquals(0, Lyrics.indexAt(one, 100L))
        assertEquals(0, Lyrics.indexAt(one, 101L))
    }
}
