package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.ModelCatalog
import io.github.yhzion.velody.voice.ModelItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ModelPickerTest {
    private val opus = ModelItem("anthropic/claude-opus-5-6", "Claude Opus 5.6", "Anthropic")
    private val sonnet = ModelItem("anthropic/claude-sonnet-5-6", "Claude Sonnet 5.6", "Anthropic")
    private val gpt = ModelItem("gpt-6.3-astra", "GPT-6.3 Astra", "OpenAI")
    private val gemini = ModelItem("opencode-go/gemini-4-argon", "Gemini 4 Argon", "OpenCode Go")
    private val deepseek = ModelItem("opencode-go/deepseek-v4.1-flash", "DeepSeek V4.1 Flash", "OpenCode Go")
    private val bunker = ModelItem("datamaker/bunker-flash", "Bunker Flash", "데이터메이커")
    private val all = listOf(opus, sonnet, gpt, gemini, deepseek, bunker)

    private fun find(query: String): List<ModelItem> {
        val tokens = searchTokens(query)
        return all.filter { item -> tokens.all { it in searchText(item) } }
    }

    @Test
    fun findsByNameIdAndProviderWhateverTheSpelling() {
        for (query in listOf("opus 5.6", "OPUS-5-6", "claudeopus", "claude-opus-5-6", " Opus  5 6 ")) {
            assertEquals(query, listOf(opus), find(query))
        }
        assertEquals(listOf(deepseek), find("deep seek"))
        assertEquals(listOf(gpt), find("gpt 6"))
        assertEquals(listOf(gemini, deepseek), find("opencode"))
        assertEquals(listOf(bunker), find("datamaker"))
        assertEquals(listOf(bunker), find("데이터 메이커"))
        assertEquals(all, find(" - "))
        assertEquals(emptyList<ModelItem>(), find("라마"))
    }

    @Test
    fun findsByTheKoreanReading() {
        assertEquals(listOf(opus), find("오퍼스"))
        assertEquals(listOf(opus), find("클로드 오퍼스5.6"))
        assertEquals(listOf(sonnet), find("소넷"))
        assertEquals(listOf(deepseek), find("딥 시크"))
        assertEquals(listOf(gemini), find("제미나이"))
        assertEquals(listOf(gpt), find("지피티"))
        assertEquals(listOf(opus, sonnet), find("앤트로픽"))
    }

    @Test
    fun resultsStayWhileASyllableIsBeingComposed() {
        for (typed in listOf("오ㅍ", "오퍼", "오펏", "오퍼스")) assertTrue(typed, opus in find(typed))
        for (typed in listOf("딥ㅅ", "딥시", "딥싴", "딥시크")) assertEquals(typed, listOf(deepseek), find(typed))
    }

    @Test
    fun aChoiceWaitsForTheGatewayAndEndsAccepted() {
        val before = ModelCatalog(all, mind = opus.id, screen = opus.id)
        val choice = ModelChoice(ModelSlot.SCREEN, bunker, before)
        assertTrue(choice.settle(before, online = true).waiting)
        assertTrue(choice.settle(before.ask(), online = true).waiting)
        assertTrue(choice.settle(before.copy(screen = bunker.id), online = true).accepted)
    }

    @Test
    fun theModelForSongsIsChosenByItself() {
        val before = ModelCatalog(all, mind = opus.id, screen = opus.id, song = opus.id)
        val choice = ModelChoice(ModelSlot.SONG, bunker, before)
        assertTrue(choice.settle(before.ask().answer(before.copy(screen = bunker.id, error = "x")), online = true).refusal != null)
        assertTrue(choice.settle(before.copy(song = bunker.id), online = true).accepted)
    }

    @Test
    fun aRefusedChoiceKeepsItsReason() {
        val before = ModelCatalog(all, mind = opus.id, screen = opus.id)
        val choice = ModelChoice(ModelSlot.MIND, gpt, before)
        val refused = choice.settle(before.ask().answer(before.copy(error = "사용 한도를 다 썼어요.")), online = true)
        assertEquals("사용 한도를 다 썼어요.", refused.refusal)
        assertEquals(refused, refused.settle(before, online = true))
        assertTrue(!choice.settle(before, online = false).waiting)
    }

    @Test
    fun theSameRefusalTwiceEndsTheSecondWaitingToo() {
        val refusal = ModelCatalog(all, mind = opus.id, screen = opus.id, error = "대답이 없어요.")
        val before = ModelCatalog(pending = 1, asked = 1).answer(refusal)
        val choice = ModelChoice(ModelSlot.MIND, gpt, before)
        assertEquals("대답이 없어요.", choice.settle(before.ask().answer(refusal), online = true).refusal)
    }

    @Test
    fun theListThatWasStillOnItsWayIsNotTheAnswerToAChoice() {
        val list = ModelCatalog(all, mind = opus.id, screen = opus.id)
        val before = list.ask() // the sheet has just been opened over a list from earlier
        val choice = ModelChoice(ModelSlot.MIND, gpt, before)
        val listed = before.ask().answer(list)
        assertTrue(choice.settle(listed, online = true).waiting)
        assertTrue(choice.settle(listed.answer(list.copy(mind = gpt.id)), online = true).accepted)
    }
}
