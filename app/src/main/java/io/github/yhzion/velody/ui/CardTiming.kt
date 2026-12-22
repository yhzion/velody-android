package io.github.yhzion.velody.ui

import io.github.yhzion.velody.voice.Block
import io.github.yhzion.velody.voice.Card

/**
 * Time until every block of a card has fully revealed, covering the slowest possible content
 * of each block: a list block waits for its last item, other blocks use the block duration.
 */
fun totalCardRevealMs(
    blocks: List<Block>,
    staggerMs: Long = CARD_STAGGER_MS,
    durationMs: Long = CARD_BLOCK_DURATION_MS,
    listStaggerMs: Long = LIST_ITEM_STAGGER_MS,
    listDurationMs: Long = LIST_ITEM_DURATION_MS,
): Long {
    if (blocks.isEmpty()) return 0L
    val stagger = staggerMs.coerceAtLeast(0L)
    val duration = durationMs.coerceAtLeast(0L)
    var last = 0L
    blocks.forEachIndexed { index, block ->
        val blockDuration = when (block) {
            is Block.ListBlock -> {
                val itemCount = block.items.size
                val listEnd = if (itemCount <= 0) {
                    0L
                } else {
                    (itemCount - 1).toLong() * listStaggerMs.coerceAtLeast(0L) +
                            listDurationMs.coerceAtLeast(0L)
                }
                maxOf(duration, listEnd)
            }

            else -> duration
        }
        last = maxOf(last, index.toLong() * stagger + blockDuration)
    }
    return last
}

/** Removes only the exact card instance [target] (a replacement with the same id stays). */
fun removeCardInstance(cards: List<Card>, target: Card): List<Card> =
    cards.filterNot { it === target }

/** Seconds an information card stays up when the gateway sets no lifetime of its own. */
const val INFO_CARD_TTL_S = 15

/** Whether the card asks the boss to decide something (it has buttons). */
fun Card.awaitsAnswer(): Boolean = blocks.any { it is Block.Actions && it.actions.isNotEmpty() }

/**
 * Seconds a card stays on screen: the gateway's own lifetime, else an information card goes away
 * by itself after [INFO_CARD_TTL_S] while a card waiting for an answer stays until answered.
 */
fun cardTtlSeconds(card: Card): Int? = card.ttlSeconds ?: if (card.awaitsAnswer()) null else INFO_CARD_TTL_S

/** The cards that stay when a song starts: only those still waiting for an answer. */
fun cardsKeptForMusic(cards: List<Card>): List<Card> = cards.filter { it.awaitsAnswer() }
