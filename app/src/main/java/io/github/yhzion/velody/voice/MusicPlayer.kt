package io.github.yhzion.velody.voice

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.core.content.ContextCompat
import java.util.ArrayDeque

fun resolveMediaUrl(url: String?, baseUrl: String): String? {
    val raw = url?.trim().orEmpty()
    if (raw.isEmpty()) return null
    if (raw.startsWith("http://") || raw.startsWith("https://")) return raw
    val base = baseUrl.trim().trimEnd('/')
    return if (raw.startsWith("/")) base + raw else "$base/$raw"
}

enum class MusicCommand { PAUSE, RESUME, NEXT }

/** Maps a gateway server `music` action to a local playback command, or null when not a transport action. */
fun serverMusicAction(action: String): MusicCommand? = when (action) {
    "pause" -> MusicCommand.PAUSE
    "resume" -> MusicCommand.RESUME
    "next" -> MusicCommand.NEXT
    else -> null
}

/** Tracks to enqueue from one `queue` message: `track` and `tracks` may repeat the same song. */
fun musicQueueAdditions(track: Track?, tracks: List<Track>): List<Track> {
    val additions = ArrayList<Track>(1 + tracks.size)
    track?.let { additions.add(it) }
    additions.addAll(tracks)
    return additions.distinctBy { it.id }
}

/** Remembers that a call or another app silenced a song, so that it goes on afterwards, and only then. */
class Interruption {
    private var waiting = false

    /** The sound was taken; [passing] when it will be given back. */
    fun begin(playing: Boolean, passing: Boolean) {
        waiting = passing && (playing || waiting)
    }

    /** The boss decided about the song himself meanwhile. */
    fun forget() {
        waiting = false
    }

    /** The sound is back. Returns whether the song goes on. */
    fun end(): Boolean = waiting.also { waiting = false }
}

/**
 * Plays gateway music tracks with audio focus, ducks to 25% while the assistant speaks,
 * reports playback every 250 ms, and auto-advances through the queue.
 */
