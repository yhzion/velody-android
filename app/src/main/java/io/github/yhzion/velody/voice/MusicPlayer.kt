package io.github.yhzion.velody.voice

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import android.util.Log
import androidx.core.content.ContextCompat
import kotlin.random.Random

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

/** History is the order actually heard. Turning shuffle off restores the order of the unplayed tracks. */
internal class PlayOrder(private val random: Random = Random.Default) {
    private val past = ArrayDeque<PlaylistEntry>()
    private val forward = ArrayDeque<PlaylistEntry>()
    private val waiting = mutableListOf<PlaylistEntry>()
    private var serial = 0L
    private var active: PlaylistEntry? = null
    private var snapshot: Playlist? = null
    var shuffle = false
        private set
    val previous get() = past.isNotEmpty()
    val next get() = (forward.firstOrNull() ?: waiting.firstOrNull())?.track
    val remaining get() = waiting.size + forward.size

    fun clear() {
        past.clear()
        forward.clear()
        waiting.clear()
        shuffle = false
        active = null
        snapshot = null
    }

    fun start(track: Track) {
        active = PlaylistEntry(++serial, track)
        snapshot = null
    }

    fun playlist(): Playlist? {
        val now = active ?: return null
        return snapshot ?: Playlist(now.key, buildList(past.size + remaining + 1) {
            addAll(past)
            add(now)
            addAll(forward)
            addAll(waiting)
        }).also { snapshot = it }
    }

    fun add(tracks: List<Track>) {
        for (track in tracks) {
            if (waiting.any { it.track.id == track.id } || forward.any { it.track.id == track.id }) continue
            val split = waiting.indexOfFirst { it.track.radio }.let { if (it < 0) waiting.size else it }
            val first = if (track.radio) split else 0
            val last = if (track.radio) waiting.size else split
            waiting.add(if (shuffle) random.nextInt(first, last + 1) else last, PlaylistEntry(++serial, track))
            snapshot = null
        }
    }

    fun toggle() {
        shuffle = !shuffle
        if (shuffle) waiting.shuffle(random) else waiting.sortBy { it.key }
        waiting.sortBy { it.track.radio }
        snapshot = null
    }

    private fun remember(current: Track?) {
        if (current == null) return
        if (past.size == 100) past.removeFirst()
        past.addLast(active ?: PlaylistEntry(++serial, current))
    }

    private fun take(entry: PlaylistEntry): Track {
        active = entry
        snapshot = null
        return entry.track
    }

    /** Going back retraces history. Picking an unheard song leaves the other requests queued. */
    fun select(current: Long, key: Long): Track? {
        val now = active ?: return null
        if (now.key != current || key == current) return null
        val before = past.indexOfFirst { it.key == key }
        if (before >= 0) {
            forward.addFirst(now)
            while (past.lastIndex > before) forward.addFirst(past.removeLast())
            return take(past.removeLast())
        }
        val replay = forward.indexOfFirst { it.key == key }
        val chosen = if (replay >= 0) forward.removeAt(replay) else {
            val index = waiting.indexOfFirst { it.key == key }
            if (index < 0) return null
            waiting.removeAt(index)
        }
        remember(now.track)
        return take(chosen)
    }

    fun advance(current: Track?): Track? {
        val chosen = forward.removeFirstOrNull() ?: waiting.removeFirstOrNull() ?: return null
        remember(current)
        return take(chosen)
    }

