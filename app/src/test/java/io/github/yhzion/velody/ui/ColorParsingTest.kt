package io.github.yhzion.velody.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ColorParsingTest {
    @Test
    fun `parses rrggbb and aarrggbb hex strings`() {
        assertEquals(0xFF7CD6F4L, parseHexColorOrNull("#7cd6f4"))
        assertEquals(0xFF7CD6F4L, parseHexColorOrNull("7CD6F4"))
        assertEquals(0x80112233L, parseHexColorOrNull("#80112233"))
        assertEquals(0xFF7CD6F4L, parseHexColorOrNull("  #7Cd6F4 "))
        assertNull(parseHexColorOrNull(null))
        assertNull(parseHexColorOrNull(""))
        assertNull(parseHexColorOrNull("#"))
        assertNull(parseHexColorOrNull("#abc"))
        assertNull(parseHexColorOrNull("#gggggg"))
        assertNull(parseHexColorOrNull("#123456789"))
    }

    @Test
    fun `parse with fallback returns fallback for invalid input`() {
        assertEquals(0xFF7CD6F4L, parseHexColor("#7cd6f4", 0xFF000000L))
        assertEquals(0xFF000000L, parseHexColor("bogus", 0xFF000000L))
        assertEquals(0xFF000000L, parseHexColor(null, 0xFF000000L))
    }

    @Test
    fun `lerp blends channels linearly and clamps`() {
        assertEquals(0xFF102030L, lerpArgb(0xFF102030L, 0xFF506070L, 0f))
        assertEquals(0xFF506070L, lerpArgb(0xFF102030L, 0xFF506070L, 1f))
        assertEquals(0xFF304050L, lerpArgb(0xFF102030L, 0xFF506070L, 0.5f))
        assertEquals(0xFF506070L, lerpArgb(0xFF102030L, 0xFF506070L, 2f))
        assertEquals(0xFF102030L, lerpArgb(0xFF102030L, 0xFF506070L, -1f))
        assertEquals(0x7F000000L, lerpArgb(0x00000000L, 0xFE000000L, 0.5f))
    }

    @Test
    fun `withAlpha replaces the alpha channel`() {
        assertEquals(0xFF112233L, withAlpha(0xFF112233L, 1f))
        assertEquals(0x00112233L, withAlpha(0xFF112233L, 0f))
        assertEquals(0x80112233L, withAlpha(0xFF112233L, 0.5f))
        assertEquals(0xFF112233L, withAlpha(0xFF112233L, 5f))
        assertEquals(0x00112233L, withAlpha(0xFF112233L, -2f))
    }

    @Test
    fun `contrast text is dark on bright accents and white on dark accents`() {
        assertEquals(0xFF0A0A0AL, contrastTextOn(0xFFFFFFFFL))
        assertEquals(0xFF0A0A0AL, contrastTextOn(0xFF7CD6F4L))
        assertEquals(0xFFFFFFFFL, contrastTextOn(0xFF000000L))
        assertEquals(0xFFFFFFFFL, contrastTextOn(0xFF0B1020L))
        assertTrue(relativeLuminance(0xFFFFFFFFL) > relativeLuminance(0xFF7CD6F4L))
        assertTrue(relativeLuminance(0xFF7CD6F4L) > relativeLuminance(0xFF0B1020L))
    }
}
