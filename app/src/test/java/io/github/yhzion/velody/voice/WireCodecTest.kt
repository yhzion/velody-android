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
        assertFalse("the gateway takes a phone that says nothing of it for one that waits for a call", json.getBoolean("wake"))
        assertEquals(true, json.get("android_lookups"))
        val loc = json.getJSONObject("location")
        assertEquals(37.5, loc.getDouble("lat"), 1e-9)
        assertEquals(127.0, loc.getDouble("lon"), 1e-9)
        assertEquals(12.5, loc.getDouble("accuracy"), 1e-9)

        val noLoc = JSONObject(WireCodec.hello("d", "1", Mode.IDLE, null))
        assertEquals("idle", noLoc.getString("mode"))
        assertTrue(noLoc.isNull("location"))
        assertFalse("no playback reference is not claimed", noLoc.getBoolean("aecho"))
    }

    @Test
    fun phoneLookupIsNotATaskAndItsReceiptDoesNotDiscloseTheAnswer() {
        val words = "  내일 첫 알람이 몇 시야?  "
        fun lookup(id: Any = "one", text: Any = words) = JSONObject()
            .put("type", "android_lookup").put("id", id).put("text", text)
        fun decode(frame: JSONObject) = WireCodec.decodeServerEvent(frame.toString(), 51)
        val event = decode(lookup()) as ServerEvent.AndroidLookup
        assertEquals("one", event.id)
        assertEquals(words, event.text)
        assertEquals(51L, event.origin)
        assertFalse("The diagnostic string must not start printing private questions", event.toString().contains(words))
        for (id in listOf(4, "", "bad id", "q".repeat(65))) assertNull(decode(lookup(id)))
        for (text in listOf(true, "\n", "vr1:secret", "a".repeat(1601))) assertNull(decode(lookup(text = text)))
        assertNull(decode(lookup().put("action", "start")))
        assertNull(decode(lookup().put("speak", true)))
        assertNull(decode(lookup().apply { remove("text") }))
        for (speak in listOf(false, true)) {
            val frame = JSONObject(WireCodec.androidLookupDone(event.id, speak))
            assertEquals("android_lookup_done", frame.getString("type"))
            assertEquals(event.id, frame.getString("id"))
            assertEquals(if (speak) setOf("type", "id", "speak") else setOf("type", "id"), frame.keys().asSequence().toSet())
            if (speak) assertEquals(true, frame.get("speak"))
        }
    }

    @Test
    fun androidTaskDraftIsBoundedTypedAndNeverTheStatePayload() {
        fun draft(id: Any = "t7", action: Any = "start", text: Any = "  목록\nBébé  ") = JSONObject()
            .put("type", "android_task").put("id", id).put("action", action).put("text", text)
        fun decode(obj: JSONObject) = WireCodec.decodeServerEvent(obj.toString(), 27)
        for (action in listOf("start", "guide", "cancel")) {
            val accepted = decode(draft(action = action)) as ServerEvent.AndroidTask
            assertEquals("  목록\nBébé  ", accepted.text)
            assertEquals(27L, accepted.origin)
            assertEquals(action, accepted.action)
            assertFalse(accepted.toString().contains("Bébé"))
        }
        assertNotNull(decode(draft(id = "q".repeat(64), text = "z".repeat(1600))))
        for (id in listOf(4, "", "x\t", "가", "q".repeat(65))) assertNull(decode(draft(id = id)))
        for (text in listOf(3, "\n  ", "x\t", "z".repeat(1601), "vr1:invite")) assertNull(decode(draft(text = text)))
        assertNull(decode(draft(action = "share")))
        assertNull(decode(draft().put("target", "phone")))
        assertNull(decode(draft().apply { remove("text") }))
        assertTrue(runCatching { WireCodec.androidTaskState("t7", "Bébé") }.isFailure)
        assertFalse(JSONObject(WireCodec.androidTaskState("t7", "blocked")).has("reason"))
        assertEquals("press", JSONObject(WireCodec.androidTaskState("t7", "blocked", press = true)).getString("reason"))
        assertTrue(runCatching { WireCodec.androidTaskState("t7", "reply", press = true) }.isFailure)
    }

    @Test
    fun onlyTheBooleanOnThisWelcomeAndAContentFreeEndCount() {
        fun welcome(field: String) = WireCodec.decodeServerEvent(
            """{"type":"welcome","features":["android_task_speech"]$field}""", 17,
        ) as ServerEvent.Welcome
        assertFalse(welcome("").taskSpeech)
        assertFalse(welcome("").androidTools)
        for (bad in listOf("false", "1", "null", "\"true\"", "[true]")) {
            assertFalse(welcome(",\"android_task_speech\":$bad").taskSpeech)
            assertFalse(welcome(",\"android_tools\":$bad").androidTools)
        }
        val enabled = welcome(",\"android_task_speech\":true,\"android_tools\":true")
        assertTrue(enabled.taskSpeech)
        assertTrue(enabled.androidTools)
        assertEquals(17L, enabled.origin)
        val featureOnly = WireCodec.decodeServerEvent("""{"type":"welcome","features":["android_tools"]}""", 18) as ServerEvent.Welcome
        assertFalse("a features entry is not the welcome capability", featureOnly.androidTools)
        assertEquals(listOf("android_tools"), featureOnly.features)
        fun end(fields: String) = WireCodec.decodeServerEvent("""{"type":"android_task_speech_end",$fields}""", 28)
        val ack = end(""""id":"t1"""") as ServerEvent.TaskSpeechEnd
        assertEquals("t1", ack.id)
        assertEquals(28L, ack.origin)
        for (bad in listOf("\"id\":4", "\"id\":\"\"", "\"id\":\"bad id\"", "\"id\":\"t1\",\"text\":\"x\"")) assertNull(end(bad))
    }


    @Test
    fun privateAnswerIsSeparateBoundedAtASentenceAndNeverSplitsASurrogate() {
        fun answer(text: String): String {
            val frame = JSONObject(WireCodec.androidTaskAnswer("t1", text))
            assertEquals(setOf("type", "id", "text"), frame.keys().asSequence().toSet())
            assertEquals("android_task_answer", frame.getString("type"))
            assertEquals("t1", frame.getString("id"))
            return frame.getString("text")
        }
        val exact = "  확인\n\"Bébé\"".padEnd(300)
        assertEquals(exact, answer(exact))
        val rest = " 나머지는 화면에 있어요."
        assertEquals("하나. 둘!$rest", answer("하나. 둘! " + "가".repeat(300)))
        val prefix = "가".repeat(299 - rest.length)
        assertEquals(prefix + rest, answer(prefix + "\ud840\udc00" + "가".repeat(30)))
        assertEquals(300, answer("가".repeat(1600)).length)
        for (bad in listOf(" ", "x\u0001", "\ud800", "VR1:code", "a".repeat(1601))) {
            assertTrue(runCatching { answer(bad) }.isFailure)
        }
        assertTrue(runCatching { WireCodec.androidTaskAnswer("a b", "답변") }.isFailure)
    }

    @Test
    fun encodesQuestionsAndAnswers() {
        val hello = JSONObject(WireCodec.hello("d", "1", Mode.CONTINUOUS, null, aecho = true))
        assertTrue(hello.getBoolean("aecho"))
        val mode = JSONObject(WireCodec.setMode(Mode.TAP, "orb_hold", true))
        assertTrue(mode.getBoolean("aecho"))
        assertFalse(JSONObject(WireCodec.setMode(Mode.TAP, "orb_hold")).has("aecho"))

        val answer = JSONObject(WireCodec.answer("q7", "네 하세요"))
        assertEquals("answer", answer.getString("type"))
        assertEquals("q7", answer.getString("id"))
        assertEquals("네 하세요", answer.getString("answer"))

        val json = """{"type":"question","id":"q7","text":"할까요?","buttons":[{"label":"네","answer":"네 하세요"},{"label":"아니요"},{"answer":"아니요"}]}"""
        val asked = WireCodec.decodeServerEvent(json) as ServerEvent.Question
        assertEquals("q7", asked.id)
        assertEquals("할까요?", asked.text)
        assertEquals(listOf(Choice("네", "네 하세요"), Choice("아니요", "아니요")), asked.buttons)
        assertFalse(asked.done)
        val over = WireCodec.decodeServerEvent("""{"type":"question","id":"q7","done":true}""") as ServerEvent.Question
        assertTrue(over.done)

        val state = UiState().after(asked)
        assertEquals(Question("q7", "할까요?", asked.buttons), state.question)
        assertEquals("the end of another question leaves it", state.question, state.after(over.copy(id = "old")).question)
        assertNull(state.after(over).question)
        assertNull("the conversation ends with the link", state.linked(Connection.OFFLINE).question)
    }

    @Test
    fun aWayIsFollowedAsTheGatewayAsks() {
        assertEquals(ServerEvent.Navigation(true), WireCodec.decodeServerEvent("""{"type":"navigation","on":true}"""))
        assertEquals(ServerEvent.Navigation(false), WireCodec.decodeServerEvent("""{"type":"navigation","on":false}"""))
        val hello = JSONObject(WireCodec.hello("d", "1", Mode.IDLE, null, navigating = true))
        assertTrue("this phone can follow a way", hello.getBoolean("navigation"))
        assertTrue(hello.getBoolean("navigating"))
        val moving = JSONObject(WireCodec.location(37.1, 127.2, 8.0, speed = 12.5, heading = 90.0))
        assertEquals(12.5, moving.getDouble("speed"), 1e-9)
        assertEquals(90.0, moving.getDouble("heading"), 1e-9)
        assertFalse(JSONObject(WireCodec.location(37.1, 127.2, 8.0)).has("heading"))
        assertFalse(JSONObject(WireCodec.location(37.1, 127.2, 8.0)).has("car"))
        assertTrue(JSONObject(WireCodec.location(37.1, 127.2, 8.0, car = true)).getBoolean("car"))
    }

    @Test
    fun encodesControlMessages() {
        val setMode = JSONObject(WireCodec.setMode(Mode.CONTINUOUS, "orb_unmute"))
        assertEquals("set_mode", setMode.getString("type"))
        assertEquals("continuous", setMode.getString("mode"))
        assertEquals("orb_unmute", setMode.getString("reason"))
        assertEquals("release", JSONObject(WireCodec.release()).getString("type"))

        val location = JSONObject(WireCodec.location(37.1, 127.2, 8.0))
        assertEquals("location", location.getString("type"))
        assertEquals(37.1, location.getDouble("lat"), 1e-9)
        assertEquals(127.2, location.getDouble("lon"), 1e-9)
        assertEquals(8.0, location.getDouble("accuracy"), 1e-9)

        val say = JSONObject(WireCodec.say("내일은 \"어때\"?"))
        assertEquals("say", say.getString("type"))
        assertEquals("내일은 \"어때\"?", say.getString("text"))

        val video = JSONObject(WireCodec.video(true))
        assertEquals("video", video.getString("type"))
        assertTrue(video.getBoolean("playing"))

        assertEquals("models", JSONObject(WireCodec.models()).getString("type"))

        val setModel = JSONObject(WireCodec.setModel("mind", "p/m"))
        assertEquals("set_model", setModel.getString("type"))
        assertEquals("mind", setModel.getString("slot"))
        assertEquals("p/m", setModel.getString("id"))

        assertEquals("connectors", JSONObject(WireCodec.connectors()).getString("type"))
        val setConnector = JSONObject(WireCodec.setConnector("company", "mail", true))
        assertEquals("set_connector company mail true", listOf("type", "id", "name", "on").joinToString(" ") { setConnector.get(it).toString() })

        assertEquals("connect microsoft", JSONObject(WireCodec.connect("microsoft")).run { getString("type") + " " + getString("id") })
        assertEquals("disconnect microsoft", JSONObject(WireCodec.disconnect("microsoft")).run { getString("type") + " " + getString("id") })
        val signedIn = JSONObject(WireCodec.signedIn(mapOf("state" to "s", "code" to "c")))
        assertEquals("signed_in s c", listOf("type", "state", "code").joinToString(" ") { signedIn.getString(it) })

        val music = JSONObject(WireCodec.music("pause"))
        assertEquals("music", music.getString("type"))
        assertEquals("pause", music.getString("action"))

        val playback = JSONObject(WireCodec.playback("track-9", 1234L, true))
        assertEquals("playback", playback.getString("type"))
        assertEquals("track-9", playback.getString("track_id"))
        assertEquals(1234L, playback.getLong("position_ms"))
        assertTrue(playback.getBoolean("playing"))
        val tail = JSONObject(WireCodec.playback("track-9", 1000, true, 1, "track-3", "first"))
        assertEquals(1, tail.getInt("remaining"))
        assertEquals("track-3", tail.getString("next_id"))
        assertEquals("first", tail.getString("playlist"))
        assertFalse(playback.has("remaining"))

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

        val user = WireCodec.decodeServerEvent("""{"type":"user_text","text":"브리핑 해줘","final":true}""")
                as ServerEvent.UserText
        assertEquals("브리핑 해줘", user.text)
        assertNull(user.sentence)

        val numbered = WireCodec.decodeServerEvent("""{"type":"user_text","text":"브리핑 해 줘","final":true,"seq":7}""")
                as ServerEvent.UserText
        assertEquals(7L, numbered.sentence)

        val models = WireCodec.decodeServerEvent(
            """{"type":"models","items":[{"id":"p/m","name":"엠","provider":"피"}],"roles":[{"id":"mind","title":"대화","about":"대답해요."},{"id":"song","title":"노래","about":"연출해요."}],"current":{"mind":"p/m","song":"q/n"},"error":null}""",
        ) as ServerEvent.Models
        assertEquals(
            ModelCatalog(
                items = listOf(ModelItem("p/m", "엠", "피")),
                roles = listOf(ModelRole("mind", "대화", "대답해요."), ModelRole("song", "노래", "연출해요.")),
                current = mapOf("mind" to "p/m", "song" to "q/n"),
            ),
            models.catalog,
        )

        val connectors = WireCodec.decodeServerEvent(
            """{"type":"connectors","items":[{"id":"company","name":"회사 메일과 일정","by":"Microsoft 365, Claude를 통해","about":"읽기만 해요.","state":"off","status":"로그인 풀림","note":"다시 로그인하면 돼요.","read":"5분 전에 읽었어요","reads":[{"id":"mail","title":"메일","on":true},{"id":"calendar","title":"일정"}],"account":"boss@company.example","trouble":"안 됐어요.","connect":"연결","disconnect":"연결 끊기","again":"다시 확인","share":"승인해 주세요."},{"id":"later","name":"나중에 생길 것","something_new":1}]}""",
        ) as ServerEvent.Connectors
        assertEquals(
            Connector(
                "company", "회사 메일과 일정", "Microsoft 365, Claude를 통해", "읽기만 해요.", "off", "로그인 풀림", "다시 로그인하면 돼요.", "5분 전에 읽었어요",
                listOf(ConnectorRead("mail", "메일", true), ConnectorRead("calendar", "일정", false)),
                "boss@company.example", "안 됐어요.", "연결", "연결 끊기", "다시 확인", "승인해 주세요.",
            ),
            connectors.items.first(),
        )
        assertEquals("another service needs no new app", "나중에 생길 것", connectors.items.last().name)

        assertEquals(ServerEvent.SignIn("https://login.example/x"), WireCodec.decodeServerEvent("""{"type":"sign_in","id":"microsoft","url":"https://login.example/x"}"""))
        for (url in listOf("http://login.example", "intent://x", "")) assertNull(WireCodec.decodeServerEvent("""{"type":"sign_in","id":"microsoft","url":"$url"}"""))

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
        assertEquals(185000L, track.durationMs)
        assertEquals("/media/tr1", track.url)
        assertEquals("겨울 잠", track.title)
        assertEquals("벨로디", track.artist)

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

    @Test
    fun onlyACarIsNamedOne() {
        assertTrue(JSONObject(WireCodec.aecho(AudioInUse(true, "bt_sco", "bt_sco", inCar = true))).getBoolean("car"))
        assertFalse(JSONObject(WireCodec.aecho(AudioInUse(true, "bt_sco", "bt_sco"))).has("car"))
    }

    @Test
    fun retainsThumbnailForMediaMetadata() {
        val event = WireCodec.decodeServerEvent(
            """{"type":"music","action":"play","track":{"id":"tr1","title":"Song","artist":"Artist","thumbnail":"https://img.example/art.jpg"},"tracks":[]}""",
        ) as ServerEvent.Music
        assertEquals("https://img.example/art.jpg", event.track?.thumbnail)
        assertNull(WireCodec.parseTrack(JSONObject("""{"id":"tr2"}"""))?.thumbnail)
        assertNull(WireCodec.parseTrack(JSONObject("""{"id":"tr3","thumbnail":7}"""))?.thumbnail)
    }
    @Test
    fun helloOptsIntoAndroidToolsOnlyFromTheWelcomeBoolean() {
        val legacy = JSONObject(WireCodec.hello("d", "1", Mode.IDLE, null))
        assertFalse(legacy.has("android_tools"))
        assertEquals(true, legacy.get("android_tasks"))
        assertEquals(true, legacy.get("android_lookups"))

        val featureOnly = JSONObject(WireCodec.hello("d", "1", Mode.IDLE, null, features = listOf("android_tools")))
        assertFalse("a legacy features entry cannot enable native tools", featureOnly.has("android_tools"))
        val enabled = JSONObject(
            WireCodec.hello("d", "1", Mode.IDLE, null, features = listOf("android_task_press"), androidTools = true),
        )
        assertEquals(true, enabled.get("android_tools"))
        assertEquals(true, enabled.get("android_tasks"))
        assertEquals(true, enabled.get("android_lookups"))
    }


    @Test
    fun phoneToolOfferIsClosedOpaqueAndStrict() {
        fun offer(raw: String) = WireCodec.decodeServerEvent(raw, 51)
        val read = offer("""{"type":"phone_offer","id":"D","nonce":"N","authorization":"read"}""")
                as ServerEvent.PhoneToolOffer
        assertEquals("D", read.id)
        assertEquals("N", read.nonce)
        assertEquals(PhoneToolMode.READ, read.mode)
        assertEquals(51L, read.origin)
        val write = offer("""{"type":"phone_offer","id":"%2F+./!","nonce":"~","authorization":"write"}""")
                as ServerEvent.PhoneToolOffer
        assertEquals(PhoneToolMode.WRITE, write.mode)
        val max = offer("""{"type":"phone_offer","id":"${"x".repeat(64)}","nonce":"!","authorization":"read"}""")
        assertNotNull(max)

        for (id in listOf("", "a b", "한", "x".repeat(65), "\u007f")) {
            assertNull(offer("""{"type":"phone_offer","id":"$id","nonce":"N","authorization":"read"}"""))
            assertNull(offer("""{"type":"phone_offer","id":"D","nonce":"$id","authorization":"read"}"""))
        }
        for (field in listOf("proposal", "action", "arguments", "intent", "uri", "class", "shell", "text", "extra")) {
            assertNull(offer("""{"type":"phone_offer","id":"D","nonce":"N","authorization":"read","$field":"가상"}"""))
        }
        assertNull(offer("""{"type":"phone_offer","id":"D","id":"E","nonce":"N","authorization":"read"}"""))
        assertNull(offer("""{"type":"phone_offer","id":"D","nonce":"N","nonce":"M","authorization":"read"}"""))
        assertNull(offer("""{'type':'phone_offer','id':'D','nonce':'N','authorization':'read'}"""))
        assertNull(offer("""{"type":"phone_offer","id":"D","nonce":"N","authorization":"approved"}"""))
        assertNull(offer("""{"type":"phone_offer","id":"D","nonce":"N","authorization":1}"""))
    }

    @Test
    fun phoneToolResponsesCarryOnlyDecisionState() {
        for (mode in PhoneToolMode.values()) {
            val request = JSONObject(WireCodec.phoneToolRequest("D", mode))
            assertEquals(setOf("type", "id", "authorization"), request.keys().asSequence().toSet())
            assertEquals("phone_request", request.getString("type"))
            assertEquals("D", request.getString("id"))
            assertEquals(mode.wire, request.getString("authorization"))
        }
        val ready = JSONObject(WireCodec.phoneToolReady("D", "N", PhoneToolMode.WRITE))
        assertEquals(setOf("type", "id", "nonce", "authorization"), ready.keys().asSequence().toSet())
        assertEquals("phone_ready", ready.getString("type"))
        assertEquals("write", ready.getString("authorization"))

        for (approval in PhoneToolApproval.values()) {
            val frame = JSONObject(WireCodec.phoneToolApproval("D", "N", approval))
            assertEquals(setOf("type", "id", "nonce", "authorization"), frame.keys().asSequence().toSet())
            assertEquals("phone_approval", frame.getString("type"))
            assertEquals(approval.wire, frame.getString("authorization"))
        }
        for (result in PhoneToolResult.values()) {
            val frame = JSONObject(WireCodec.phoneToolCompletion("D", "N", result))
            assertEquals(setOf("type", "id", "nonce", "result"), frame.keys().asSequence().toSet())
            assertEquals("phone_completion", frame.getString("type"))
            assertEquals(result.wire, frame.getString("result"))
        }
        for (bad in listOf("", "a b", "한", "x".repeat(65), "\u007f")) {
            assertTrue(runCatching { WireCodec.phoneToolRequest(bad, PhoneToolMode.WRITE) }.isFailure)
            assertTrue(runCatching { WireCodec.phoneToolReady(bad, "N", PhoneToolMode.READ) }.isFailure)
            assertTrue(runCatching { WireCodec.phoneToolApproval("D", bad, PhoneToolApproval.APPROVED) }.isFailure)
            assertTrue(runCatching { WireCodec.phoneToolCompletion("D", bad, PhoneToolResult.VERIFIED) }.isFailure)
        }
    }

}
