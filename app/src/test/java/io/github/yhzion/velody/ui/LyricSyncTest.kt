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
    fun `reveal fraction runs across the line window capped by max reveal`() {
        assertEquals(0f, lyricRevealFraction(lyrics, 0, 500L), 0.0001f)
        assertEquals(0f, lyricRevealFraction(lyrics, 0, 1_000L), 0.0001f)
        // line 0 lasts 1000ms until line 1
        assertEquals(0.5f, lyricRevealFraction(lyrics, 0, 1_500L), 0.0001f)
        assertEquals(1f, lyricRevealFraction(lyrics, 0, 2_000L), 0.0001f)
        // line 1 would be 4000ms, capped at 3000ms
        assertEquals(3_000f / 3_000f, lyricRevealFraction(lyrics, 1, 5_999L), 0.0001f)
        // last line uses the cap as its window
        assertEquals(1000f / 3000f, lyricRevealFraction(lyrics, 2, 7_000L), 0.0001f)
        assertEquals(0f, lyricRevealFraction(lyrics, 9, 7_000L), 0.0001f)
    }

    @Test
    fun `characters reveal progressively across a line`() {
        assertEquals(0, revealedCharCount(10, 0f))
        assertEquals(5, revealedCharCount(10, 0.55f))
        assertEquals(10, revealedCharCount(10, 1f))
        assertEquals(10, revealedCharCount(10, 2f))
        assertEquals(0, revealedCharCount(10, -0.5f))
        assertEquals(0, revealedCharCount(0, 0.5f))
    }

    @Test
    fun `lyric frame exposes current line, next line and revealed chars`() {
        val pre = lyricFrame(lyrics, 500L)!!
        assertEquals(-1, pre.currentIndex)
        assertEquals("", pre.currentText)
        assertEquals("첫 줄", pre.nextText)
        assertEquals(0f, pre.revealFraction, 0.0001f)
        assertEquals(0, pre.revealedChars)

        val current = lyricFrame(lyrics, 1_500L)!!
        assertEquals(0, current.currentIndex)
        assertEquals("첫 줄", current.currentText)
        assertEquals("둘째 줄", current.nextText)
        assertEquals(0.5f, current.revealFraction, 0.0001f)
        assertEquals(1, current.revealedChars)

        val last = lyricFrame(lyrics, 9_500L)!!
        assertEquals(2, last.currentIndex)
        assertEquals("셋째 줄", last.currentText)
        assertNull(last.nextText)
        assertEquals(1f, last.revealFraction, 0.0001f)
        assertEquals(4, last.revealedChars)

        assertNull(lyricFrame(emptyList(), 1_000L))
    }
}
