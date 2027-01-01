package io.github.yhzion.velody.tasks

import io.github.yhzion.velody.voice.WireCodec
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** Identity, not a reusable wire ID, owns the producer, deadlines and private answer. A null ID
 * belongs to a submitted form. All transitions use TaskControl's monitor; sample never does. */
internal class LookupSession(
    val origin: Long,
    val id: String?,
    val owner: Int,
    private val query: PhoneQuery,
    var maySpeak: Boolean,
    private val elapsed: () -> Long,
) {
    private var deadline = elapsed() + 2_000
    private var timer: Job? = null
    var showing = false
        private set
    var answerSent = false
    var interrupted = false
    val expired get() = elapsed() >= deadline

    fun show(): Boolean {
        val now = elapsed()
        if (now >= deadline) return false
        showing = true
        deadline = now + 8_000
        return true
    }

    /** Independent of both the producer and the ordinary task poller. Queue time counts. */
    fun arm(scope: CoroutineScope, timers: CoroutineDispatcher, expire: () -> Unit) {
        disarm()
        val until = deadline
        timer = scope.launch(timers) {
            do {
                delay(until - elapsed())
            } while (elapsed() < until)
            expire()
        }
    }

    fun disarm() {
        timer?.cancel()
        timer = null
    }

    fun sample(read: (PhoneQuery) -> PhoneFact): PhoneFact {
        if (query == PhoneQuery.UNSUPPORTED) return PhoneFact("이 휴대전화에서 그 정보는 확인할 수 없어요.", false)
        try {
            val fact = read(query)
            if (fact.text.length <= 300 && '\n' !in fact.text && WireCodec.taskText(fact.text) && fact.current()) return fact
        } catch (_: Exception) {
            // A missing service or permission is not evidence of a negative answer.
        }
        return PhoneFact("지금은 해당 정보를 확인할 수 없어요.", false)
    }
}
