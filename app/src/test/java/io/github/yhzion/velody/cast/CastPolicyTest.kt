package io.github.yhzion.velody.cast

import io.github.yhzion.velody.BuildConfig
import io.github.yhzion.velody.ui.Broadcast
import io.github.yhzion.velody.ui.StageAddress
import io.github.yhzion.velody.voice.HerVoice
import io.github.yhzion.velody.voice.Settings
import okio.ByteString.Companion.toByteString
import org.junit.Assert.*
import org.junit.Test

class CastPolicyTest {
    @Test fun holdOnlyDuringBriefDisplayChanges() {
        val h = Handoff()
        assertTrue(h.hold(true, 0))
        assertTrue(h.hold(true, 850))
        assertFalse(h.hold(true, 1100))
        assertFalse(h.hold(false, 1150))
        assertTrue(h.hold(true, 5000))
    }

    @Test fun geometryPrecedesUnmodifiedAnnexB() {
        val config = CastCodec.videoConfig(100, 200, byteArrayOf(0, 0, 1, 103), Geometry(3,true,8100,205,300))
        assertEquals("VD1:3,1,8100,205,300;", String(config, 4, config.size - 8))
        assertArrayEquals(byteArrayOf(0,0,1,103), config.takeLast(4).toByteArray())
    }

    @Test fun cameraHoleStaysWithinWhatTheReceiverTakes() {
        val cover = Shape(1248, 1972)
        assertEquals(Geometry(0, false, 5000, 202, 320), Geometry.of(0, false, cover, 604f, 20f, 644f, 60f))
        // A receiver drops the turn too when one number is out of range, so what is no small hole in the window is left out.
        val bare = Geometry(1, true)
        assertEquals(bare, Geometry.of(1, true, cover, 0f, 0f, 1248f, 60f))
        assertEquals(bare, Geometry.of(1, true, cover, 1300f, 20f, 1340f, 60f))
        assertEquals(bare, Geometry.of(1, true, cover, 0f, 0f, 0f, 0f))
        assertTrue(Geometry.of(0, false, cover, 0f, 0f, 155f, 155f).diameter in 1..1250)
    }

    @Test fun afterARefusedPictureTheyBeginAnewWithTheirSettings() {
        var open = true
        val out = mutableListOf<Kind>()
        val pictures = Pictures { kind, _, _ -> open.also { if (it) out += kind } }
        fun put(key: Boolean) = pictures.put(key, 0, { byteArrayOf(1) }) { byteArrayOf(2) }
        put(false)
        put(true)
        put(false)
        assertEquals(listOf(Kind.VIDEO_CONFIG, Kind.KEY, Kind.DELTA), out)
        assertFalse(pictures.gap())

        out.clear()
        open = false
        put(false)
        open = true
        put(false)
        assertEquals("it would rest on one that never went out", emptyList<Kind>(), out)
        assertTrue(pictures.gap())
        assertFalse("a whole picture is asked for once", pictures.gap())

        open = false
        put(true)
        open = true
        assertTrue(pictures.gap())
        put(true)
        put(false)
        assertEquals("the settings were refused, so they go out again", listOf(Kind.VIDEO_CONFIG, Kind.KEY, Kind.DELTA), out)
    }

    @Test fun aPictureWhoseSettingsWereRefusedDoesNotGoOutWithoutThem() {
        var refuse = true  // the gate opens between the settings and the picture
        val out = mutableListOf<Kind>()
        val pictures = Pictures { kind, _, _ -> (kind != Kind.VIDEO_CONFIG || !refuse).also { if (it) out += kind } }
        pictures.put(true, 0, { byteArrayOf(1) }) { byteArrayOf(2) }
        assertEquals(emptyList<Kind>(), out)
        assertTrue(pictures.gap())
        refuse = false
        pictures.put(true, 0, { byteArrayOf(1) }) { byteArrayOf(2) }
        assertEquals(listOf(Kind.VIDEO_CONFIG, Kind.KEY), out)
    }

    @Test fun closingViewerOrReloadingPageKeepsNativeShareStoppable() {
        assertEquals(Broadcast(true, true), nativeBroadcast(true, true, true))
        assertEquals(Broadcast(true, false), nativeBroadcast(true, false, true))
        assertEquals(Broadcast(true, false), nativeBroadcast(true, false, false))
        assertNull(nativeBroadcast(false, false, false))
        assertEquals(Broadcast(false, false), nativeBroadcast(false, true, true))
    }

