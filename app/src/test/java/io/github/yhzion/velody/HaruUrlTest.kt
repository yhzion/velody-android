package io.github.yhzion.velody

import org.junit.Assert.assertEquals
import org.junit.Test

class HaruUrlTest {
    @Test
    fun `haru url uses localhost reverse tunnel not the bridge host`() {
        assertEquals("http://localhost:8111/", haruUrl("http://100.105.97.3:8120"))
    }

    @Test
    fun `haru url ignores trailing server path`() {
        assertEquals("http://localhost:8111/", haruUrl("http://example.invalid:8120/"))
    }
}
