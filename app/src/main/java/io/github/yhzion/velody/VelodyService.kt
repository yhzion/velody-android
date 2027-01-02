package io.github.yhzion.velody

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.drawable.Icon
import android.media.AudioAttributes
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Bundle
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import io.github.yhzion.velody.voice.MusicState
import io.github.yhzion.velody.voice.Track
import io.github.yhzion.velody.voice.VoiceController
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.math.abs

/**
 * Whether the service is to run. The system ends the app when a service it is still starting is stopped
 * before it has shown its notification, so one called off that early is let in and leaves by itself.
 */
class ServiceGate {
    private var wanted = false
    private var shown = false
    private var serial = 0L
    @Volatile internal var request: Start? = null
        private set

    /** One command, not one service lifetime. Promotion can still be revoked before dispatch. */
    internal class Start(val id: Long, val wasWanted: Boolean) {
        val result = MutableStateFlow<Boolean?>(null)
        val ready get() = result.value == true
        val viable get() = result.value != false

        suspend fun await(): Start? = if (result.first { it != null } == true) this else null

        fun expire() {
            result.compareAndSet(null, false) // a late notification cannot revive a timed-out start
        }
    }

    /** A start is on its way, and until it has come nothing is stopped from outside. Returns whether the service was there already. */
    @Synchronized
    fun open(): Boolean {
        val wasShown = shown
        request?.result?.value = false
        request = Start(++serial, wanted)
        wanted = true
        shown = false
        return wasShown
    }

    /** The system did not take the start that [open] was for. */
    @Synchronized
    fun refused(wasShown: Boolean) {
        shown = wasShown
        wanted = request?.wasWanted == true
        invalidate()
    }

    @Synchronized
    internal fun failed(id: Long) {
        if (id != serial) return
        shown = false
        invalidate()
    }

    private fun invalidate() {
        request?.result?.value = false
        request = null
    }

    @Synchronized
    fun isWanted() = wanted

    /** Returns whether the service can be stopped from outside now. */
    @Synchronized
    fun close(): Boolean {
        wanted = false
        invalidate()
        return shown.also { shown = false }
    }

    /** The service shows its notification. Returns whether it is still wanted. */
    @Synchronized
    fun enter(id: Long = serial): Boolean {
        // An older command must not confirm a newer start or let it be stopped early.
        if (id == serial || request == null) {
            shown = wanted
            if (wanted) request?.result?.compareAndSet(null, true)
        }
        return wanted
    }
}

class VelodyService : Service() {
    private var wakeLock: PowerManager.WakeLock? = null
    private val mainHandler = Handler(Looper.getMainLooper())
    /**
     * There only while a song is, and not once another player has taken its place. Android hands the media keys to the
     * app that last made a sound and has a session, active or not: one kept while Velody talks or drives him would take
     * them from the music app he had paused.
     */
    internal var mediaSession: MediaSession? = null
        private set

    /** One for each session: Android keeps a headset's first press of a double press in it. */
    internal lateinit var mediaCallback: MediaSession.Callback
        private set
    private var listening = true
    private var navigating = false
    private var following = false
    private var music = MusicState()
    private var metadataTrack: Track? = null
    private var artworkCall: Call? = null
    private var artwork: Bitmap? = null
    private var foregroundShown = false
    private var requestId = 0L
    private var published: Published? = null

    private class Published(val state: Int, val speed: Float, val position: Long, val at: Long)

