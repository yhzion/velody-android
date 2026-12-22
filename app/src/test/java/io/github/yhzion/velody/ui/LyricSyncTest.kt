package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.LyricLine
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class LyricSyncTest {
    private val lyrics = listOf(
        LyricLine(1_000L, "첫 줄"),
        LyricLine(2_000L, "둘째 줄"),
        LyricLine(6_000L, "셋째 줄"),
    )

    @Test
    fun `selects the last lyric line whose timestamp has passed`() {
        assertEquals(-1, lyricLineIndex(lyrics, 0L))
        assertEquals(-1, lyricLineIndex(lyrics, 999L))
        assertEquals(0, lyricLineIndex(lyrics, 1_000L))
        assertEquals(0, lyricLineIndex(lyrics, 1_999L))
        assertEquals(1, lyricLineIndex(lyrics, 2_000L))
        assertEquals(2, lyricLineIndex(lyrics, 6_000L))
        assertEquals(2, lyricLineIndex(lyrics, 99_000L))
        assertEquals(-1, lyricLineIndex(emptyList(), 1_000L))
    }

    @Test
    fun `lyric frame exposes the current line and the next line`() {
        val pre = lyricFrame(lyrics, 500L)!!
        assertEquals(-1, pre.currentIndex)
        assertEquals("", pre.currentText)
        assertEquals("첫 줄", pre.nextText)

        val current = lyricFrame(lyrics, 1_500L)!!
        assertEquals(0, current.currentIndex)
        assertEquals("첫 줄", current.currentText)
        assertEquals("둘째 줄", current.nextText)

        val last = lyricFrame(lyrics, 9_500L)!!
        assertEquals(2, last.currentIndex)
        assertNull(last.nextText)

        assertNull(lyricFrame(emptyList(), 1_000L))
    }

    @Test
    fun `words of a line enter in sung order, spread by length within the line`() {
        val song = listOf(LyricLine(0L, "눈이 오잖아 우리"), LyricLine(5_000L, "다음"))
        val words = lyricWords(song, 0)
        assertEquals(listOf("눈이", "오잖아", "우리"), words.map { it.text })
        // 5 s line -> 3 s, capped at 2.4 s, shared by letters: 0, 2/7, 5/7 of the spread
        assertEquals(listOf(0L, 685L, 1_714L), words.map { it.atMs })
        assertEquals(listOf(false, true, false), words.map { it.stressed })
    }

    @Test
    fun `a short line spreads its words over most of the line, and a lone word is not stressed`() {
        val song = listOf(LyricLine(0L, "하나 둘"), LyricLine(1_000L, "셋"))
        assertEquals(listOf(0L, 400L), lyricWords(song, 0).map { it.atMs })
        val lone = lyricWords(song, 1)
        assertEquals(listOf(LyricWord("셋", 0L, false)), lone)
        assertEquals(emptyList<LyricWord>(), lyricWords(song, -1))
    }

    @Test
    fun `a word eases in over its entrance and stays`() {
        assertEquals(0f, wordEntrance(-50L), 0.0001f)
        assertEquals(0f, wordEntrance(0L), 0.0001f)
        assertEquals(0.875f, wordEntrance(210L), 0.0001f)
        assertEquals(1f, wordEntrance(420L), 0.0001f)
        assertEquals(1f, wordEntrance(9_000L), 0.0001f)
    }

    @Test
    fun `each song keeps one motion`() {
        assertEquals(lyricMotionFor("abc123"), lyricMotionFor("abc123"))
        val motions = (0 until 40).map { lyricMotionFor("track-$it") }.toSet()
        assertEquals(LyricMotion.entries.toSet(), motions)
    }
}