    fun back(current: Track): Track? {
        val chosen = past.removeLastOrNull() ?: return null
        forward.addFirst(active ?: PlaylistEntry(++serial, current))
        return take(chosen)
    }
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
 * Plays gateway music tracks with audio focus, goes down to 15% for the boss's turn and to 25% while the assistant speaks,
 * reports playback every 250 ms, and auto-advances through the queue. All of it runs on [thread].
 */
internal class MusicPlayer(
    context: Context,
    private val thread: AudioThread,
    private val baseUrl: () -> String,
    private val sendMessage: (String) -> Unit,
    private val voiceLevel: () -> Float,
    /** Whether the boss is heard speaking over the music right now. */
    private val heSpeaks: () -> Boolean,
    private val onState: (MusicState) -> Unit,
) {
    private val appContext = context.applicationContext
    private val audioManager = appContext.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val handler = thread.handler

    @Volatile
    private var player: MediaPlayer? = null
    private var prepared = false
    private var pendingPlay = false
    private val interruption = Interruption()
    private var current: Track? = null
    private val queue = PlayOrder()
    private var repeatOne = false
    private var standby: MediaPlayer? = null
    private var waitingFor: Track? = null
    private var buffered = false
    @Volatile
    private var playing = false
    private var positionMs = 0L
    @Volatile
    private var volume = 1f
    private var hisTurn = false
    private var turnEnding = false

    /** How loud a song plays right now: 0 when none does, 1 at full volume. */
    val loudness: Float get() = if (playing) volume else 0f
    private var focusRequest: AudioFocusRequest? = null
    private var hasFocus = false

    /** Another player took the sound for good: the song is kept, and its keys are not. */
    private var yielded = false

    private val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
        thread.run {
            when (change) {
                AudioManager.AUDIOFOCUS_LOSS, AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                    hasFocus = false
                    interruption.begin(playing, passing = change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
                    if (change == AudioManager.AUDIOFOCUS_LOSS) yielded = true // for good, not a call that ends
                    if (playing) pauseInternal() else if (yielded) emit()
                }

                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> applyVolume(DUCK_THRESHOLD * 2)
                AudioManager.AUDIOFOCUS_GAIN -> {
                    hasFocus = true
                    yielded = false
                    applyVolume(voiceLevel())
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
            applyVolume(voiceLevel())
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
        thread.run {
            val command = serverMusicAction(action)
            if (command != null) {
                Log.i(TAG, "handled music action $action")
                when (command) {
                    MusicCommand.PAUSE -> pause()
                    MusicCommand.RESUME -> resume()
                    MusicCommand.NEXT -> next()
                }
                return@run
            }
            when (action) {
                "offer" -> Unit // spoken, and shown by the page

                "play" -> { // always a new playlist: nothing of the old one may follow it
                    queue.clear()
                    repeatOne = false
                    val chosen = track ?: tracks.firstOrNull()
                    queue.add(tracks.filter { it.id != chosen?.id })
                    if (chosen != null) {
                        queue.start(chosen)
                        playTrack(chosen)
                    } else {
                        emit()
                    }
                }

                "queue" -> {
                    val now = current ?: return@run
                    queue.add(musicQueueAdditions(track, tracks).filter { it.id != now.id && it.playlist == now.playlist })
                    preheat()
                    emit()
                }

                "previous" -> previousInternal()

                "shuffle" -> {
                    if (current == null) return@run
                    queue.toggle()
                    preheat()
                    emit()
                }

                "repeat_one" -> {
                    if (current == null) return@run
                    repeatOne = !repeatOne
                    if (prepared) player?.isLooping = repeatOne
                    sendPlayback()
                    preheat()
                    emit()
                }

                "stop" -> stopInternal()
                else -> Log.w(TAG, "unknown music action $action")
            }
        }
    }

    fun select(currentKey: Long, key: Long) {
        thread.run {
            val old = current ?: return@run
            val chosen = queue.select(currentKey, key) ?: return@run
            sendMessage(WireCodec.playback(old.id, positionMs, false))
            playTrack(chosen)
        }
    }

    fun pause() {
        thread.run {
            val awaited = pendingPlay && !prepared
            pendingPlay = false // a song that is still loading waits as well
            interruption.forget()
            if (playing) pauseInternal() else if (awaited) emit()
        }
    }

    fun resume() {
        thread.run { resumeInternal() }
    }

    fun next() {
        thread.run { if (queue.next != null) advanceInternal() }
    }

    fun previous() {
        thread.run { previousInternal() }
    }

    fun seekTo(position: Long) {
        thread.run {
            // A player that still loads takes a seek for an error, and the song would be skipped.
            val mp = player?.takeIf { prepared } ?: return@run
            // MediaPlayer counts in Int: a song of unknown length ends there too.
            val end = current?.durationMs?.takeIf { it > 0 } ?: Int.MAX_VALUE.toLong()
            val target = position.coerceIn(0, end.coerceAtMost(Int.MAX_VALUE.toLong()))
            try {
                mp.seekTo(target.toInt())
                positionMs = target
                sendPlayback()
                emit()
            } catch (e: Exception) {
                Log.w(TAG, "seek failed", e)
            }
        }
    }

    /**
     * From the last position the song was at or was sent to, not from what the player says: it still tells the old one
     * while a seek is under way, and presses that follow each other quickly would not add up.
     */
    fun seekBy(delta: Long) {
        thread.run { seekTo(positionMs + delta) }
    }

    fun stop() {
        thread.run { stopInternal() }
    }

    private fun previousInternal() {
        val now = current ?: return
        queue.back(now)?.let { playTrack(it) }
    }

    /** Comes thirty times a second, day and night: without a song it wakes nobody. */
    fun onVoiceLevel(level: Float) {
        if (player != null) thread.run { applyVolume(level) }
    }

    private val turnOver = Runnable {
        hisTurn = false
        applyVolume(voiceLevel())
    }

    /**
     * The boss is about to speak: the music goes down at once. It does not wait for his voice, which may never stand out
     * from loud music. The turn lasts until [endTurn], or for [limitMs] when nothing else ends it.
     */
    fun beginTurn(limitMs: Long? = null) {
        thread.run {
            handler.removeCallbacks(turnOver)
            hisTurn = true
            turnEnding = false
            applyVolume(voiceLevel())
            if (limitMs != null) handler.postDelayed(turnOver, limitMs)
        }
    }

    /** He is still at it: his turn, if it is on, lasts [limitMs] from now. */
    fun extendTurn(limitMs: Long) {
        thread.run { if (hisTurn && !turnEnding) beginTurn(limitMs) }
    }

    /** His turn has ended: the music comes back [TURN_RELEASE_MS] later. */
    fun endTurn() {
        thread.run {
            if (!hisTurn || turnEnding) return@run
            turnEnding = true
            handler.removeCallbacks(turnOver)
            handler.postDelayed(turnOver, TURN_RELEASE_MS)
        }
    }

    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
        .build()

    private fun unchain() {
        val next = standby ?: return
        standby = null
        waitingFor = null
        if (buffered) runCatching { player?.setNextMediaPlayer(null) }
        buffered = false
        next.release()
    }

    /** Only one decoder ahead; Android starts it at the end of this track without a round trip through the gateway. */
    private fun preheat() {
        val active = player ?: return
        if (!prepared) return
        val track = queue.next.takeUnless { repeatOne }
        if (track == waitingFor) return
        unchain()
        if (track == null) return
        val url = resolveMediaUrl(track.url, baseUrl()) ?: return
        val next = MediaPlayer()
        standby = next
        waitingFor = track
        try {
            next.setAudioAttributes(attributes)
            next.setOnPreparedListener {
                if (player !== active || standby !== next) return@setOnPreparedListener
                next.setVolume(volume, volume)
                buffered = true
                try {
                    active.setNextMediaPlayer(next)
                } catch (e: RuntimeException) {
                    Log.w(TAG, "handoff unavailable; will start the prepared player on completion", e)
                }
            }
            listen(next)
            next.setDataSource(url)
            next.prepareAsync()
        } catch (e: Exception) {
            Log.w(TAG, "cannot prepare the next track", e)
            unchain()
        }
    }

    private fun listen(mp: MediaPlayer) {
        mp.setOnCompletionListener { if (player === mp) onCompleted() }
        mp.setOnErrorListener { _, what, extra ->
            Log.w(TAG, "player error what=$what extra=$extra")
            when (mp) {
                standby -> unchain()
                player -> advanceInternal(fromError = true)
            }
            true
        }
    }

    private fun playTrack(track: Track) {
        handler.removeCallbacks(tickRunnable)
        releasePlayer()
        interruption.forget()
        current = track
        positionMs = 0L
        playing = false
        prepared = false
        pendingPlay = true
        yielded = false // a new song is asked for: it takes its place again
        val base = baseUrl()
        val resolved = if (base.isBlank()) null else resolveMediaUrl(track.url, base)
        if (resolved == null) {
            advanceInternal(fromError = true)
            return
        }
        val mp = MediaPlayer()
        player = mp
        volume = 1f // a new player's own
        applyVolume(voiceLevel())
        try {
            mp.setAudioAttributes(attributes)
            mp.setOnPreparedListener {
                if (player !== mp) return@setOnPreparedListener
                prepared = true
                mp.isLooping = repeatOne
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
                preheat()
                sendPlayback()
                emit()
            }
            listen(mp)
            mp.setDataSource(resolved)
            mp.prepareAsync()
        } catch (e: Exception) {
            Log.e(TAG, "prepare failed", e)
            advanceInternal(fromError = true)
            return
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
        if (!prepared && !pendingPlay) {
            pendingPlay = true
            emit() // it is on its way again
        }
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
        if (repeatOne) {
            player?.seekTo(0)
            if (playing) player?.start()
            positionMs = 0L
            sendPlayback()
            emit()
            return
        }
        positionMs = maxOf(positionMs, current?.durationMs ?: 0)
        advanceInternal()
    }

    private fun advanceInternal(fromError: Boolean = false) {
        val old = current
        if (old != null) sendMessage(WireCodec.playback(old.id, positionMs, false))
        val next = queue.advance(if (fromError) null else old)
        if (next == null) {
            current = null
            stopInternal()
            sendMessage(WireCodec.music("stop"))
            return
        }
        val ready = standby
        if (ready == null || !buffered || waitingFor != next) {
            playTrack(next)
            return
        }
        standby = null
        waitingFor = null
        buffered = false
        releasePlayer()
        interruption.forget()
        current = next
        positionMs = 0
        player = ready
        prepared = true
        pendingPlay = false
        playing = false
        try {
            if (requestFocus()) {
                if (!ready.isPlaying) ready.start()
                playing = true
                startTick()
            } else if (ready.isPlaying) {
                ready.pause()
            }
        } catch (e: RuntimeException) {
            Log.w(TAG, "handoff failed", e)
            playTrack(next)
            return
        }
        preheat()
        sendPlayback()
        emit()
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
        repeatOne = false
        interruption.forget()
        yielded = false
        abandonFocus()
        emit()
    }

    private fun releasePlayer() {
        unchain()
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
            yielded = false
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

    /** [herVoice]: how loud Velody speaks right now. */
    private fun applyVolume(herVoice: Float) {
        val wanted = if (hisTurn || heSpeaks()) TURN_VOLUME else if (herVoice > DUCK_THRESHOLD) DUCK_VOLUME else 1f
        if (volume == wanted) return
        volume = wanted
        try {
            player?.setVolume(wanted, wanted)
            if (buffered) standby?.setVolume(wanted, wanted)
        } catch (_: Exception) {
        }
    }

    private fun startTick() {
        handler.removeCallbacks(tickRunnable)
        handler.postDelayed(tickRunnable, TICK_MS)
    }

    private fun sendPlayback() {
        val track = current ?: return
        sendMessage(WireCodec.playback(track.id, positionMs, playing, if (repeatOne) null else queue.remaining,
            if (repeatOne) null else queue.next?.id, track.playlist))
    }

    private fun emit() {
        onState(MusicState(current, playing, positionMs, queue.previous, queue.next != null, queue.shuffle, repeatOne, queue.playlist(), yielded, pendingPlay && !prepared))
    }

    companion object {
        private const val TAG = "MusicPlayer"
        private const val TICK_MS = 250L
        private const val DUCK_THRESHOLD = 0.05f
        private const val DUCK_VOLUME = 0.25f
        private const val TURN_VOLUME = 0.15f
        private const val TURN_RELEASE_MS = 1_000L
    }
}