    override fun onCreate() {
        super.onCreate()
        createChannel()
        runningService = this
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            // An old notification must never construct a controller or reopen a voice link.
            (VelodyRuntime.instance as? VoiceController)?.stopFromService()
            // An Android task goes on without his microphone and music. The start that says so is on its way.
            if (gate.isWanted()) return START_NOT_STICKY
            foregroundShown = false // the last word of the song must not put the notification back
            stopForeground(STOP_FOREGROUND_REMOVE)
            releaseWakeLock()
            stopSelf(startId) // a start that was called off meanwhile leaves by itself
            return START_NOT_STICKY
        }
        if (intent?.action == ACTION_MEDIA) {
            intent.getStringExtra(EXTRA_MEDIA_ACTION)?.let { media(it) }
            // A touch that outlives the service which showed the button makes a new one: that one leaves again.
            if (!foregroundShown) {
                stopSelf(startId)
                return START_NOT_STICKY
            }
            return if (following) START_NOT_STICKY else START_STICKY
        }
        requestId = intent?.getLongExtra(EXTRA_START, 0L) ?: 0L
        listening = intent?.getBooleanExtra(EXTRA_LISTENING, true) ?: true
        val songOn = intent?.getBooleanExtra(EXTRA_SONG, false) ?: false
        navigating = intent?.getBooleanExtra(EXTRA_WAY, false) ?: false
        following = !listening && !songOn && !navigating // only an Android task keeps it here
        music = VelodyRuntime.instance?.ui?.value?.music ?: MusicState()
        updateMediaSession(music) // first: the notification carries the session's token
        val notification = buildNotification(listening, navigating, following, music)
        val types = (if (listening) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else 0) or
            (if (songOn || navigating) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else 0) or
            (if (navigating) ServiceInfo.FOREGROUND_SERVICE_TYPE_LOCATION else 0) or
            (if (following) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC else 0)
        // Android lets no microphone be opened from the background. On a way the rest goes on without it: she still says the turns.
        val promoted = show(notification, types)
        if (!promoted) phoneTasks?.cancelPhone() else if (!listening) phoneTasks?.endPhoneTurn()
        if (!promoted && !(navigating && listening && show(notification, types and ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE.inv()))) {
            foregroundShown = false
            gate.failed(requestId)
            releaseWakeLock()
            stopSelf(startId)
            return START_NOT_STICKY
        }
        foregroundShown = true
        if (!gate.enter(requestId)) {
            foregroundShown = false
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf(startId) // a newer start is already on its way otherwise
            return START_NOT_STICKY
        }
        acquireWakeLock()
        return if (following) START_NOT_STICKY else START_STICKY // the task is gone with the app
    }

    private fun media(action: String, positionMs: Long = PlaybackState.PLAYBACK_POSITION_UNKNOWN) {
        (VelodyRuntime.instance as? VoiceController)?.media(action, positionMs)
    }

    private fun show(notification: Notification, types: Int): Boolean = try {
        startForeground(NOTIF_ID, notification, types)
        true
    } catch (e: Exception) {
        Log.w(TAG, "startForeground failed", e)
        false
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        if (runningService === this) phoneTasks?.cancelPhone()
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        foregroundShown = false
        if (runningService === this) {
            if (gate.isWanted()) phoneTasks?.cancelPhone() else phoneTasks?.endPhoneTurn()
            gate.failed(requestId)
            runningService = null
        }
        closeSession()
        // A song's last states come from another thread than the stop, and one may have put the notification back.
        getSystemService(NotificationManager::class.java).cancel(NOTIF_ID)
        releaseWakeLock()
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun acquireWakeLock() {
        if (wakeLock?.isHeld == true) return
        try {
            val pm = getSystemService(Context.POWER_SERVICE) as PowerManager
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "velody:stream").apply {
                setReferenceCounted(false)
                acquire()
            }
        } catch (e: Exception) {
            Log.w(TAG, "wake lock failed", e)
        }
    }

    private fun releaseWakeLock() {
        val lock = wakeLock
        wakeLock = null
        try {
            if (lock?.isHeld == true) lock.release()
        } catch (_: Exception) {
        }
    }

    private fun createChannel() {
        val nm = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(CHANNEL_ID, "Velody listening", NotificationManager.IMPORTANCE_LOW)
        channel.description = "Shown while you talk to Velody or listen to music."
        nm.createNotificationChannel(channel)
    }

    /** [listening]: a conversation is open; his microphone may be muted while she answers. [following]: a task is stopped in the app, where it is seen. */
    private fun buildNotification(listening: Boolean, navigating: Boolean, following: Boolean, music: MusicState): Notification {
        val openIntent = Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
        val openPending = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val stopIntent = Intent(this, VelodyService::class.java).setAction(ACTION_STOP)
        val stopPending = PendingIntent.getService(
            this,
            1,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val stopAction = Notification.Action.Builder(
            Icon.createWithResource(this, R.drawable.ic_velody_notify),
            "Stop",
            stopPending,
        ).build()
        val builder = Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_velody_notify)
            .setContentIntent(openPending)
            .setOngoing(true)
        val track = music.current
        if (track != null) {
            builder.setContentTitle(track.title.ifBlank { "Velody is playing music" })
                .setContentText(track.artist.ifBlank { "Velody music" })
                .setLargeIcon(artwork)
                .setStyle(
                    Notification.MediaStyle()
                        .setMediaSession(mediaSession?.sessionToken)
                        .setShowActionsInCompactView(0, 1, 2),
                )
            builder.addAction(mediaAction("previous", "Previous", android.R.drawable.ic_media_previous, 2))
            val on = music.playing || music.loading
            val playPause = if (on) "pause" else "play"
            val playPauseTitle = if (on) "Pause" else "Play"
            val playPauseIcon = if (on) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play
            builder.addAction(mediaAction(playPause, playPauseTitle, playPauseIcon, 3))
            builder.addAction(mediaAction("next", "Next", android.R.drawable.ic_media_next, 4))
        } else {
            val (title, text) = when {
                navigating -> "Velody is navigating" to "Open the app to see the map"
                listening -> "Talking with Velody" to "Turn on or mute the microphone in the app"
                following -> "Velody is following an Android task" to "Open the app to see how it goes"
                else -> "Velody is playing music" to "Touch and hold the screen in the app to talk"
            }
            builder.setContentTitle(title).setContentText(text)
        }
        if (!following) builder.addAction(stopAction)
        return builder.build()
    }

    private fun mediaAction(action: String, title: String, icon: Int, requestCode: Int): Notification.Action {
        val intent = Intent(this, VelodyService::class.java)
            .setAction(ACTION_MEDIA)
            .putExtra(EXTRA_MEDIA_ACTION, action)
        val pending = PendingIntent.getService(
            this,
            requestCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Action.Builder(Icon.createWithResource(this, icon), title, pending).build()
    }

    private fun updateMusic(state: MusicState) {
        val notificationChanged = music.current != state.current || music.playing != state.playing ||
            music.loading != state.loading || music.yielded != state.yielded ||
            music.previous != state.previous || music.next != state.next
        music = state
        updateMediaSession(state)
        if (notificationChanged) postNotification()
    }

    /** The last state always wins. One that comes after the service was told to stop is taken down in [onDestroy]. */
    private fun postNotification() {
        if (!foregroundShown) return
        val notification = buildNotification(listening, navigating, following, music)
        getSystemService(NotificationManager::class.java).notify(NOTIF_ID, notification)
    }

    private fun updateMediaSession(state: MusicState) {
        val track = state.current?.takeUnless { state.yielded } ?: return closeSession()
        val session = mediaSession ?: openSession().also { mediaSession = it }
        if (metadataTrack != track) showTrack(session, track)
        publishPosition(session, state)
        if (!session.isActive) session.setActive(true)
    }

    /** The position runs on by itself in whoever shows it: it is told again only when it does something else, not at every tick. */
    private fun publishPosition(session: MediaSession, state: MusicState) {
        val now = SystemClock.elapsedRealtime()
        // A song on its way counts as playing: a headset's one button then stops it coming, instead of asking for it again.
        val code = if (state.playing || state.loading) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED
        val speed = if (state.playing) 1f else 0f
        val last = published
        if (last != null && last.state == code && last.speed == speed) {
            val expected = last.position + ((now - last.at) * speed).toLong()
            if (abs(state.positionMs - expected) < POSITION_SLACK_MS) return
        }
        published = Published(code, speed, state.positionMs, now)
        session.setPlaybackState(playbackState(code, state.positionMs, speed))
    }

    /** Title and artist at once, the cover when it has come. Without one the song is shown and steered the same. */
    private fun showTrack(session: MediaSession, track: Track) {
        forgetTrack()
        metadataTrack = track
        session.setMetadata(mediaMetadata(track, null))
        val url = (VelodyRuntime.instance as? VoiceController)?.mediaArtworkUrl(track)?.toHttpUrlOrNull() ?: return
        val call = artworkClient.newCall(Request.Builder().url(url).build())
        artworkCall = call
        call.enqueue(object : Callback {
            override fun onFailure(call: Call, e: IOException) {
                Log.i(TAG, "no artwork: ${e.javaClass.simpleName}")
            }

            override fun onResponse(call: Call, response: Response) {
                val bitmap = try {
                    response.use { decodeArtwork(it) }
                } catch (e: IOException) {
                    Log.i(TAG, "no artwork: ${e.javaClass.simpleName}")
                    null
                } ?: return
                mainHandler.post {
                    if (artworkCall !== call || runningService !== this@VelodyService) return@post
                    artwork = bitmap
                    session.setMetadata(mediaMetadata(track, bitmap))
                    postNotification()
                }
            }
        })
    }

    private fun forgetTrack() {
        artworkCall?.cancel()
        artworkCall = null
        artwork = null
        metadataTrack = null
        published = null
    }

    private fun sessionCallback() = object : MediaSession.Callback() {
        override fun onPlay() = media("play")
        override fun onPause() = media("pause")
        override fun onSkipToNext() = media("next")
        override fun onSkipToPrevious() = media("previous")
        override fun onSeekTo(pos: Long) {
            published = null // the media controls forget the position on a seek and wait to be told, however small it was
            media("seek", pos)
        }
        override fun onFastForward() = media("seek_by", 10_000L)
        override fun onRewind() = media("seek_by", -10_000L)
        override fun onStop() = media("stop")

        // The media controls of Android 13 take the notification's place: its Stop is offered there too.
        override fun onCustomAction(action: String, extras: Bundle?) {
            if (action != ACTION_STOP) return
            startService(Intent(this@VelodyService, VelodyService::class.java).setAction(ACTION_STOP))
        }
    }

    private fun openSession() = MediaSession(this, TAG).apply {
        mediaCallback = sessionCallback()
        setCallback(mediaCallback)
        setPlaybackToLocal(
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build(),
        )
    }

    private fun closeSession() {
        forgetTrack()
        mediaSession?.release()
        mediaSession = null
    }

    private fun mediaMetadata(track: Track, artwork: Bitmap?): MediaMetadata {
        val builder = MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_MEDIA_ID, track.id)
        // A length of 0 would hold every reader of the position at 0; left out, it is simply unknown.
        if (track.durationMs > 0) builder.putLong(MediaMetadata.METADATA_KEY_DURATION, track.durationMs)
        track.title.takeIf { it.isNotBlank() }?.let { builder.putString(MediaMetadata.METADATA_KEY_TITLE, it) }
        track.artist.takeIf { it.isNotBlank() }?.let { builder.putString(MediaMetadata.METADATA_KEY_ARTIST, it) }
        artwork?.let { builder.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, it) }
        return builder.build()
    }

    private fun playbackState(state: Int, position: Long, speed: Float): PlaybackState =
        PlaybackState.Builder()
            .setActions(
                PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or
                    PlaybackState.ACTION_PLAY_PAUSE or PlaybackState.ACTION_SKIP_TO_NEXT or
                    PlaybackState.ACTION_SKIP_TO_PREVIOUS or PlaybackState.ACTION_SEEK_TO or
                    PlaybackState.ACTION_FAST_FORWARD or PlaybackState.ACTION_REWIND or
                    PlaybackState.ACTION_STOP,
            )
            .addCustomAction(PlaybackState.CustomAction.Builder(ACTION_STOP, "Stop", R.drawable.ic_media_stop).build())
            .setState(state, position.coerceAtLeast(0), speed)
            .build()

    companion object {
        private val gate = ServiceGate()
        @Volatile private var runningService: VelodyService? = null

        // No phone action is a background task. Leave the independent Veloride ticket alone.
        private val phoneTasks get() = (VelodyRuntime.instance as? VoiceController)?.tasks

        /** The audio thread reports every music state; service and notification work stays on the main thread. */
        fun onMusicState(state: MusicState) {
            val service = runningService ?: return
            service.mainHandler.post {
                if (runningService === service) service.updateMusic(state)
            }
        }

        internal val request get() = gate.request

        /** Again with another purpose, it changes to that one. With none of the three it follows an Android task. */
        fun start(context: Context, listening: Boolean, songOn: Boolean, navigating: Boolean) {
            val wasShown = gate.open()
            try {
                val started = context.startForegroundService(
                    Intent(context, VelodyService::class.java).setAction(ACTION_START)
                        .putExtra(EXTRA_START, checkNotNull(gate.request).id)
                        .putExtra(EXTRA_LISTENING, listening).putExtra(EXTRA_SONG, songOn).putExtra(EXTRA_WAY, navigating),
                )
                checkNotNull(started) { "Foreground service start refused" }
            } catch (e: Exception) {
                gate.refused(wasShown)
                phoneTasks?.cancelPhone()
                throw e
            }
        }

        fun stop(context: Context) {
            if (gate.close()) context.stopService(Intent(context, VelodyService::class.java))
        }

        private const val ACTION_START = "io.github.yhzion.velody.START"
        private const val EXTRA_START = "start"
        private const val EXTRA_LISTENING = "listening"
        private const val EXTRA_SONG = "song"
        private const val EXTRA_WAY = "way"
        private const val ACTION_STOP = "io.github.yhzion.velody.STOP"
        private const val ACTION_MEDIA = "io.github.yhzion.velody.MEDIA"
        private const val EXTRA_MEDIA_ACTION = "mediaAction"
        private const val TAG = "VelodyService"
        private const val CHANNEL_ID = "velody_listening"
        private const val NOTIF_ID = 1001
        private const val ART_BYTES = 2L * 1024 * 1024
        private const val ART_SIDE = 640
        private const val POSITION_SLACK_MS = 1_000L
        private val artworkClient by lazy { OkHttpClient.Builder().callTimeout(10, TimeUnit.SECONDS).build() }

        /** The cover, no larger than a car or the shade shows it; null when it is no picture or far too large. */
        private fun decodeArtwork(response: Response): Bitmap? {
            val source = response.body?.source() ?: return null
            if (!response.isSuccessful || source.request(ART_BYTES + 1)) return null
            val bytes = source.readByteArray()
            val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
            options.inSampleSize = 1
            while (maxOf(options.outWidth, options.outHeight) / options.inSampleSize > ART_SIDE) options.inSampleSize *= 2
            options.inJustDecodeBounds = false
            return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
        }
    }
}
