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
    fun `a fresh install takes host and token extras trimmed`() {
        val settings = Settings(wakeEnabled = false, keepScreenOn = false, showClock = false)
        val both = mergeProvisioning(settings, " 192.168.0.5 ", " tok123 ")
        assertEquals("192.168.0.5", both.serverHost)
        assertEquals("tok123", both.token)
        assertEquals(false, both.wakeEnabled)
        assertEquals(false, both.keepScreenOn)
        assertEquals(false, both.showClock)
    }

    @Test
    fun `a provisioned phone ignores extras so another app cannot redirect its token or voice`() {
        val settings = Settings(serverHost = "mine", token = "secret")
        assertEquals(settings, mergeProvisioning(settings, "attacker.example", null))
        assertEquals(settings, mergeProvisioning(settings, "attacker.example", "theirs"))
        assertEquals(settings, mergeProvisioning(settings, null, "theirs"))
    }
}