    @Test fun pickerHandoff() {
        val windows = CastWindows<String>()
        windows.attach("original")
        windows.front("original", true)
        windows.attach("selected")
        windows.front("selected", true)
        assertEquals("selected", windows.focused { it == "selected" })
        windows.front("original", false)
        assertFalse(windows.detach("original"))
        assertEquals("selected", windows.focused { true })
        assertNull(windows.focused { false })
        windows.front("selected", false)
        assertNull(windows.focused { true })
        assertTrue(windows.detach("selected"))
        windows.front("selected", true)
        assertNull(windows.focused { true })
    }

    @Test fun framing() {
        assertEquals("0200000000000003e8abcd", CastCodec.packet(Kind.KEY, 1000, byteArrayOf(0xab.toByte(), 0xcd.toByte())).hex())
        assertEquals("03f4064067", CastCodec.videoConfig(1012, 1600, byteArrayOf(0x67)).toByteString().hex())
        assertEquals("""{"type":"quiet","on":true,"at":42}""", CastCodec.quiet(true, 42))
    }

    @Test fun commands() {
        assertEquals(CastOrder.Hears(true,470), CastCodec.parse("""{"type":"hears","on":true,"delayMs":470}"""))
        assertEquals(CastOrder.Hears(false,null), CastCodec.parse("""{"type":"hears","on":false}"""))
        assertEquals(CastOrder.Clock(3), CastCodec.parse("""{"type":"clock","id":3}"""))
        assertEquals(CastOrder.Wanted(true), CastCodec.parse("""{"type":"wanted","on":true}"""))
        assertNull(CastCodec.parse("""{"type":"hears","on":"true"}"""))
        assertNull(CastCodec.parse("bad frame"))
    }

    @Test fun clocksEchoTheWholeBrowserCounter() {
        for (id in listOf(0L, 2147483647L, 2147483648L, 4294967295L)) {
            val order = CastCodec.parse("""{"type":"clock","id":$id}""")
            assertEquals(CastOrder.Clock(id), order)
            assertEquals("""{"type":"clock","id":$id,"at":123456}""", CastCodec.clock((order as CastOrder.Clock).id, 123456L))
        }
        assertNull(CastCodec.parse("""{"type":"clock","id":0.5}"""))
        assertNull(CastCodec.parse("""{"type":"clock","id":"3"}"""))
    }

    @Test fun separatePort() {
        val stage = StageAddress.of(Settings(serverHost = "100.97.34.29", token = "a b&c"), "samsung SM-F971N")!!
        assertEquals("http://100.97.34.29:${BuildConfig.CAST_PORT}/cast?device=samsung%20SM-F971N&token=a%20b%26c", stage.cast)
        assertEquals("http://100.97.34.29:8122", stage.origin)
    }

    @Test fun lostSoundLease() {
        val s = SoundSide()
        s.hear(true, 1000)
        s.tick(3999)
        assertTrue(s.quiet)
        s.tick(4000)
        assertFalse(s.quiet)
        for (t in 5L..9L) {
            s.hear(true, t * 1000)
            assertFalse(s.quiet)
        }
        s.hear(true, 10000)
        assertTrue(s.quiet)
        s.hear(false, 10001)
        assertFalse(s.quiet)
        s.hear(true, 10002)
        assertTrue(s.quiet)
    }

    @Test fun phoneClockCanSleepThroughTimeout() {
        val s = SoundSide()
        s.hear(true, 1000)
        s.hear(true, 8000)
        assertFalse(s.quiet)
    }

    @Test fun visibleAndMatching() {
        val gate = Gate()
        gate.window = Shape(2448,1848)
        gate.captured = Shape(1848,2448)
        gate.visible = true
        assertFalse(gate.open)
        gate.captured = gate.window
        assertTrue(gate.open)
        gate.visible = false
        assertFalse(gate.open)
        gate.visible = true
        gate.window = null
        assertFalse(gate.open)
        assertEquals(Shape(1600,1206), Shape(2448,1848).fit(1600))
    }

    @Test fun backpressure() {
        val load = Load()
        assertTrue(load.queued(625000))
        assertEquals(3000000,load.bitrate)
        assertFalse(load.queued(1125000))
        assertFalse(load.queued(75000))
        assertTrue(load.queued(74999))
        load.slow()
        assertEquals(1280,load.longSide)
    }

    @Test fun echoFollowsPlaybackDelay() {
        assertEquals(900L, HerVoice.elsewhereTail(null))
        var delay = 470L
        val clock = HerVoice(10) { HerVoice.elsewhereTail(delay) }
        clock.played(1)
        assertFalse(clock.sounds(881,882))
        delay = 800
        clock.played(2000)
        assertTrue(clock.sounds(3209,3210))
        assertFalse(clock.sounds(3210,3211))
    }
}
