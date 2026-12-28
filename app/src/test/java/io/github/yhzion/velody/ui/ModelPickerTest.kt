package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.ModelCatalog
import io.github.yhzion.velody.voice.ModelItem
import io.github.yhzion.velody.voice.ModelRole
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ModelPickerTest {
    private val opus = ModelItem("anthropic/claude-opus-5-6", "Claude Opus 5.6", "Anthropic")
    private val sonnet = ModelItem("anthropic/claude-sonnet-5-6", "Claude Sonnet 5.6", "Anthropic")
    private val gpt = ModelItem("gpt-6.3-astra", "GPT-6.3 Astra", "OpenAI")
    private val gemini = ModelItem("opencode-go/gemini-4-argon", "Gemini 4 Argon", "OpenCode Go")
    private val deepseek = ModelItem("opencode-go/deepseek-v4.1-flash", "DeepSeek V4.1 Flash", "OpenCode Go")
    private val bunker = ModelItem("datamaker/bunker-flash", "Bunker Flash", "Datamaker")
    private val glimmer = ModelItem("local/dmvm-flash", "Glimmer", "This workstation")
    private val free = ModelItem("openrouter/qwen4-35b-free", "Qwen4 35B Free", "OpenRouter")
    private val uncensored = ModelItem("openrouter/qwen4-35b-abliterated", "Qwen4 35B Uncensored", "OpenRouter")
    private val all = listOf(opus, sonnet, gpt, gemini, deepseek, bunker, glimmer, free, uncensored)
    private val mind = ModelRole("mind", "대화와 판단", "")
    private val song = ModelRole("song", "노래 장면", "")

    private fun catalog(error: String? = null, mind: ModelItem = opus, song: ModelItem = opus) =
        ModelCatalog(all, listOf(this.mind, this.song), mapOf("mind" to mind.id, "song" to song.id), error)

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
    fun findsEnglishModelNamesByTheirKoreanLabels() {
        assertEquals(listOf(glimmer), find("글리머"))
        assertEquals(listOf(free), find("무료"))
        assertEquals(listOf(free), find("프리"))
        assertEquals(listOf(uncensored), find("무검열"))
        assertEquals(listOf(glimmer), find("이 워크스테이션"))
        assertEquals(listOf(glimmer), find("이워크스테이션"))
        assertEquals(listOf(bunker), find("데이터메이커"))
    }

    @Test
    fun astraIsFoundInKoreanAndOnlyTheChosenProviderConfirmsIt() {
        val other = ModelItem("opencode-console/gpt-6.3-astra", gpt.name, "OpenCode Console")
        val before = catalog().copy(items = all + other)
        val tokens = searchTokens("아스트라 6.3")
        assertEquals(listOf(gpt, other), before.items.filter { item -> tokens.all { it in searchText(item) } })
        val choice = ModelChoice(song, gpt, before)
        val pending = before.ask()
        assertTrue(!choice.settle(pending.answer(before.copy(current = mapOf(song.id to other.id))), online = true).accepted)
        assertTrue(choice.settle(pending.answer(before.copy(current = mapOf(song.id to gpt.id))), online = true).accepted)
    }

    @Test
    fun resultsStayWhileASyllableIsBeingComposed() {
        for (typed in listOf("오ㅍ", "오퍼", "오펏", "오퍼스")) assertTrue(typed, opus in find(typed))
        for (typed in listOf("딥ㅅ", "딥시", "딥싴", "딥시크")) assertEquals(typed, listOf(deepseek), find(typed))
    }

    @Test
    fun aChoiceWaitsForTheGatewayAndEndsAccepted() {
        val before = catalog()
        val choice = ModelChoice(song, bunker, before)
        assertTrue(choice.settle(before, online = true).waiting)
        assertTrue(choice.settle(before.ask(), online = true).waiting)
        assertTrue(choice.settle(catalog(song = bunker), online = true).accepted)
    }

    @Test
    fun theSameModelInAnotherRoleIsNotTheAnswerToAChoice() {
        val before = catalog()
        val choice = ModelChoice(song, bunker, before)
        assertEquals("느려요.", choice.settle(before.ask().answer(catalog("느려요.", mind = bunker)), online = true).refusal)
    }

    @Test
    fun aRefusedChoiceKeepsItsReason() {
        val before = catalog()
        val choice = ModelChoice(mind, gpt, before)
        val refused = choice.settle(before.ask().answer(catalog("사용 한도를 다 썼어요.")), online = true)
        assertEquals("사용 한도를 다 썼어요.", refused.refusal)
        assertEquals(refused, refused.settle(before, online = true))
        assertTrue(!choice.settle(before, online = false).waiting)
    }

    @Test
    fun theSameRefusalTwiceEndsTheSecondWaitingToo() {
        val refusal = catalog("대답이 없어요.")
        val before = ModelCatalog(pending = 1, asked = 1).answer(refusal)
        val choice = ModelChoice(mind, gpt, before)
        assertEquals("대답이 없어요.", choice.settle(before.ask().answer(refusal), online = true).refusal)
    }

    @Test
    fun theListThatWasStillOnItsWayIsNotTheAnswerToAChoice() {
        val list = catalog()
        val before = list.ask() // the sheet has just been opened over a list from earlier
        val choice = ModelChoice(mind, gpt, before)
        val listed = before.ask().answer(list)
        assertTrue(choice.settle(listed, online = true).waiting)
        assertTrue(choice.settle(listed.answer(catalog(mind = gpt)), online = true).accepted)
    }
}
