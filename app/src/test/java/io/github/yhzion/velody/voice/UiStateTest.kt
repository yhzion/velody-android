package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test

class UiStateTest {
    private fun UiState.hears(text: String, sentence: Long?) = after(ServerEvent.UserText(text, sentence))

    @Test
    fun `a correction keeps the number of its sentence and a new sentence takes the next`() {
        val first = UiState().hears("오늘 비 아", 1)
        val corrected = first.hears("오늘 비 와?", 1)
        assertEquals("오늘 비 와?", corrected.heard.text)
        assertEquals(first.heard.seq, corrected.heard.seq)
        assertEquals(first.heard.seq + 1, corrected.hears("내일은?", 2).heard.seq)
    }

    @Test
    fun `without the gateway's number every text is a new sentence`() {
        val first = UiState().hears("하나", null)
        assertNotEquals(first.heard.seq, first.hears("둘", null).heard.seq)
    }

    @Test
    fun `after a reconnect the same gateway number is another sentence`() {
        val before = UiState().hears("하나", 1)
        val reconnected = before.linked(Connection.OFFLINE).linked(Connection.ONLINE)
        assertEquals(before.heard.seq + 1, reconnected.hears("둘", 1).heard.seq)
    }

    @Test
    fun `a conversation does not outlive its link`() {
        val lost = UiState(connection = Connection.ONLINE, state = VoiceState.SPEAKING).linked(Connection.OFFLINE)
        assertEquals(VoiceState.IDLE, lost.state)
    }

    @Test
    fun `the answer about models ends the waiting and brings a refusal with it`() {
        val asked = UiState(models = ModelCatalog(current = mapOf("mind" to "a", "screen" to "a")).ask())
        val answer = """{"type":"models","items":[],"current":{"mind":"a","screen":"a"},"error":"지금은 대답이 없어요"}"""
        val refused = asked.after(WireCodec.decodeServerEvent(answer)!!)
        assertEquals("지금은 대답이 없어요", refused.models.error)
        assertFalse(refused.models.loading)
        assertEquals("a", refused.models.current["mind"])
        assertNull(refused.error)
    }
}