class MusicPlayer(
    context: Context,
    private val baseUrl: () -> String,
    private val sendMessage: (String) -> Unit,
    private val voiceLevel: () -> Float,
    private val onState: (MusicState) -> Unit,
) {
    private val appContext = context.applicationContext
    private val audioManager = appContext.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val handler = Handler(Looper.getMainLooper())

    @Volatile
    private var player: MediaPlayer? = null
    private var prepared = false
    private var pendingPlay = false
    private val interruption = Interruption()
    private var current: Track? = null
    private val queue = ArrayDeque<Track>()
    private var playing = false
    private var positionMs = 0L
    private var ducked = false
    private var focusRequest: AudioFocusRequest? = null
    private var hasFocus = false

    private val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
        runOnMain {
            when (change) {
                AudioManager.AUDIOFOCUS_LOSS, AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                    hasFocus = false
                    interruption.begin(playing, passing = change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
                    if (playing) pauseInternal()
                }

                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> applyVolume(true)
                AudioManager.AUDIOFOCUS_GAIN -> {
                    hasFocus = true
                    applyVolume(voiceLevel() > DUCK_THRESHOLD)
                    if (interruption.end()) resumeInternal()
                }
            }
        }
    }

    private val tickRunnable = object : Runnable {
        override fun run() {
            val mp = player ?: return
            if (!playing) return
            positionMs = try {
                mp.currentPosition.toLong()
            } catch (_: Exception) {
                positionMs
            }
            applyVolume(voiceLevel() > DUCK_THRESHOLD)
            sendPlayback()
            emit()
            handler.postDelayed(this, TICK_MS)
        }
    }

    init {
        // Earphones pulled out or switched off: the song must not go on aloud from the phone.
        val unplugged = object : BroadcastReceiver() {
            override fun onReceive(context: Context?, intent: Intent?) = pause()
        }
        ContextCompat.registerReceiver(
            appContext,
            unplugged,
            IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
    }

    fun onServerMusic(action: String, track: Track?, tracks: List<Track>) {
        runOnMain {
            val command = serverMusicAction(action)
            if (command != null) {
                Log.i(TAG, "handled music action $action")
                when (command) {
                    MusicCommand.PAUSE -> pause()
                    MusicCommand.RESUME -> resume()
                    MusicCommand.NEXT -> next()
                }
                return@runOnMain
            }
            when (action) {
                "offer" -> Unit // spoken, and shown by the page

                "play" -> { // always a new playlist: nothing of the old one may follow it
                    queue.clear()
                    val chosen = track ?: tracks.firstOrNull()
                    if (track == null && tracks.size > 1) queue.addAll(tracks.drop(1))
                    if (chosen != null) {
                        playTrack(chosen)
                    } else {
                        emit()
                    }
                }

                "queue" -> {
                    for (item in musicQueueAdditions(track, tracks)) queue.addLast(item)
                    emit()
                }

                "stop" -> stopInternal()
                else -> Log.w(TAG, "unknown music action $action")
            }
        }
    }

    fun pause() {
        runOnMain {
            pendingPlay = false // a song that is still loading waits as well
            interruption.forget()
            if (playing) pauseInternal()
        }
    }

    fun resume() {
        runOnMain { resumeInternal() }
    }

    fun next() {
        runOnMain { advanceInternal() }
    }

    fun stop() {
        runOnMain { stopInternal() }
    }

    /** Comes thirty times a second, day and night: without a song it wakes nobody. */
    fun onVoiceLevel(level: Float) {
        if (player != null) runOnMain { applyVolume(level > DUCK_THRESHOLD) }
    }

    private fun playTrack(track: Track) {
        releasePlayer()
        interruption.forget()
        current = track
        positionMs = 0L
        playing = false
        prepared = false
        pendingPlay = true
        val base = baseUrl()
        val resolved = if (base.isBlank()) null else resolveMediaUrl(track.url, base)
        if (resolved == null) {
            sendPlayback()
            emit()
            return
        }
        val mp = MediaPlayer()
        player = mp
        ducked = false
        if (voiceLevel() > DUCK_THRESHOLD) {
            ducked = true
            try {
                mp.setVolume(DUCK_VOLUME, DUCK_VOLUME)
            } catch (_: Exception) {
            }
        }
        try {
            mp.setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build(),
            )
            mp.setOnPreparedListener {
                if (player !== mp) return@setOnPreparedListener
                prepared = true
                if (pendingPlay) {
                    pendingPlay = false
                    if (requestFocus()) {
                        try {
                            mp.start()
                            playing = true
                            startTick()
                        } catch (e: Exception) {
                            Log.e(TAG, "play failed", e)
                        }
                    }
                }
                sendPlayback()
                emit()
            }
            mp.setOnCompletionListener {
                if (player === mp) onCompleted()
            }
            mp.setOnErrorListener { _, what, extra ->
                Log.w(TAG, "player error what=$what extra=$extra")
                if (player === mp) {
                    playing = false
                    handler.removeCallbacks(tickRunnable)
                    releasePlayer()
                    sendPlayback()
                    advanceInternal(fromError = true)
                }
                true
            }
            mp.setDataSource(resolved)
            mp.prepareAsync()
        } catch (e: Exception) {
            Log.e(TAG, "prepare failed for $resolved", e)
            releasePlayer()
            playing = false
        }
        emit()
    }

    private fun pauseInternal() {
        try {
            player?.pause()
        } catch (_: Exception) {
        }
        playing = false
        handler.removeCallbacks(tickRunnable)
        positionMs = try {
            player?.currentPosition?.toLong() ?: positionMs
        } catch (_: Exception) {
            positionMs
        }
        sendPlayback()
        emit()
    }

    private fun resumeInternal() {
        val mp = player ?: return
        if (!prepared) pendingPlay = true
        if (!prepared || playing) return
        if (!hasFocus && !requestFocus()) return
        try {
            mp.start()
            playing = true
            startTick()
            sendPlayback()
            emit()
        } catch (e: Exception) {
            Log.e(TAG, "resume failed", e)
        }
    }

    private fun onCompleted() {
        val finished = current
        playing = false
        handler.removeCallbacks(tickRunnable)
        if (finished != null) {
            val endPos = maxOf(positionMs, finished.durationMs)
            sendMessage(WireCodec.playback(finished.id, endPos, false))
        }
        releasePlayer()
        prepared = false
        pendingPlay = true
        if (queue.isNotEmpty()) {
            playTrack(queue.removeFirst())
        } else {
            current = null
            positionMs = 0L
            abandonFocus()
            emit()
        }
    }

    private fun advanceInternal(fromError: Boolean = false) {
        val old = current
        if (old != null && !fromError) sendMessage(WireCodec.playback(old.id, positionMs, false))
        releasePlayer()
        playing = false
        handler.removeCallbacks(tickRunnable)
        prepared = false
        pendingPlay = true
        if (queue.isNotEmpty()) {
            playTrack(queue.removeFirst())
        } else {
            current = null
            positionMs = 0L
            abandonFocus()
            emit()
        }
    }

    private fun stopInternal() {
        val old = current
        if (old != null) {
            val pos = try {
                player?.currentPosition?.toLong() ?: positionMs
            } catch (_: Exception) {
                positionMs
            }
            sendMessage(WireCodec.playback(old.id, pos, false))
        }
        handler.removeCallbacks(tickRunnable)
        releasePlayer()
        playing = false
        prepared = false
        pendingPlay = false
        current = null
        positionMs = 0L
        queue.clear()
        interruption.forget()
        abandonFocus()
        emit()
    }

    private fun releasePlayer() {
        val mp = player
        player = null
        if (mp != null) {
            try {
                mp.reset()
            } catch (_: Exception) {
            }
            try {
                mp.release()
            } catch (_: Exception) {
            }
        }
    }

    private fun requestFocus(): Boolean {
        if (hasFocus) return true
        focusRequest?.let { previous ->
            focusRequest = null
            try {
                audioManager.abandonAudioFocusRequest(previous)
            } catch (_: Exception) {
            }
        }
        val attrs = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
            .build()
        val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(attrs)
            .setOnAudioFocusChangeListener(focusListener, handler)
            .build()
        val result = try {
            audioManager.requestAudioFocus(request)
        } catch (_: Exception) {
            AudioManager.AUDIOFOCUS_REQUEST_FAILED
        }
        if (result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
            focusRequest = request
            hasFocus = true
            return true
        }
        return false
    }

    private fun abandonFocus() {
        hasFocus = false
        val request = focusRequest ?: return
        focusRequest = null
        try {
            audioManager.abandonAudioFocusRequest(request)
        } catch (_: Exception) {
        }
    }

    private fun applyVolume(shouldDuck: Boolean) {
        if (ducked == shouldDuck) return
        ducked = shouldDuck
        try {
            val volume = if (shouldDuck) DUCK_VOLUME else 1f
            player?.setVolume(volume, volume)
        } catch (_: Exception) {
        }
    }

    private fun startTick() {
        handler.removeCallbacks(tickRunnable)
        handler.postDelayed(tickRunnable, TICK_MS)
    }

    private fun sendPlayback() {
        val track = current ?: return
        sendMessage(WireCodec.playback(track.id, positionMs, playing))
    }

    private fun emit() {
        onState(MusicState(current = current, playing = playing, positionMs = positionMs))
    }

    private fun runOnMain(block: () -> Unit) {
        if (Looper.myLooper() == Looper.getMainLooper()) block() else handler.post(block)
    }

    companion object {
        private const val TAG = "MusicPlayer"
        private const val TICK_MS = 250L
        private const val DUCK_THRESHOLD = 0.05f
        private const val DUCK_VOLUME = 0.25f
    }
}
