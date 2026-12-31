package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.Choice
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Heard
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.MusicState
import io.github.yhzion.velody.voice.Playlist
import io.github.yhzion.velody.voice.PlaylistEntry
import io.github.yhzion.velody.voice.Question
import io.github.yhzion.velody.voice.Settings
import io.github.yhzion.velody.voice.Track
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceState
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.currentTime
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StageLinkTest {
    private val stage = StageAddress.of(Settings(serverHost = "100.97.34.29", token = "a b&c"), "samsung SM-F971N")!!

    /** The messages inside one script, as the page would receive them. */
    private fun messages(script: String?): List<JSONObject> {
        if (script == null) return emptyList()
        val list = script.removePrefix("for(const m of").removeSuffix(")window.velody.receive(m)")
        return JSONArray(list).let { a -> List(a.length()) { a.getJSONObject(it) } }
    }

    private fun types(script: String?) = messages(script).map { it.getString("type") }

    // ---- address and origin ----

    @Test
    fun `the page is asked from the stage port with app, device and token`() {
        assertEquals("http://100.97.34.29:8122", stage.origin)
        assertEquals("http://100.97.34.29:8122/?app=1&device=samsung%20SM-F971N&token=a%20b%26c", stage.url)
        val secure = StageAddress.of(Settings(serverHost = "https://velody.example:9000/", token = "t"), "d")!!
        assertEquals("https://velody.example:8122", secure.origin)
    }

    @Test
    fun `without a token the page is asked without it`() {
        val open = StageAddress.of(Settings(serverHost = "host", token = " "), "d")!!
        assertEquals("http://host:8122", open.origin)
        assertEquals("http://host:8122/?app=1&device=d", open.url)
        assertNull(StageAddress.of(Settings(serverHost = "bad host", token = ""), "d"))
    }

    @Test
    fun `a pasted address with a path still gives a clean origin`() {
        for (host in listOf("ws://100.97.34.29:8121/v1/voice?token=x", "100.97.34.29/health", "me@100.97.34.29")) {
            assertEquals(host, "http://100.97.34.29:8122", StageAddress.of(Settings(serverHost = host, token = "t"), "d")!!.origin)
        }
    }

    @Test
    fun `the token never reaches the log`() {
        val line = stage.redact("WebSocket connection to 'ws://100.97.34.29:8122/ws?app=1&token=a%20b%26c' failed at ${stage.url} line 3")
        assertEquals("WebSocket connection to 'ws://100.97.34.29:8122/ws?app=1&token=…' failed at http://100.97.34.29:8122/?app=1&device=samsung%20SM-F971N&token=… line 3", line)
    }

    @Test
    fun `only the exact stage origin stays inside`() {
        assertTrue(stage.owns("http://100.97.34.29:8122/?replay=x"))
        for (other in listOf(
            "https://100.97.34.29:8122/", "http://100.97.34.29:8121/", "http://100.97.34.29.evil.example:8122/",
            "http://100.97.34.29:8122@evil.example/", "https://www.youtube.com/watch?v=x", "javascript:alert(1)", "file:///etc/hosts",
        )) assertFalse(other, stage.owns(other))
    }

    @Test
    fun `only the page's own whole address means that it begins anew`() {
        assertTrue(stage.isPage(stage.url))
        assertTrue("as the web engine writes it", stage.isPage("http://100.97.34.29:8122/?app=1&device=samsung%20SM-F971N&token=a%20b%26c"))
        for (other in listOf(
            "http://100.97.34.29:8122/", "http://100.97.34.29:8122/?app=1&device=samsung%20SM-F971N&token=other", "${stage.url}&replay=x",
            stage.url.replace("8122/", "8122/media/a.html"), stage.url.replace("http:", "https:"), stage.url.replace("8122", "8121"),
            stage.url.replace("100.97.34.29", "evil.example"), "about:blank", "",
        )) assertFalse(other, stage.isPage(other))
    }

    @Test
    fun `clear text loads from the configured host alone`() {
        assertTrue(stage.mayLoad("http://100.97.34.29:8122/media/materials/a.jpg"))
        assertTrue(stage.mayLoad("https://i.ytimg.com/vi/x/hq.jpg"))
        assertFalse(stage.mayLoad("http://i.ytimg.com/vi/x/hq.jpg"))
    }

    @Test
    fun `only a YouTube player may be framed`() {
        assertTrue(stage.mayFrame("https://www.youtube.com/embed/x", stage.url))
        assertTrue(stage.mayFrame("https://www.youtube-nocookie.com/embed/x", null))
        for (from in listOf(null, stage.url, "https://evil.example/")) {
            assertFalse(stage.mayFrame("http://www.youtube.com/embed/x", from))
            assertFalse(stage.mayFrame("https://youtube.com.evil.example/embed/x", from))
            assertFalse(stage.mayFrame("https://notyoutube.com/embed/x", from))
        }
        assertTrue("the player's own frames", stage.mayFrame("https://ads.example/", "https://www.youtube.com/"))
    }

    // ---- page -> app ----

    @Test
    fun `page messages are understood and nonsense is dropped`() {
        assertEquals(PageMessage.Ready, PageMessage.parse("""{"type":"ready"}"""))
        assertEquals(PageMessage.Tap, PageMessage.parse("""{"type":"tap"}"""))
        assertEquals(PageMessage.Say("내일은 어때?"), PageMessage.parse("""{"type":"say","text":" 내일은 어때? "}"""))
        assertEquals(PageMessage.Music("next"), PageMessage.parse("""{"type":"music","action":"next"}"""))
        assertEquals(PageMessage.SelectTrack(1, 3), PageMessage.parse("""{"type":"selectTrack","current":1,"entry":3}"""))
        assertNull(PageMessage.parse("""{"type":"selectTrack","entry":2}"""))
        assertNull(PageMessage.parse("""{"type":"selectTrack","current":1,"entry":-1}"""))
        assertNull("no page lets her read his mail", PageMessage.parse("""{"type":"set_connector","id":"company","name":"mail","on":true}"""))
        assertEquals(PageMessage.Video(true), PageMessage.parse("""{"type":"video","playing":true}"""))
        assertEquals(PageMessage.Sing(true), PageMessage.parse("""{"type":"sing","on":true}"""))
        assertEquals(PageMessage.OnAir(true), PageMessage.parse("""{"type":"onair","on":true}"""))
        assertEquals(PageMessage.Ink(0xFF102030L), PageMessage.parse("""{"type":"ink","color":"#102030"}"""))
        assertEquals(PageMessage.Answer("q1", "네 하세요"), PageMessage.parse("""{"type":"answer","id":"q1","answer":" 네 하세요 "}"""))
        for (bad in listOf(
            "", "null", "{", """{"type":"say","text":"  "}""", """{"type":"video"}""", """{"type":"ink","color":"red"}""", """{"type":"eval"}""",
            """{"type":"hold"}""", // the page still says it for older apps; this one hears the hold itself
        )) assertNull(bad, PageMessage.parse(bad))
    }

    @Test
    fun `the state of the broadcast and of the rest is taken in real booleans alone`() {
        assertEquals(PageMessage.Casting(enabled = true, watching = false), PageMessage.parse("""{"type":"broadcast","enabled":true,"watching":false}"""))
        assertEquals(PageMessage.Casting(enabled = false, watching = true), PageMessage.parse("""{"type":"broadcast","enabled":false,"watching":true}"""))
        assertEquals(PageMessage.Standby(true), PageMessage.parse("""{"type":"standby","idle":true}"""))
        assertEquals(PageMessage.Standby(false), PageMessage.parse("""{"type":"standby","idle":false}"""))
        assertEquals(PageMessage.Standby(idle = false, song = true), PageMessage.parse("""{"type":"standby","idle":false,"song":true}"""))
        assertEquals(PageMessage.Standby(idle = true, song = false), PageMessage.parse("""{"type":"standby","idle":true,"song":false}"""))
        for (bad in listOf(
            """{"type":"broadcast"}""", """{"type":"broadcast","enabled":true}""", """{"type":"broadcast","watching":true}""",
            """{"type":"broadcast","enabled":"true","watching":false}""", """{"type":"broadcast","enabled":true,"watching":1}""",
            """{"type":"broadcast","enabled":null,"watching":false}""", """{"type":"broadcast","enabled":[true],"watching":false}""",
            """{"type":"standby"}""", """{"type":"standby","idle":"false"}""", """{"type":"standby","idle":0}""", """{"type":"standby","idle":null}""",
            """{"type":"standby","idle":false,"song":"true"}""", """{"type":"standby","idle":false,"song":1}""", """{"type":"standby","idle":false,"song":null}""",
        )) assertNull(bad, PageMessage.parse(bad))
    }

    // ---- app -> page ----

    @Test
    fun `a new page hears the whole present state, but no old words and no silence of music`() {
        val feed = StageFeed()
        val ui = UiState(
            connection = Connection.ONLINE, mode = Mode.TAP, state = VoiceState.SPEAKING, micLevel = 0.004f, voiceLevel = 0.057f,
            voiceWave = FloatArray(32) { 1f }, heard = Heard("오늘 비 와?", 3),
        )
        feed.restart(ui)
        val told = messages(feed.next(ui, visible = true))
        assertEquals(listOf("visible", "link", "voice"), told.map { it.getString("type") })
        assertTrue(told[1].getBoolean("online"))
        val voice = told[2]
        assertEquals("speaking", voice.getString("state"))
        assertEquals("tap", voice.getString("mode"))
        assertEquals(0.0, voice.getDouble("mic"), 1e-9)
        assertEquals(0.06, voice.getDouble("voice"), 1e-9)
        assertEquals(32, voice.getJSONArray("micWave").length())
        assertEquals(1.0, voice.getJSONArray("voiceWave").getDouble(31), 1e-9)
        assertNull("nothing changed", feed.next(ui.copy(micWave = FloatArray(32)), visible = true))
    }

    @Test
    fun `a moving voice does not repeat the music, and the end of a song is told`() {
        val feed = StageFeed()
        val song = MusicState(Track("""a"b"""), playing = true, positionMs = 250, previous = true, next = true, shuffle = true, repeatOne = true)
        val ui = UiState(music = song)
        feed.restart(ui)
        val first = messages(feed.next(ui, true)).single { it.getString("type") == "music" }
        assertEquals("""a"b""", first.getString("id"))
        assertEquals(250, first.getInt("position"))
        assertTrue(first.getBoolean("playing"))
        for (flag in listOf("previous", "next", "shuffle", "repeatOne")) assertTrue(first.getBoolean(flag))
        assertEquals(listOf("voice"), types(feed.next(ui.copy(voiceLevel = 0.5f), true)))
        assertEquals(listOf("music"), types(feed.next(ui.copy(voiceLevel = 0.5f, music = song.copy(positionMs = 500)), true)))
        val end = messages(feed.next(ui.copy(voiceLevel = 0.5f, music = MusicState()), true)).single()
        assertEquals("", end.getString("id"))
        assertFalse(end.getBoolean("playing"))
    }

    @Test
    fun `the page gets the list on changes and reload but no media urls or repeated lists on ticks`() {
        val feed = StageFeed()
        val song = Track("now", 62000, "private-url", "\"Hello\"", "artist", "private-token")
        val list = Playlist(1, listOf(PlaylistEntry(1, song), PlaylistEntry(2, Track("later"))))
        val ui = UiState(music = MusicState(song, true, playlist = list))
        repeat(2) {
            feed.restart(ui)
            val listing = messages(feed.next(ui, true)).single { it.getString("type") == "playlist" }
            assertFalse(listing.toString().contains("private-"))
            assertEquals(song.title, listing.getJSONArray("entries").getJSONObject(0).getString("title"))
            assertEquals(listOf("music"), types(feed.next(ui.copy(music = ui.music.copy(positionMs = 500)), true)))
        }
    }

    @Test
    fun `corrected words keep their number and cannot break out of the script`() {
        val feed = StageFeed()
        feed.restart(UiState())
        feed.next(UiState(), true)
        val words = "\"]){alert(1)}</script>\n\\"
        assertEquals(words, messages(feed.next(UiState(heard = Heard(words, 1)), true)).single().getString("text"))
        assertEquals(1, messages(feed.next(UiState(heard = Heard("고친 말", 1)), true)).single().getInt("seq"))
    }

    @Test
    fun `out of sight the page is left alone and catches up on return`() {
        val feed = StageFeed()
        feed.restart(UiState())
        feed.next(UiState(), true)
        assertEquals(listOf("visible"), types(feed.next(UiState(), false)))
        val later = UiState(connection = Connection.ONLINE, voiceLevel = 0.4f)
        assertNull(feed.next(later, false))
        assertEquals(listOf("visible", "link", "voice"), types(feed.next(later, true)))
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun `a fast voice is told at most thirty times a second, always at its newest`() = runTest {
        val feed = StageFeed().apply { restart(UiState()) }
        val states = MutableStateFlow(UiState())
        val visible = MutableStateFlow(true)
        val at = ArrayList<Long>()
        var last = ""
        val following = launch { feed.follow(states, visible) { at += currentTime; last = it } }
        runCurrent()
        repeat(200) { i -> // one second of levels every 5 ms
            states.value = UiState(voiceLevel = (i % 100) / 100f)
            delay(5)
        }
        delay(StageFeed.TICK_MS)
        val sent = at.size
        assertTrue("$sent scripts in a second", sent in 25..32)
        assertTrue(at.zipWithNext().all { (a, b) -> b - a >= StageFeed.TICK_MS })
        assertEquals(0.99, messages(last).single().getDouble("voice"), 1e-9)
        delay(5_000)
        assertEquals("silence costs nothing", sent, at.size)
        visible.value = false
        delay(100)
        assertEquals("out of sight nothing listens", 0, states.subscriptionCount.value)
        following.cancelAndJoin()
    }

    @Test
    fun `the page gets a waiting question above its screen, and the end of it`() {
        val buttons = listOf(Choice("네", "네 하세요"), Choice("아니요", "아니요 하지 마세요"))
        val asked = UiState(connection = Connection.ONLINE, mode = Mode.CONTINUOUS).copy(
            question = Question("q7", "정말 \"할까요\"?", buttons),
        )
        // A page that arrives while the question waits gets it; one that arrives with none hears nothing of it.
        val late = StageFeed()
        val put = messages(late.next(asked, visible = true)).single { it.getString("type") == "question" }
        assertEquals("q7", put.getString("id"))
        assertEquals("정말 \"할까요\"?", put.getString("text"))
        val shown = put.getJSONArray("buttons")
        assertEquals(buttons, (0 until shown.length()).map { Choice(shown.getJSONObject(it).getString("label"), shown.getJSONObject(it).getString("answer")) })
        assertFalse("the same question is not told twice", types(late.next(asked, visible = true)).contains("question"))
        val over = messages(late.next(asked.copy(question = null), visible = true)).single { it.getString("type") == "question" }
        assertTrue(over.getBoolean("done"))

        val none = StageFeed()
        none.restart(asked.copy(question = null))
        assertFalse(types(none.next(asked.copy(question = null), visible = true)).contains("question"))
    }

    @Test
    fun `the page hears how warm the phone is`() {
        val told = JSONObject(heatScript(3).removePrefix("window.velody.receive(").removeSuffix(")"))
        assertEquals("heat", told.getString("type"))
        assertEquals(3, told.getInt("status"))
    }
}
