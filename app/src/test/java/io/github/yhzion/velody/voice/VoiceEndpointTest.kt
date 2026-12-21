package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VoiceEndpointTest {
    @Test
    fun `valid host inputs build websocket urls`() {
        assertEquals(
            "ws://gateway.example:8121/v1/voice?token=t",
            VoiceEndpoint.buildUrl("gateway.example", "t"),
        )
        assertEquals(
            "ws://gateway.example:9000/v1/voice?token=t",
            VoiceEndpoint.buildUrl("gateway.example:9000", "t"),
        )
        assertEquals(
            "ws://host:8121/v1/voice?token=t",
            VoiceEndpoint.buildUrl("http://host", "t"),
        )
        assertEquals(
            "wss://host:8443/v1/voice?token=t",
            VoiceEndpoint.buildUrl("https://host:8443/", "t"),
        )
        assertEquals(
            "ws://host:8121/v1/voice?token=t",
            VoiceEndpoint.buildUrl("ws://host", "t"),
        )
        val encoded = VoiceEndpoint.buildUrl("host", "a b/c")
        assertTrue(encoded != null && (encoded.contains("token=a%20b%2Fc") || encoded.contains("token=a+b%2Fc")))
    }

    @Test
    fun `explicit default ports are kept instead of replaced by 8121`() {
        assertEquals(
            "wss://gateway.example/v1/voice?token=t",
            VoiceEndpoint.buildUrl("https://gateway.example:443", "t"),
        )
        assertEquals(
            "ws://host/v1/voice?token=t",
            VoiceEndpoint.buildUrl("http://host:80", "t"),
        )
        assertEquals("https://gateway.example", VoiceEndpoint.httpBase("https://gateway.example:443"))
        assertEquals("http://host", VoiceEndpoint.httpBase("http://host:80"))
        assertEquals("wss://host:8443/v1/voice?token=t", VoiceEndpoint.buildUrl("https://host:8443/", "t"))
        assertTrue(VoiceEndpoint.buildUrl("https://gateway.example:443", "t")?.contains(":8121") == false)
        assertTrue(VoiceEndpoint.buildUrl("http://host:80", "t")?.contains(":8121") == false)
    }

    @Test
    fun `http base keeps explicit port and adds default only when omitted`() {
        assertEquals("http://100.97.34.29:8121", VoiceEndpoint.httpBase("100.97.34.29"))
        assertEquals("http://100.97.34.29:8121", VoiceEndpoint.httpBase("http://100.97.34.29"))
        assertEquals("https://host:8121", VoiceEndpoint.httpBase("https://host"))
        assertEquals("http://10.0.0.2:9000", VoiceEndpoint.httpBase("10.0.0.2:9000"))
    }

    @Test
    fun `invalid host inputs return null`() {
        assertNull(VoiceEndpoint.buildUrl("bad host", "t"))
        assertNull(VoiceEndpoint.buildUrl("gateway:abc", "t"))
        assertNull(VoiceEndpoint.buildUrl("http://", "t"))
        assertNull(VoiceEndpoint.httpBase("bad host"))
        assertNull(VoiceEndpoint.httpBase("gateway:abc"))
        assertNull(VoiceEndpoint.httpBase("http://"))
    }
}
