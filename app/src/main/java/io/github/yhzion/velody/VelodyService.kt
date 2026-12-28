package io.github.yhzion.velody

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.IntentFilter
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.util.Log
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.Mode
import io.github.yhzion.velody.voice.UiState
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.voice.WakeState
import androidx.core.content.ContextCompat

/** A foreground start may still be queued when the user mutes, stops or starts again. */
internal class ServiceGate {
    private var serial = 0L
    private var wanted: Long? = null
    private var shown = false
    private var listeningSince: Long? = null

    @Synchronized
    fun open(listening: Boolean = false): Long {
        val ticket = ++serial
        wanted = ticket
        listeningSince = if (listening) listeningSince ?: ticket else null
        return ticket
    }

    /** A song can refresh the notice between a swipe and its delivery without closing the mic. */
    @Synchronized
    fun sameRecording(ticket: Long): Boolean = listeningSince?.let { ticket in it..serial } == true

    @Synchronized
    fun active(): Long? = if (shown) wanted else null

    /** The ticket a start may still be waiting for. */
    @Synchronized
    fun latest(): Long? = wanted

    @Synchronized
    fun close(): Boolean {
        wanted = null
        listeningSince = null
        return shown.also { shown = false }
    }

    @Synchronized
    fun pending(ticket: Long): Boolean = wanted == ticket

    @Synchronized
    fun enter(ticket: Long): Boolean {
        if (wanted != ticket) return false
        shown = true
        return true
    }
}

private const val ACTION_DISMISS = "io.github.yhzion.velody.RESIDENT_DISMISSED"

/** Also works when the only notification is an ordinary one and the service is not running. */
class StopReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val id = intent.identifier ?: return
        val controller = VelodyRuntime.instance as? VoiceController
        if (intent.action == ACTION_DISMISS) {
            val ticket = intent.getLongExtra("ticket", -1)
            controller?.notificationDismissed(id, ticket)
        } else if (controller == null) VoiceController.stopIfDormant(context, id)
        else controller.notificationStop(id)
    }
}

