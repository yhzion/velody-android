package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.Block
import io.github.yhzion.velody.voice.Card
import io.github.yhzion.velody.voice.ListItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class CardTimingTest {
    private val items8 = List(8) { ListItem("item $it") }

    @Test
    fun `eight item list reveals its last item fully by total reveal time`() {
        val blocks = listOf(Block.ListBlock(items8))
        val total = totalCardRevealMs(
            blocks,
            CARD_STAGGER_MS,
            CARD_BLOCK_DURATION_MS,
            LIST_ITEM_STAGGER_MS,
            LIST_ITEM_DURATION_MS,
        )
        val lastItemDone = 7L * LIST_ITEM_STAGGER_MS + LIST_ITEM_DURATION_MS
        assertEquals(lastItemDone, total)
        assertEquals(1f, listItemRevealFraction(7, total, LIST_ITEM_STAGGER_MS, LIST_ITEM_DURATION_MS), 0.0001f)
        assertTrue(total > totalRevealMs(1, CARD_STAGGER_MS, CARD_BLOCK_DURATION_MS))
    }

    @Test
    fun `short list still covers block duration and non-list blocks use duration`() {
        val shortList = listOf(Block.ListBlock(listOf(ListItem("a"), ListItem("b"))))
        assertEquals(
            CARD_BLOCK_DURATION_MS,
            totalCardRevealMs(
                shortList,
                CARD_STAGGER_MS,
                CARD_BLOCK_DURATION_MS,
                LIST_ITEM_STAGGER_MS,
                LIST_ITEM_DURATION_MS
            ),
        )
        val text = listOf(Block.Text("hello"))
        assertEquals(
            CARD_BLOCK_DURATION_MS,
            totalCardRevealMs(
                text,
                CARD_STAGGER_MS,
                CARD_BLOCK_DURATION_MS,
                LIST_ITEM_STAGGER_MS,
                LIST_ITEM_DURATION_MS
            ),
        )
    }

    @Test
    fun `total reveal takes the slowest block including stagger`() {
        val blocks = listOf(Block.Text("hello"), Block.ListBlock(items8))
        val total = totalCardRevealMs(
            blocks,
            CARD_STAGGER_MS,
            CARD_BLOCK_DURATION_MS,
            LIST_ITEM_STAGGER_MS,
            LIST_ITEM_DURATION_MS,
        )
        assertEquals(CARD_STAGGER_MS + 7L * LIST_ITEM_STAGGER_MS + LIST_ITEM_DURATION_MS, total)
        assertEquals(
            0L,
            totalCardRevealMs(
                emptyList(),
                CARD_STAGGER_MS,
                CARD_BLOCK_DURATION_MS,
                LIST_ITEM_STAGGER_MS,
                LIST_ITEM_DURATION_MS
            ),
        )
    }

    @Test
    fun `card ttl only removes the same instance`() {
        val first = Card("rex", "briefing", "Rex")
        val replacement = first.copy(subtitle = "new")
        val cards = listOf(first, replacement)
        val afterSame = removeCardInstance(cards, first)
        assertEquals(1, afterSame.size)
        assertSame(replacement, afterSame.single())
        val afterOther = removeCardInstance(cards, Card("rex", "briefing", "Rex"))
        assertEquals(2, afterOther.size)
    }
}
