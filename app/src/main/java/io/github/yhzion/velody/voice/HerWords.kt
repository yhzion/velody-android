package io.github.yhzion.velody.voice

/** So long without a word or a sound of hers, and what she says next is a new answer (`ASSISTANT_TURN_GAP` of the gateway). */
internal const val ANSWER_GAP_MS = 1_200L

/**
 * What she says, written: one answer from its beginning. Kept in every mode and shown only while she is not heard. It is
 * told to no other screen and written to no log.
 */
data class HerWords(
    val text: String = "",
    /** Counts the answers: a new one is shown from its top. */
    val answer: Int = 0,
    /** He has put it away, spoken again or had the time to read it: it is not shown any more. */
    val away: Boolean = false,
    /** He has spoken or the link was lost: what she says next is a new answer. */
    val over: Boolean = false,
    /** She has not been "speaking" since her last words, as the gateway tells it. */
    val paused: Boolean = false,
) {
    /** [quietMs]: since her last word or sound. A pause in the middle of an answer does not end it; a long one after she
     * stopped speaking does. */
    fun said(delta: String, quietMs: Long, speaking: Boolean): HerWords =
        if (text.isEmpty() || over || paused && quietMs >= ANSWER_GAP_MS) HerWords(delta, answer + 1, paused = !speaking)
        else copy(text = text + delta, paused = !speaking)

    fun pause(): HerWords = if (paused) this else copy(paused = true)

    fun heSpoke(): HerWords = copy(away = true, over = true)

    fun putAway(): HerWords = if (away) this else copy(away = true)

    /** She is not heard from now on. An answer she had long finished is not written out afterwards. */
    fun unheard(quietMs: Long): HerWords = if (paused && quietMs >= ANSWER_GAP_MS) putAway() else this
}

/** How long [text] stays after her last word, so that it can be read. */
fun readingMs(text: String): Long = 4_000L + 100L * text.length
