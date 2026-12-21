package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.Settings
import org.junit.Assert.assertEquals
import org.junit.Test

class ProvisioningTest {
    @Test
    fun `missing or blank extras leave settings untouched`() {
        val settings =
            Settings(serverHost = "old", token = "secret", wakeEnabled = false, keepScreenOn = false, showClock = false)
        assertEquals(settings, mergeProvisioning(settings, null, null))
        assertEquals(settings, mergeProvisioning(settings, "  ", ""))
    }

    @Test
    fun `host and token extras are trimmed and merged`() {
        val settings = Settings(
            serverHost = "old",
            token = "old-token",
            wakeEnabled = false,
            keepScreenOn = false,
            showClock = false
        )
        val both = mergeProvisioning(settings, " 192.168.0.5 ", " tok123 ")
        assertEquals("192.168.0.5", both.serverHost)
        assertEquals("tok123", both.token)
        assertEquals(false, both.wakeEnabled)
        assertEquals(false, both.keepScreenOn)
        assertEquals(false, both.showClock)

        val onlyHost = mergeProvisioning(settings, "host.local", null)
        assertEquals("host.local", onlyHost.serverHost)
        assertEquals("old-token", onlyHost.token)

        val onlyToken = mergeProvisioning(settings, " ", "new-token")
        assertEquals("old", onlyToken.serverHost)
        assertEquals("new-token", onlyToken.token)
    }
}
