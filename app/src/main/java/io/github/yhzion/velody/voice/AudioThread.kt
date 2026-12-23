package io.github.yhzion.velody.voice

import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import java.util.concurrent.Executor

/**
 * The one thread that talks to the phone's audio system. Its calls can take half a second (the call streams of a
 * conversation open), and the stage's page is drawn through the main thread. What is asked for runs in the order it was
 * asked for, so an opening, a change of route and a closing cannot overtake each other.
 */
internal class AudioThread {
    val looper: Looper = HandlerThread("velody-audio").apply { start() }.looper
    val handler = Handler(looper)

    /** For listeners that take no [Handler]. */
    val executor = Executor { handler.post(it) }

    /** Runs [block] on this thread: at once when already on it, otherwise after everything asked for before. */
    fun run(block: () -> Unit) {
        if (Looper.myLooper() == looper) block() else handler.post(block)
    }
}