class VelodyService : Service() {
    private var wakeLock: PowerManager.WakeLock? = null
    private var activeTicket: Long? = null
    private val notificationAccess = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            val current = owner ?: return
            if (current.ui.value.resident && !notificationsAllowed(context)) current.stopFromService()
        }
    }

    override fun onCreate() {
        super.onCreate()
        val filter = IntentFilter(NotificationManager.ACTION_APP_BLOCK_STATE_CHANGED).apply {
            addAction(NotificationManager.ACTION_NOTIFICATION_CHANNEL_BLOCK_STATE_CHANGED)
        }
        ContextCompat.registerReceiver(this, notificationAccess, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val ticket = intent?.getLongExtra(EXTRA_TICKET, -1L) ?: -1L
        val id = intent?.identifier
        val controller = synchronized(gate) {
            if (id == null || !gate.pending(ticket) || ownerId != id) null else owner
        }
        if (controller == null || id == null) {
            if (activeTicket == null) {
                if (id != null && owner == null) {
                    // A cancelled start must still meet Android's promotion deadline before leaving.
                    val ended = notification(this, id, false, false, false, true)
                    val type = if (intent.getBooleanExtra(EXTRA_LISTENING, false)) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                        else ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                    if (show(ended, type)) stopForeground(STOP_FOREGROUND_REMOVE)
                }
                stopSelf(startId)
            }
            return START_NOT_STICKY
        }
        val listening = intent.getBooleanExtra(EXTRA_LISTENING, false)
        val playing = intent.getBooleanExtra(EXTRA_SONG, false)
        val navigating = intent.getBooleanExtra(EXTRA_WAY, false)
        val resident = intent.getBooleanExtra(EXTRA_RESIDENT, false)
        val microphone = ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
        val types = (if (listening) microphone else 0) or
            (if (playing || navigating) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else 0) or
            (if (navigating) ServiceInfo.FOREGROUND_SERVICE_TYPE_LOCATION else 0)
        val notice = notification(this, id, listening, navigating, playing, resident, ticket, controller.ui.value)
        val promoted = show(notice, types)
        val withoutMic = !promoted && !resident && navigating && listening && show(notice, types and microphone.inv())
        if ((!promoted && !withoutMic) || (resident && !notificationsAllowed(this)) || !gate.enter(ticket)) {
            if (gate.pending(ticket) && resident) controller.notificationStop(id)
            if (promoted || withoutMic) stopForeground(STOP_FOREGROUND_REMOVE)
            releaseWakeLock()
            stopSelf(startId)
            return START_NOT_STICKY
        }
        activeTicket = ticket
        clearIdle(this)
        acquireWakeLock()
        if (resident && listening) controller.promotion(id)
        return START_NOT_STICKY
    }

    private fun show(notification: Notification, types: Int): Boolean = try {
        startForeground(NOTIF_ID, notification, types)
        true
    } catch (e: Exception) {
        Log.w(TAG, "startForeground failed", e)
        false
    }

    override fun onDestroy() {
        unregisterReceiver(notificationAccess)
        releaseWakeLock()
        val controller = synchronized(gate) { if (activeTicket?.let(gate::pending) == true) owner else null }
        if (controller?.ui?.value?.resident == true) controller.stopFromService()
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
        } catch (e: Exception) {
            Log.w(TAG, "wake lock release failed", e)
        }
    }

    companion object {
        private val gate = ServiceGate()
        private val main = Handler(Looper.getMainLooper())
        @Volatile private var owner: VoiceController? = null
        @Volatile private var ownerId: String? = null
        private const val EXTRA_TICKET = "ticket"
        private const val EXTRA_RESIDENT = "resident"
        private const val EXTRA_LISTENING = "listening"
        private const val EXTRA_SONG = "song"
        private const val EXTRA_WAY = "way"
        private const val TAG = "VelodyService"
        private const val CHANNEL_ID = "velody_listening"
        private const val NOTIF_ID = 1001
        private const val IDLE_ID = 1002

        internal fun sameRecording(ticket: Long) = gate.sameRecording(ticket)

        internal fun notificationsAllowed(context: Context): Boolean {
            if (Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
                PackageManager.PERMISSION_GRANTED) return false
            val manager = context.getSystemService(NotificationManager::class.java)
            return manager.areNotificationsEnabled() && manager.getNotificationChannel(CHANNEL_ID)?.importance != NotificationManager.IMPORTANCE_NONE
        }

        // Changed words, not another foreground type of the running service.
        internal fun refresh(context: Context, controller: VoiceController, id: String, listening: Boolean,
                             playing: Boolean, navigating: Boolean): Boolean {
            if (Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
                PackageManager.PERMISSION_GRANTED) return false
            val ticket = synchronized(gate) {
                if (owner !== controller || ownerId != id) return false
                gate.latest() ?: return false
            }
            // Publish after any in-flight onStartCommand, using the state current at publication.
            main.post {
                synchronized(gate) {
                    if (owner === controller && ownerId == id && gate.active() == ticket) {
                        val notice = notification(context, id, listening, navigating, playing, true, ticket, controller.ui.value)
                        context.getSystemService(NotificationManager::class.java).notify(NOTIF_ID, notice)
                    }
                }
            }
            return true
        }

        internal fun start(context: Context, controller: VoiceController, id: String, listening: Boolean,
                           songOn: Boolean, navigating: Boolean, resident: Boolean) {
            val ticket = synchronized(gate) {
                owner = controller
                ownerId = id
                gate.open(listening)
            }
            val start = Intent(context, VelodyService::class.java).setIdentifier(id)
                .putExtra(EXTRA_TICKET, ticket).putExtra(EXTRA_RESIDENT, resident)
                .putExtra(EXTRA_LISTENING, listening).putExtra(EXTRA_SONG, songOn).putExtra(EXTRA_WAY, navigating)
            checkNotNull(context.startForegroundService(start))
        }

        internal fun stop(context: Context) {
            val running = synchronized(gate) {
                owner = null
                ownerId = null
                gate.close()
            }
            if (running) context.stopService(Intent(context, VelodyService::class.java))
        }

        internal fun idle(context: Context, id: String, learning: UiState? = null) {
            if (Build.VERSION.SDK_INT >= 33 && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) !=
                PackageManager.PERMISSION_GRANTED) return
            context.getSystemService(NotificationManager::class.java).notify(IDLE_ID,
                notification(context, id, listening = false, navigating = false, playing = false, resident = true, ui = learning))
        }

        internal fun clearIdle(context: Context) {
            context.getSystemService(NotificationManager::class.java).cancel(IDLE_ID)
        }

        private fun notification(context: Context, id: String, listening: Boolean, navigating: Boolean,
                                 playing: Boolean, resident: Boolean, ticket: Long = -1, ui: UiState? = null): Notification {
            val manager = context.getSystemService(NotificationManager::class.java)
            val channel = NotificationChannel(CHANNEL_ID, "Velody listening", NotificationManager.IMPORTANCE_LOW)
            channel.description = "Shown while you talk to Velody or listen to music."
            manager.createNotificationChannel(channel)
            val open = PendingIntent.getActivity(context, 0,
                Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP), PendingIntent.FLAG_IMMUTABLE)
            val stop = PendingIntent.getBroadcast(context, 1,
                Intent(context, StopReceiver::class.java).setIdentifier(id), PendingIntent.FLAG_IMMUTABLE)
            val stopAction = Notification.Action.Builder(
                Icon.createWithResource(context, R.drawable.ic_velody_notify), "Stop", stop,
            ).build()
            val title = when {
                ui?.wake == WakeState.WAITING -> "Wake word · on this phone only"
                ui?.wake == WakeState.UNLOCKING -> "Waiting for unlock · no voice sent"
                ui?.wake == WakeState.TALKING -> "Conversation active · voice may be sent"
                ui?.wake == WakeState.LEARNING -> "Learning your voice · nothing sent"
                resident && ui?.mode == Mode.CONTINUOUS && ui.connection != Connection.ONLINE -> "Reconnecting · no voice sent"
                navigating -> "Velody is navigating"
                listening -> "Talking with Velody"
                playing -> "Velody is playing music"
                else -> "Velody is on · microphone off"
            }
            val detail = when {
                resident -> "Stop turns off all Velody features."
                navigating -> "Open the app to see the map"
                listening -> "Turn on or mute the microphone in the app"
                else -> "Touch and hold the screen in the app to talk"
            }
            return Notification.Builder(context, CHANNEL_ID)
                .setSmallIcon(R.drawable.ic_velody_notify)
                .setContentTitle(title).setContentText(detail).setContentIntent(open)
                .setOnlyAlertOnce(true).setOngoing(true).addAction(stopAction)
                .apply {
                    if (listening && resident) {
                        val dismiss = Intent(context, StopReceiver::class.java).setIdentifier(id)
                            .setAction(ACTION_DISMISS).putExtra("ticket", ticket)
                        setDeleteIntent(PendingIntent.getBroadcast(context, ticket.toInt(), dismiss, PendingIntent.FLAG_IMMUTABLE))
                    }
                }
                .apply { if (Build.VERSION.SDK_INT >= 31) setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE) }
                .build()
        }
    }
}
