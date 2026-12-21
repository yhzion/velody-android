package io.github.yhzion.velody.voice

/** Applies gateway card_patch operations to the card list. Unrelated cards keep their order. */
object CardPatcher {
    fun apply(cards: List<Card>, patch: CardPatch): List<Card> {
        val index = cards.indexOfFirst { it.id == patch.id }
        if (index < 0) return cards
        var card = cards[index]
        for (op in patch.ops) {
            when (op) {
                CardOp.Remove -> return cards.filterNot { it.id == patch.id }
                is CardOp.AppendBlock -> card = card.copy(blocks = card.blocks + op.block)
                is CardOp.SetBlock -> if (op.index in card.blocks.indices) {
                    val updated = card.blocks.toMutableList()
                    updated[op.index] = op.block
                    card = card.copy(blocks = updated)
                }

                is CardOp.Set -> card = when (op.key) {
                    "title" -> card.copy(title = op.value)
                    "subtitle" -> card.copy(subtitle = op.value)
                    "accent" -> card.copy(accent = op.value)
                    else -> card
                }
            }
        }
        return cards.toMutableList().also { it[index] = card }
    }
}
