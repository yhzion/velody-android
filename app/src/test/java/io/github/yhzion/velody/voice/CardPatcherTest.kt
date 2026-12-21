package io.github.yhzion.velody.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

class CardPatcherTest {
    private fun card(id: String, vararg blocks: Block) = Card(
        id = id,
        kind = "text",
        title = "제목-$id",
        subtitle = "부제",
        accent = "#7cd6f4",
        blocks = blocks.toList(),
    )

    @Test
    fun appendBlockAddsToTheMatchingCardOnly() {
        val a = card("a", Block.Text("one"))
        val b = card("b", Block.Text("two"))
        val original = listOf(b, a)
        val patched = CardPatcher.apply(original, CardPatch("a", listOf(CardOp.AppendBlock(Block.Text("added")))))
        assertEquals(listOf(b, card("a", Block.Text("one"), Block.Text("added"))), patched)
        assertSame(original[0], patched[0])
    }

    @Test
    fun setBlockReplacesByIndexAndIgnoresOutOfRange() {
        val c = card("a", Block.Text("0"), Block.Text("1"))
        val replaced = CardPatcher.apply(
            listOf(c),
            CardPatch("a", listOf(CardOp.SetBlock(1, Block.Progress(0.4, "진행")))),
        )
        assertEquals(listOf(card("a", Block.Text("0"), Block.Progress(0.4, "진행"))), replaced)

        val untouched = CardPatcher.apply(
            listOf(c),
            CardPatch("a", listOf(CardOp.SetBlock(5, Block.Text("nope")), CardOp.SetBlock(-1, Block.Text("nope")))),
        )
        assertEquals(listOf(c), untouched)
    }

    @Test
    fun setUpdatesTitleSubtitleAndAccentAndIgnoresUnknownKey() {
        val c = card("a")
        val patched = CardPatcher.apply(
            listOf(c),
            CardPatch(
                "a",
                listOf(
                    CardOp.Set("title", "새 제목"),
                    CardOp.Set("subtitle", "새 부제"),
                    CardOp.Set("accent", "#ff8800"),
                    CardOp.Set("blocks", "무시"),
                ),
            ),
        )
        val updated = patched.single()
        assertEquals("새 제목", updated.title)
        assertEquals("새 부제", updated.subtitle)
        assertEquals("#ff8800", updated.accent)
        assertEquals(c.blocks, updated.blocks)
    }

    @Test
    fun removeDeletesTheCardAndStopsFurtherOps() {
        val a = card("a")
        val b = card("b")
        val patched = CardPatcher.apply(
            listOf(a, b),
            CardPatch("a", listOf(CardOp.Set("title", "x"), CardOp.Remove, CardOp.AppendBlock(Block.Text("late")))),
        )
        assertEquals(listOf(b), patched)
    }

    @Test
    fun missingCardIdLeavesListUnchanged() {
        val cards = listOf(card("a"))
        assertEquals(cards, CardPatcher.apply(cards, CardPatch("missing", listOf(CardOp.Remove))))
    }

    @Test
    fun opsApplyInOrder() {
        val c = card("a", Block.Text("first"))
        val patched = CardPatcher.apply(
            listOf(c),
            CardPatch(
                "a",
                listOf(
                    CardOp.AppendBlock(Block.Text("second")),
                    CardOp.SetBlock(0, Block.Text("FIRST")),
                    CardOp.Set("title", "final"),
                ),
            ),
        ).single()
        assertEquals("final", patched.title)
        assertEquals(listOf<Block>(Block.Text("FIRST"), Block.Text("second")), patched.blocks)
    }
}
