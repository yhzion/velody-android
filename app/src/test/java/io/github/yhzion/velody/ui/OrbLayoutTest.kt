package io.github.yhzion.velody.ui

import io.github.yhzion.velody.ui.orb.ORB_BODY
import org.junit.Assert.assertEquals
import org.junit.Test

class OrbLayoutTest {
    @Test
    fun `the orb's body lies where the page's Velody rests, on both screens of the phone`() {
        for ((w, h) in listOf(475f to 751f, 932f to 704f)) {
            val layout = orbLayout(w, h)
            assertEquals(w / 2f, layout.centerX, 0.01f)
            assertEquals(h * 0.46f, layout.centerY, 0.01f)
            assertEquals(minOf(w, h) * 0.13f, layout.radius * ORB_BODY, 0.01f)
        }
    }
}
