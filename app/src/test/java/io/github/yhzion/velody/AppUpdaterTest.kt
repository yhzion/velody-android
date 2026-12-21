package io.github.yhzion.velody

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AppUpdaterTest {
    private val sha = "a".repeat(64)

    @Test
    fun parsesManifestAndComparesVersion() {
        val json = """
            {
              "tag": "v0.2.0",
              "versionName": "0.2.0",
              "versionCode": 2,
              "apkUrl": "https://github.com/yhzion/velody-android/releases/download/v0.2.0/velody-0.2.0.apk",
              "sha256": "$sha",
              "notesUrl": "https://github.com/yhzion/velody-android/releases/tag/v0.2.0",
              "notes": "Added in-app update"
            }
        """.trimIndent()

        val info = AppUpdater.parseManifest(json)

        assertNotNull(info)
        info!!
        assertEquals(2L, info.versionCode)
        assertEquals("0.2.0", info.versionName)
        assertTrue(AppUpdater.hasUpdate(info, 1L))
        assertFalse(AppUpdater.hasUpdate(info, 2L))
    }

    @Test
    fun rejectsManifestWithoutValidDigest() {
        val json = """
            {
              "tag": "v0.2.0",
              "versionName": "0.2.0",
              "versionCode": 2,
              "apkUrl": "https://example.com/app.apk",
              "sha256": "not-a-digest",
              "notesUrl": "",
              "notes": ""
            }
        """.trimIndent()

        assertNull(AppUpdater.parseManifest(json))
    }
}
