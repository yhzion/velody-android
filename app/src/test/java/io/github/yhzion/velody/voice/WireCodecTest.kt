package io.github.yhzion.velody.voice

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class WireCodecTest {
    @Test
    fun encodesHelloWithAndWithoutLocation() {
        val json = JSONObject(
            WireCodec.hello(
                device = "samsung SM-F971N",
                appVersion = "1.0.0",
                mode = Mode.TAP,
                location = LocationPayload(37.5, 127.0, 12.5),
            ),
        )
        assertEquals("hello", json.getString("type"))
        assertEquals("samsung SM-F971N", json.getString("device"))
        assertEquals("1.0.0", json.getString("app_version"))
        assertEquals("tap", json.getString("mode"))
        // The phone never listens for a wake phrase: the hello still names the wake feature as off.
        assertFalse(json.getBoolean("wake"))
        val loc = json.getJSONObject("location")
        assertEquals(37.5, loc.getDouble("lat"), 1e-9)
        assertEquals(127.0, loc.getDouble("lon"), 1e-9)
        assertEquals(12.5, loc.getDouble("accuracy"), 1e-9)

        val noLoc = JSONObject(WireCodec.hello("d", "1", Mode.IDLE, null))
        assertEquals("idle", noLoc.getString("mode"))
        assertFalse(noLoc.getBoolean("wake"))
        assertTrue(noLoc.isNull("location"))
    }

    @Test
    fun encodesControlMessages() {
        val setMode = JSONObject(WireCodec.setMode(Mode.CONTINUOUS, "orb_long_press"))
        assertEquals("set_mode", setMode.getString("type"))
        assertEquals("continuous", setMode.getString("mode"))
        assertEquals("orb_long_press", setMode.getString("reason"))

        val location = JSONObject(WireCodec.location(37.1, 127.2, 8.0))
        assertEquals("location", location.getString("type"))
        assertEquals(37.1, location.getDouble("lat"), 1e-9)
        assertEquals(127.2, location.getDouble("lon"), 1e-9)
        assertEquals(8.0, location.getDouble("accuracy"), 1e-9)

        val action = JSONObject(WireCodec.cardAction("card-1", "approve", null))
        assertEquals("card_action", action.getString("type"))
        assertEquals("card-1", action.getString("card_id"))
        assertEquals("approve", action.getString("action"))
        assertTrue(action.has("value"))
        assertTrue(action.isNull("value"))

        val actionValue = JSONObject(WireCodec.cardAction("card-1", "choose", "yes"))
        assertEquals("yes", actionValue.getString("value"))

        val music = JSONObject(WireCodec.music("pause"))
        assertEquals("music", music.getString("type"))
        assertEquals("pause", music.getString("action"))

        val playback = JSONObject(WireCodec.playback("track-9", 1234L, true))
        assertEquals("playback", playback.getString("type"))
        assertEquals("track-9", playback.getString("track_id"))
        assertEquals(1234L, playback.getLong("position_ms"))
        assertTrue(playback.getBoolean("playing"))

        val ping = JSONObject(WireCodec.ping(42L))
        assertEquals("ping", ping.getString("type"))
        assertEquals(42L, ping.getLong("t"))
    }

    @Test
    fun decodesWelcomeModeStateTextErrorPong() {
        val welcome = WireCodec.decodeServerEvent(
            """{"type":"welcome","session":"s-1","server_version":"1.0.0","features":["haru","wake","cards"]}""",
        ) as ServerEvent.Welcome
        assertEquals("s-1", welcome.session)
        assertEquals("1.0.0", welcome.serverVersion)
        assertEquals(listOf("haru", "wake", "cards"), welcome.features)

        val mode = WireCodec.decodeServerEvent(
            """{"type":"mode","mode":"continuous","reason":"wake_phrase"}""",
        ) as ServerEvent.ModeChanged
        assertEquals(Mode.CONTINUOUS, mode.mode)
        assertEquals("wake_phrase", mode.reason)

        val idle = WireCodec.decodeServerEvent("""{"type":"mode","mode":"idle","reason":"stop_phrase"}""")
                as ServerEvent.ModeChanged
        assertEquals(Mode.IDLE, idle.mode)

        val state = WireCodec.decodeServerEvent("""{"type":"state","state":"speaking"}""") as ServerEvent.StateChanged
        assertEquals(VoiceState.SPEAKING, state.state)

        val delta = WireCodec.decodeServerEvent("""{"type":"assistant_text","delta":"안녕하세요"}""")
                as ServerEvent.AssistantText
        assertEquals("안녕하세요", delta.delta)

        val user = WireCodec.decodeServerEvent("""{"type":"user_text","text":"브리핑 해줘","final":true}""")
                as ServerEvent.UserText
        assertEquals("브리핑 해줘", user.text)
        assertTrue(user.final)

        val partial = WireCodec.decodeServerEvent("""{"type":"user_text","text":"브리","final":false}""")
                as ServerEvent.UserText
        assertFalse(partial.final)

        val error = WireCodec.decodeServerEvent("""{"type":"error","code":"busy","message":"잠시만요"}""")
                as ServerEvent.Error
        assertEquals("busy", error.code)
        assertEquals("잠시만요", error.message)

        val pong = WireCodec.decodeServerEvent("""{"type":"pong","t":123456}""") as ServerEvent.Pong
        assertEquals(123456L, pong.t)
        val update = WireCodec.decodeServerEvent("""{"type":"app_update","version":"1.0.1"}""") as ServerEvent.AppUpdate
        assertEquals("1.0.1", update.version)
    }

    @Test
    fun decodesCardWithEveryBlockType() {
        val raw = """
            {"type":"card","card":{
              "id":"brief-1","kind":"briefing","title":"아침 브리핑","subtitle":"세션 3개",
              "accent":"#7cd6f4",
              "blocks":[
                {"type":"text","text":"좋은 아침이에요","size":"l"},
                {"type":"metric","label":"세션","value":"3","unit":"개","trend":"up"},
                {"type":"bar_chart","items":[{"label":"월","value":1.5},{"label":"화","value":2.5}],"unit":"시간"},
                {"type":"line_chart","points":[{"x":"10시","y":2.0},{"x":"11시","y":3.5}]},
                {"type":"list","items":[{"title":"빌드","subtitle":"통과","status":"ok"},{"title":"배포"}]},
                {"type":"actions","actions":[{"id":"approve","label":"승인","style":"primary"},{"id":"later","label":"나중에","style":"secondary"}]},
                {"type":"progress","value":0.75,"label":"진행률"}
              ],
              "ttl_s":30
            }}
        """.trimIndent()
        val event = WireCodec.decodeServerEvent(raw) as ServerEvent.CardReceived
        val card = event.card
        assertEquals("brief-1", card.id)
        assertEquals("briefing", card.kind)
        assertEquals("아침 브리핑", card.title)
        assertEquals("세션 3개", card.subtitle)
        assertEquals("#7cd6f4", card.accent)
        assertEquals(30, card.ttlSeconds)
        assertEquals(7, card.blocks.size)

        val text = card.blocks[0] as Block.Text
        assertEquals("좋은 아침이에요", text.text)
        assertEquals("l", text.size)

        val metric = card.blocks[1] as Block.Metric
        assertEquals("세션", metric.label)
        assertEquals("3", metric.value)
        assertEquals("개", metric.unit)
        assertEquals("up", metric.trend)

        val bar = card.blocks[2] as Block.BarChart
        assertEquals(listOf("월" to 1.5, "화" to 2.5), bar.items)
        assertEquals("시간", bar.unit)

        val line = card.blocks[3] as Block.LineChart
        assertEquals(listOf("10시" to 2.0, "11시" to 3.5), line.points)
        assertNull(line.unit)

        val list = card.blocks[4] as Block.ListBlock
        assertEquals(2, list.items.size)
        assertEquals(ListItem("빌드", "통과", "ok"), list.items[0])
        assertEquals(ListItem("배포", null, null), list.items[1])

        val actions = card.blocks[5] as Block.Actions
        assertEquals(CardAction("approve", "승인", "primary"), actions.actions[0])
        assertEquals("secondary", actions.actions[1].style)

        val progress = card.blocks[6] as Block.Progress
        assertEquals(0.75, progress.value, 1e-9)
        assertEquals("진행률", progress.label)
    }

    @Test
    fun cardDefaultsAndMalformedCardsAreSafe() {
        val minimal = WireCodec.decodeServerEvent(
            """{"type":"card","card":{"id":"t1","kind":"text","title":"메모","blocks":[{"type":"text","text":"본문"},{"type":"unknown","x":1}]}}""",
        ) as ServerEvent.CardReceived
        assertEquals("m", (minimal.card.blocks.single() as Block.Text).size)
        assertNull(minimal.card.subtitle)
        assertNull(minimal.card.accent)
        assertNull(minimal.card.ttlSeconds)

        assertNull(WireCodec.decodeServerEvent("""{"type":"card","card":{"kind":"text","title":"no id"}}"""))
        assertNull(WireCodec.decodeServerEvent("""{"type":"card","card":"not-an-object"}"""))
        assertNull(WireCodec.decodeServerEvent("""{"type":"card"}"""))
    }

    @Test
    fun decodesCardPatchWithEveryOp() {
        val raw = """
            {"type":"card_patch","id":"brief-1","ops":[
              {"op":"append_block","block":{"type":"text","text":"추가","size":"s"}},
              {"op":"set_block","index":0,"block":{"type":"progress","value":0.5,"label":"반"}},
              {"op":"set","key":"title","value":"새 제목"},
              {"op":"set","key":"subtitle","value":"새 부제"},
              {"op":"set","key":"accent","value":"#ff0000"},
              {"op":"remove"}
            ]}
        """.trimIndent()
        val patch = (WireCodec.decodeServerEvent(raw) as ServerEvent.CardPatched).patch
        assertEquals("brief-1", patch.id)
        assertEquals(6, patch.ops.size)
        assertEquals(CardOp.AppendBlock(Block.Text("추가", "s")), patch.ops[0])
        assertEquals(CardOp.SetBlock(0, Block.Progress(0.5, "반")), patch.ops[1])
        assertEquals(CardOp.Set("title", "새 제목"), patch.ops[2])
        assertEquals(CardOp.Set("subtitle", "새 부제"), patch.ops[3])
        assertEquals(CardOp.Set("accent", "#ff0000"), patch.ops[4])
        assertEquals(CardOp.Remove, patch.ops[5])

        val invalidIndex = (WireCodec.decodeServerEvent(
            """{"type":"card_patch","id":"c","ops":[{"op":"set_block","index":-1,"block":{"type":"text","text":"x"}},{"op":"bogus"}]}""",
        ) as ServerEvent.CardPatched).patch
        assertTrue(invalidIndex.ops.isEmpty())
        assertNull(WireCodec.decodeServerEvent("""{"type":"card_patch","ops":[]}"""))
    }

    @Test
    fun decodesFullScenePalette() {
        val raw = """
            {"type":"scene","scene":{
              "id":"snow","theme":"winter",
              "palette":{"bg":["#05060a","#0b1020"],"orb":["#7cd6f4","#9b8cff","#ff9ec7"],"text":"#f2f4ff","accent":"#7cd6f4"},
              "particles":{"kind":"snow","density":0.6,"speed":0.4,"wind":0.1},
              "orb":{"shape":"blob","energy":0.8},
              "typography":{"font":"rounded","decoration":"santa_hat"},
              "ambient":{"lightning":true,"vignette":0.45},
              "caption":"메리 크리스마스"
            }}
        """.trimIndent()
        val scene = (WireCodec.decodeServerEvent(raw) as ServerEvent.SceneChanged).scene
        assertEquals("snow", scene.id)
        assertEquals("winter", scene.theme)
        assertEquals(listOf(0xFF05060AL, 0xFF0B1020L), scene.bg)
        assertEquals(listOf(0xFF7CD6F4L, 0xFF9B8CFFL, 0xFFFF9EC7L), scene.orb)
        assertEquals(0xFFF2F4FFL, scene.text)
        assertEquals(0xFF7CD6F4L, scene.accent)
        assertEquals("snow", scene.particles)
        assertEquals(0.6, scene.density, 1e-9)
        assertEquals(0.4, scene.speed, 1e-9)
        assertEquals(0.1, scene.wind, 1e-9)
        assertEquals("blob", scene.orbShape)
        assertEquals(0.8, scene.energy, 1e-9)
        assertEquals("rounded", scene.font)
        assertEquals("santa_hat", scene.decoration)
        assertTrue(scene.lightning)
        assertEquals(0.45, scene.vignette, 1e-9)
        assertEquals("메리 크리스마스", scene.caption)
    }

    @Test
    fun partialSceneFallsBackToDefaults() {
        val scene = (WireCodec.decodeServerEvent("""{"type":"scene","scene":{"id":"x","theme":"dark"}}""")
                as ServerEvent.SceneChanged).scene
        val def = Scene()
        assertEquals("x", scene.id)
        assertEquals("dark", scene.theme)
        assertEquals(def.bg, scene.bg)
        assertEquals(def.orb, scene.orb)
        assertEquals(def.text, scene.text)
        assertEquals(def.accent, scene.accent)
        assertEquals(def.particles, scene.particles)
        assertEquals(def.orbShape, scene.orbShape)
        assertEquals(def.font, scene.font)
        assertEquals(def.decoration, scene.decoration)
        assertFalse(scene.lightning)
        assertNull(scene.caption)
        assertNull(WireCodec.decodeServerEvent("""{"type":"scene"}"""))
    }

    @Test
    fun decodesMusicOfferPlayQueueStop() {
        val offer = WireCodec.decodeServerEvent(
            """{"type":"music","action":"offer","track":null,"tracks":[
                {"id":"tr1","title":"겨울 잠","artist":"벨로디","duration_ms":185000,"url":"/media/tr1","thumbnail":"/thumb/tr1.jpg","lyrics":[{"t_ms":1500,"text":"첫 줄"},{"t_ms":200,"text":"도입"}]}
            ]}""",
        ) as ServerEvent.Music
        assertEquals("offer", offer.action)
        assertNull(offer.track)
        assertEquals(1, offer.tracks.size)
        val track = offer.tracks[0]
        assertEquals("tr1", track.id)
        assertEquals("겨울 잠", track.title)
        assertEquals("벨로디", track.artist)
        assertEquals(185000L, track.durationMs)
        assertEquals("/media/tr1", track.url)
        assertEquals("/thumb/tr1.jpg", track.thumbnail)
        assertEquals(listOf(LyricLine(200L, "도입"), LyricLine(1500L, "첫 줄")), track.lyrics)

        val play = WireCodec.decodeServerEvent(
            """{"type":"music","action":"play","track":{"id":"tr1","title":"겨울 잠","artist":"벨로디","duration_ms":1000,"url":"http://h/media/tr1"},"tracks":[]}""",
        ) as ServerEvent.Music
        assertEquals("play", play.action)
        assertEquals("tr1", play.track?.id)

        val queue = WireCodec.decodeServerEvent(
            """{"type":"music","action":"queue","tracks":[{"id":"tr2","title":"봄","artist":"벨로디"}]}""",
        ) as ServerEvent.Music
        assertEquals("queue", queue.action)
        assertNull(queue.track)
        assertEquals("tr2", queue.tracks.single().id)

        val stop = WireCodec.decodeServerEvent("""{"type":"music","action":"stop","track":null,"tracks":[]}""")
                as ServerEvent.Music
        assertEquals("stop", stop.action)
        assertTrue(stop.tracks.isEmpty())
    }

    @Test
    fun unknownTypesAndMalformedJsonAreIgnored() {
        assertNull(WireCodec.decodeServerEvent("""{"type":"something_new","x":1}"""))
        assertNull(WireCodec.decodeServerEvent("""{"no_type":1}"""))
        assertNull(WireCodec.decodeServerEvent("{broken"))
        assertNull(WireCodec.decodeServerEvent(""))
        assertNull(WireCodec.decodeServerEvent("null"))
        assertNull(WireCodec.decodeServerEvent("[]"))
        assertNull(WireCodec.decodeServerEvent("42"))
        assertNotNull(WireCodec.decodeServerEvent("""{"type":"state","state":"???"}"""))
        assertEquals(
            VoiceState.IDLE,
            (WireCodec.decodeServerEvent("""{"type":"state","state":"???"}""") as ServerEvent.StateChanged).state
        )
    }

    @Test
    fun parsesHexColors() {
        assertEquals(0xFF7CD6F4L, WireCodec.parseColor("#7cd6f4"))
        assertEquals(0xFFABCDEFL, WireCodec.parseColor("#ABCDEF"))
        assertEquals(0x80112233L, WireCodec.parseColor("#80112233"))
        assertNull(WireCodec.parseColor("7cd6f4"))
        assertNull(WireCodec.parseColor("#12345"))
        assertNull(WireCodec.parseColor("#gggggg"))
        assertNull(WireCodec.parseColor(null))
    }
}
