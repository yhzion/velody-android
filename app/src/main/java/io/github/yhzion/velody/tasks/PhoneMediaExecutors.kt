package io.github.yhzion.velody.tasks

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.WallpaperManager
import android.content.ComponentName
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.pm.PackageManager
import android.database.Cursor
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.media.MediaMetadata
import android.media.session.MediaController
import android.media.session.MediaSession
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.provider.BaseColumns
import android.provider.MediaStore
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import io.github.yhzion.velody.tasks.PhoneArgs as A
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.nio.file.attribute.BasicFileAttributes
import java.util.ArrayList
import java.util.Collections
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withTimeoutOrNull

/** A stable identity and an exact byte snapshot, not a filename-only match. */
internal class PhoneFileSnapshot(
    val id: String,
    val name: String,
    val bytes: ByteArray,
    val fileKey: String? = null,
) {
    override fun equals(other: Any?): Boolean = other is PhoneFileSnapshot &&
        id == other.id && name == other.name && fileKey == other.fileKey && bytes.contentEquals(other.bytes)

    override fun hashCode(): Int {
        var result = id.hashCode()
        result = 31 * result + name.hashCode()
        result = 31 * result + (fileKey?.hashCode() ?: 0)
        result = 31 * result + bytes.contentHashCode()
        return result
    }
}

internal data class PhoneMediaImage(
    val id: Long,
    val uri: String,
    val name: String,
    val pending: Boolean,
    val ownerPackage: String?,
    val volume: String?,
    val fields: Map<String, String?> = emptyMap(),
)

internal data class PhoneNotification(
    val key: String,
    val packageName: String,
    val tag: String?,
    val id: Int,
    val channelId: String?,
    val importance: Int,
    val text: String?,
    val foregroundService: Boolean,
    val redacted: Boolean,
    val userId: Int?,
)

internal data class PhoneChannel(
    val id: String,
    val name: String,
    val importance: Int,
    val userSetImportance: Boolean,
    val sound: String?,
    val userSetSound: Boolean,
    val settings: Map<String, String?> = emptyMap(),
)

internal data class PhoneMediaState(
    val state: Int,
    val actions: Long,
    val positionMs: Long,
    val updatedAtMs: Long,
    val speed: Float,
    val queueItemId: Long,
)

internal enum class PhoneMediaEventKind { PLAYBACK, METADATA, QUEUE }

internal data class PhoneMediaEvent(
    val token: Any,
    val kind: PhoneMediaEventKind,
    val atMs: Long,
    val state: PhoneMediaState? = null,
    val metadataId: String? = null,
    val queueItemId: Long? = null,
)

/** The session handle is the binding. A callback from another token is never evidence. */
internal interface PhoneMediaSession {
    val token: Any
    val label: String
    fun state(): PhoneMediaState?
    fun metadataId(): String?
    fun register(callback: (PhoneMediaEvent) -> Unit): AutoCloseable
    fun play()
    fun pause()
    fun skipToNext()
    fun seekTo(positionMs: Long)
}

/**
 * Low-level Android operations used by the executor. Implementations must not turn a setter's
 * return value into evidence; the executor performs the readback or same-token callback.
 */
internal interface PhoneMediaBackend {
    fun mediaSessions(): List<PhoneMediaSession>?
    fun files(): List<PhoneFileSnapshot>
    fun readFile(name: String): PhoneFileSnapshot?
    fun createFile(name: String): Boolean
    fun writeFile(name: String, bytes: ByteArray): Boolean
    fun deleteFile(name: String): Boolean

    fun images(name: String? = null): List<PhoneMediaImage>
    fun imageSource(source: String): ByteArray?
    fun insertImage(name: String, ownerPackage: String, volume: String, relativePath: String, mimeType: String): PhoneMediaImage?
    fun writeImage(uri: String, bytes: ByteArray): Boolean
    fun publishImage(uri: String): Boolean
    fun updateImage(uri: String, newName: String): Int
    fun deleteImage(uri: String): Int
    fun readImage(image: PhoneMediaImage): ByteArray?

    fun activeNotifications(): List<PhoneNotification>
    fun listenerNotifications(): List<PhoneNotification>?
    fun currentUserId(): Int?
    fun notificationsEnabled(): Boolean
    fun postNotification(tag: String, id: Int, channelId: String, text: String): Boolean
    fun cancelNotification(tag: String, id: Int): Boolean
    fun channel(id: String): PhoneChannel?
    fun channels(): List<PhoneChannel>
    fun createChannel(id: String, name: String, importance: Int): Boolean
    fun renameChannel(id: String, name: String): Boolean
    fun deleteChannel(id: String): Boolean

    fun wallpaperSupported(): Boolean
    fun wallpaperAllowed(): Boolean
    fun wallpaperId(which: Int): Int
    fun setWallpaper(bytes: ByteArray, which: Int): Int
    fun clearWallpaper(which: Int): Boolean
}

/** Immutable snapshots captured by prepare and checked again immediately before dispatch. */
internal sealed interface PhoneMediaBinding {
    data class Media(
        val session: PhoneMediaSession,
        val state: PhoneMediaState?,
        val metadataId: String?,
    ) : PhoneMediaBinding

    data class File(
        val target: PhoneFileSnapshot?,
        val files: List<PhoneFileSnapshot>,
    ) : PhoneMediaBinding

    data class Image(
        val target: PhoneMediaImage?,
        val images: List<PhoneMediaImage>,
        val bytes: ByteArray?,
    ) : PhoneMediaBinding

    data class Notifications(
        val items: List<PhoneNotification>,
        val channel: PhoneChannel?,
    ) : PhoneMediaBinding

    data class Channels(
        val items: List<PhoneChannel>,
        val channel: PhoneChannel?,
    ) : PhoneMediaBinding

    data class Wallpaper(
        val id: Int,
        val supported: Boolean,
        val allowed: Boolean,
        val bytes: ByteArray?,
    ) : PhoneMediaBinding
}

/**
 * The original immutable PhoneCommand is retained by identity. Dispatch never accepts a second,
 * caller-supplied command or a filename/URI/session selector from the caller.
 */
internal class PreparedPhoneMediaCommand internal constructor(
    val command: PhoneCommand,
    binding: PhoneMediaBinding?,
    internal val failure: ToolResult?,
    internal val owner: PhoneMediaExecutors?,
) {
    val binding: PhoneMediaBinding? = binding?.let(::freezeMediaBinding)

    internal constructor(command: PhoneCommand, binding: PhoneMediaBinding?) :
        this(command, binding, null, null)
}

internal typealias PreparedMediaCommand = PreparedPhoneMediaCommand

/**
 * Direct, low-level executors for the media/file/mediaStore/notification/channel/wallpaper
 * catalog slice. W callers must use prepare followed by dispatch after PhoneApproval. execute is
 * the already-approved convenience and follows that same path; it is not an approval bypass.
 */
internal class PhoneMediaExecutors(
    private val context: Context,
    private val backend: PhoneMediaBackend = AndroidPhoneMediaBackend(context),
    private val callbackTimeoutMs: Long = 2_000,
    private val clock: () -> Long = SystemClock::elapsedRealtime,
) : PhoneToolExecutor {
    constructor(context: Context, listener: NotificationListenerService) :
        this(context, AndroidPhoneMediaBackend(context, listener))

    init {
        require(callbackTimeoutMs > 0)
    }

    val supportedIds: Set<String> = Collections.unmodifiableSet(setOf(
        "media.sessions",
        "media.state",
        "media.play",
        "media.pause",
        "media.skip",
        "media.seek",
        "file.read",
        "file.create",
        "file.edit",
        "file.delete",
        "mediaStore.read",
        "mediaStore.create",
        "mediaStore.edit",
        "mediaStore.delete",
        "notification.read",
        "notification.post",
        "notification.cancel",
        "listener.read",
        "channel.read",
        "channel.create",
        "channel.change",
        "channel.delete",
        "wallpaper.get",
        "wallpaper.set",
        "wallpaper.clear",
    ))
    private val issued = Collections.synchronizedMap(
        java.util.WeakHashMap<PreparedPhoneMediaCommand, Boolean>(),
    )
    private val pending = Collections.synchronizedMap(
        java.util.WeakHashMap<PhoneCommand, java.lang.ref.WeakReference<PreparedPhoneMediaCommand>>(),
    )
    private val preparedCommands = Collections.synchronizedMap(
        java.util.WeakHashMap<PhoneCommand, Boolean>(),
    )
    private val consumedCommands = Collections.synchronizedMap(
        java.util.WeakHashMap<PhoneCommand, Boolean>(),
    )

    /** Prepare is side-effect free with respect to Android writes. Retain the returned prepared
     * object until dispatch or execute so the approval-time binding cannot be lost. */
    suspend fun prepare(command: PhoneCommand, rejected: (ToolResult) -> Unit = {}): PreparedPhoneMediaCommand? {
        if (command.tool.mode == PhoneTool.Mode.W &&
            (preparedCommands.containsKey(command) || consumedCommands.containsKey(command))
        ) return null
        val prepared = prepareInternal(command)
        prepared.failure?.let {
            rejected(it)
            return null
        }
        issued[prepared] = true
        if (command.tool.mode == PhoneTool.Mode.W) preparedCommands[command] = true
        synchronized(pending) {
            if (pending[command]?.get() != null) {
                issued.remove(prepared)
                return null
            }
            pending[command] = java.lang.ref.WeakReference(prepared)
        }
        return prepared
    }

    private fun prepareInternal(command: PhoneCommand): PreparedPhoneMediaCommand {
        if (!supported(command)) {
            return PreparedPhoneMediaCommand(
                command, null, ToolResult.Unavailable("Unsupported phone tool: ${command.tool.id}"), this,
            )
        }
        return try {
            when (command.tool.id) {
                "media.sessions" -> prepareMediaSessions(command)
                "media.state", "media.play", "media.pause", "media.skip", "media.seek" -> prepareMedia(command)
                "file.read" -> prepareFileRead(command)
                "file.create", "file.edit", "file.delete" -> prepareFileWrite(command)
                "mediaStore.read" -> prepareImageRead(command)
                "mediaStore.create", "mediaStore.edit", "mediaStore.delete" -> prepareImageWrite(command)
                "notification.read" -> prepared(command, PhoneMediaBinding.Notifications(immutable(ownNotifications()), null))
                "notification.post", "notification.cancel" -> prepareNotificationWrite(command)
                "listener.read" -> prepareListenerRead(command)
                "channel.read" -> prepared(command)
                "channel.create", "channel.change", "channel.delete" -> prepareChannelWrite(command)
                "wallpaper.get" -> prepareWallpaperGet(command)
                "wallpaper.set", "wallpaper.clear" -> prepareWallpaperWrite(command)
                else -> prepared(command, failure = ToolResult.Unavailable("Unsupported phone tool"))
            }
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: SecurityException) {
            PreparedPhoneMediaCommand(
                command, null, ToolResult.Unavailable("Permission or device policy denied the operation"), this,
            )
        } catch (_: Exception) {
            PreparedPhoneMediaCommand(
                command, null,
                ToolResult.Unverified(if (command.tool.mode == PhoneTool.Mode.R) ToolResult.Stage.READ else ToolResult.Stage.VERIFY),
                this,
            )
        }
    }

    private fun prepared(
        command: PhoneCommand,
        binding: PhoneMediaBinding? = null,
        failure: ToolResult? = null,
    ) = PreparedPhoneMediaCommand(command, binding, failure, this)

    /** Dispatch consumes one issued snapshot and rechecks its binding before any write. */
    suspend fun dispatch(prepared: PreparedPhoneMediaCommand): ToolResult {
        if (prepared.owner !== this || issued.remove(prepared) != true || !supported(prepared.command))
            return ToolResult.Ambiguous
        if (pending[prepared.command]?.get() === prepared) pending.remove(prepared.command)
        if (prepared.command.tool.mode == PhoneTool.Mode.W) consumedCommands[prepared.command] = true
        prepared.failure?.let { return it }
        val command = prepared.command
        currentCoroutineContext().ensureActive()
        return try {
            when (command.tool.id) {
                "media.sessions" -> readMediaSessions()
                "media.state" -> readMediaState(prepared)
                "media.play" -> writeMedia(command, prepared, PlaybackState.ACTION_PLAY, PlaybackState.STATE_PLAYING)
                "media.pause" -> writeMedia(command, prepared, PlaybackState.ACTION_PAUSE, PlaybackState.STATE_PAUSED)
                "media.skip" -> skipMedia(prepared)
                "media.seek" -> seekMedia(prepared)
                "file.read" -> readFile(prepared)
                "file.create" -> createFile(prepared)
                "file.edit" -> editFile(prepared)
                "file.delete" -> deleteFile(prepared)
                "mediaStore.read" -> readImage(prepared)
                "mediaStore.create" -> createImage(prepared)
                "mediaStore.edit" -> editImage(prepared)
                "mediaStore.delete" -> deleteImage(prepared)
                "notification.read" -> readNotifications()
                "notification.post" -> postNotification(prepared)
                "notification.cancel" -> cancelNotification(prepared)
                "listener.read" -> readListenerNotifications()
                "channel.read" -> readChannel(command)
                "channel.create" -> createChannel(prepared)
                "channel.change" -> changeChannel(prepared)
                "channel.delete" -> deleteChannel(prepared)
                "wallpaper.get" -> readWallpaper()
                "wallpaper.set" -> setWallpaper(prepared)
                "wallpaper.clear" -> clearWallpaper(prepared)
                else -> ToolResult.Unavailable("Unsupported phone tool")
            }
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: SecurityException) {
            ToolResult.Unavailable("Permission or device policy denied the operation")
        } catch (_: Exception) {
            ToolResult.Unverified(if (command.tool.mode == PhoneTool.Mode.R) ToolResult.Stage.READ else ToolResult.Stage.VERIFY)
        }
    }

    /** Non-suspending approval guard. It rechecks the immutable prepared binding without dispatching. */
    fun current(prepared: PreparedPhoneMediaCommand): Boolean {
        if (prepared.owner !== this || issued[prepared] != true || !supported(prepared.command)) return false
        if (prepared.command.tool.mode == PhoneTool.Mode.W && consumedCommands.containsKey(prepared.command)) {
            return false
        }
        return try {
            val recheck = prepareInternal(prepared.command)
            recheck.failure == null && bindingsMatch(prepared.command, prepared.binding, recheck.binding)
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
            false
        }
    }

    private fun bindingsMatch(
        command: PhoneCommand,
        expected: PhoneMediaBinding?,
        actual: PhoneMediaBinding?,
    ): Boolean {
        if (expected === actual) return true
        if (expected == null || actual == null || expected::class != actual::class) return false
        return when (expected) {
            is PhoneMediaBinding.Media -> {
                val other = actual as PhoneMediaBinding.Media
                if (!sameMediaToken(expected.session.token, other.session.token)) return false
                val state = other.state ?: return false
                when (command.tool.id) {
                    "media.play" -> state.actions and PlaybackState.ACTION_PLAY != 0L
                    "media.pause" -> state.actions and PlaybackState.ACTION_PAUSE != 0L
                    "media.skip" -> state.actions and PlaybackState.ACTION_SKIP_TO_NEXT != 0L &&
                        expected.metadataId == other.metadataId &&
                        expected.state?.queueItemId == other.state?.queueItemId
                    "media.seek" -> state.actions and PlaybackState.ACTION_SEEK_TO != 0L &&
                        expected.metadataId == other.metadataId &&
                        expected.state?.queueItemId == other.state?.queueItemId
                    "media.state" -> true
                    else -> expected == other
                }
            }
            is PhoneMediaBinding.File -> {
                val other = actual as PhoneMediaBinding.File
                fileOrNullMatch(expected.target, other.target) && sameFiles(expected.files, other.files)
            }
            is PhoneMediaBinding.Image -> {
                val other = actual as PhoneMediaBinding.Image
                expected.copy(bytes = null) == other.copy(bytes = null) && bytesMatch(expected.bytes, other.bytes)
            }
            is PhoneMediaBinding.Notifications -> expected == actual
            is PhoneMediaBinding.Channels -> expected == actual
            is PhoneMediaBinding.Wallpaper -> {
                val other = actual as PhoneMediaBinding.Wallpaper
                expected.copy(bytes = null) == other.copy(bytes = null) && bytesMatch(expected.bytes, other.bytes)
            }
        }
    }

    private fun fileOrNullMatch(a: PhoneFileSnapshot?, b: PhoneFileSnapshot?): Boolean =
        if (a == null || b == null) a === b else sameFile(a, b)

    private fun bytesMatch(a: ByteArray?, b: ByteArray?): Boolean =
        a === b || (a != null && b != null && a.contentEquals(b))

    /** Already-approved convenience; it deliberately does not skip prepare/dispatch binding checks. */
    override suspend fun execute(command: PhoneCommand): ToolResult {
        if (command.tool.mode == PhoneTool.Mode.X) {
            return ToolResult.Unavailable(command.tool.reason ?: "Unsupported phone operation")
        }
        if (!supported(command)) return ToolResult.Unavailable("Unsupported phone operation")
        val write = command.tool.mode == PhoneTool.Mode.W
        if (write && consumedCommands.containsKey(command)) return ToolResult.Ambiguous
        val pendingPrepared = pending.remove(command)?.get()
        if (write && pendingPrepared == null && preparedCommands.containsKey(command)) {
            return ToolResult.Ambiguous
        }
        val prepared = pendingPrepared ?: prepareInternal(command).also {
            if (it.failure == null) issued[it] = true
        }
        prepared.failure?.let {
            issued.remove(prepared)
            return it
        }
        if (write) consumedCommands[command] = true
        return dispatch(prepared)
    }

    private fun <T> immutable(values: List<T>): List<T> =
        Collections.unmodifiableList(ArrayList(values))
    private fun supported(command: PhoneCommand): Boolean =
        command.tool.id in supportedIds && command.tool.mode != PhoneTool.Mode.X &&
            PhoneToolCatalog[command.tool.id] === command.tool && command.tool.argumentType == command.args::class

    private fun unverified(stage: ToolResult.Stage = ToolResult.Stage.VERIFY) = ToolResult.Unverified(stage)

    private fun current(block: () -> Boolean): () -> Boolean = {
        try {
            block()
        } catch (_: Exception) {
            false
        }
    }

    // ---- Media sessions -------------------------------------------------

    private fun activeMediaSessions(): List<PhoneMediaSession>? = backend.mediaSessions()


    private fun prepareMedia(command: PhoneCommand): PreparedPhoneMediaCommand {
        val sessions = activeMediaSessions()
            ?: return prepared(command, failure = ToolResult.Unavailable("Media session listener is not connected"))
        if (sessions.isEmpty()) return prepared(command, failure = ToolResult.Unavailable("No active media session"))
        if (sessions.size != 1) return prepared(command, failure = ToolResult.Ambiguous)
        val session = sessions.single()
        val state = session.state()
        if (command.tool.mode == PhoneTool.Mode.W) {
            if (state == null) return prepared(command, failure = unverified(ToolResult.Stage.READ))
            if (command.tool.id == "media.seek" && (command.args as A.Seek).positionMs < 0) {
                return prepared(command, failure = ToolResult.Unavailable("Seek position must be non-negative"))
            }
            val required = when (command.tool.id) {
                "media.play" -> PlaybackState.ACTION_PLAY
                "media.pause" -> PlaybackState.ACTION_PAUSE
                "media.skip" -> PlaybackState.ACTION_SKIP_TO_NEXT
                "media.seek" -> PlaybackState.ACTION_SEEK_TO
                else -> 0L
            }
            if (required != 0L && state.actions and required == 0L) {
                return prepared(command, failure = ToolResult.Unavailable("Media action is not supported"))
            }
        }
        return prepared(command, PhoneMediaBinding.Media(session, state, session.metadataId()))
    }

    private fun prepareMediaSessions(command: PhoneCommand): PreparedPhoneMediaCommand {
        if (activeMediaSessions() == null) {
            return prepared(command, failure = ToolResult.Unavailable("Media session listener is not connected"))
        }
        return prepared(command)
    }

    private fun readMediaSessions(): ToolResult {
        val sessions = activeMediaSessions()
            ?: return ToolResult.Unavailable("Media session listener is not connected")
        val labels = immutable(sessions.map { it.label })
        return ToolResult.Answer("sessions=${labels.size};${labels.joinToString(",")}", current {
            activeMediaSessions()?.map { it.label } == labels
        })
    }

    private fun readMediaState(prepared: PreparedPhoneMediaCommand): ToolResult {
        val binding = prepared.binding as? PhoneMediaBinding.Media ?: return unverified(ToolResult.Stage.READ)
        val session = resolveMediaSession(binding.session) ?: return ToolResult.Ambiguous
        val state = session.state() ?: return unverified(ToolResult.Stage.READ)
        val text = "state=${state.state};position=${state.positionMs};actions=${state.actions};updated=${state.updatedAtMs}"
        return ToolResult.Answer(text, current {
            val now = resolveMediaSession(binding.session) ?: return@current false
            now.state()?.let { it.state == state.state && it.positionMs == state.positionMs && it.updatedAtMs == state.updatedAtMs } == true
        })
    }

    private suspend fun writeMedia(
        command: PhoneCommand,
        prepared: PreparedPhoneMediaCommand,
        action: Long,
        expectedState: Int,
    ): ToolResult {
        val binding = prepared.binding as? PhoneMediaBinding.Media ?: return unverified()
        binding.state ?: return unverified(ToolResult.Stage.READ)
        val session = boundMediaSession(binding.session, action) ?: return ToolResult.Ambiguous
        return awaitMedia(session, { session.playOrPause(command.tool.id) }, { event, _ ->
            event.kind == PhoneMediaEventKind.PLAYBACK && event.state?.state == expectedState
        })
    }

    private fun PhoneMediaSession.playOrPause(id: String) {
        if (id == "media.play") play() else pause()
    }

    private fun resolveMediaSession(session: PhoneMediaSession): PhoneMediaSession? {
        val sessions = activeMediaSessions() ?: return null
        if (sessions.size != 1) return null
        val current = sessions.single()
        return current.takeIf { sameMediaToken(it.token, session.token) }
    }

    private fun boundMediaSession(session: PhoneMediaSession, requiredAction: Long): PhoneMediaSession? {
        val current = resolveMediaSession(session) ?: return null
        val state = current.state() ?: return null
        return current.takeIf { state.actions and requiredAction != 0L }
    }

    private suspend fun skipMedia(prepared: PreparedPhoneMediaCommand): ToolResult {
        val binding = prepared.binding as? PhoneMediaBinding.Media ?: return unverified()
        val before = binding.state ?: return unverified(ToolResult.Stage.READ)
        val session = boundMediaSession(binding.session, PlaybackState.ACTION_SKIP_TO_NEXT) ?: return ToolResult.Ambiguous
        if (session.metadataId() != binding.metadataId || session.state()?.queueItemId != before.queueItemId) {
            return ToolResult.Ambiguous
        }
        val oldMetadata = binding.metadataId
        val oldQueue = before.queueItemId
        return awaitMedia(session, { session.skipToNext() }, { event, _ ->
            when (event.kind) {
                PhoneMediaEventKind.METADATA -> event.metadataId != null && event.metadataId != oldMetadata
                PhoneMediaEventKind.QUEUE -> event.queueItemId != null && event.queueItemId >= 0 && event.queueItemId != oldQueue
                else -> false
            }
        })
    }

    private suspend fun seekMedia(prepared: PreparedPhoneMediaCommand): ToolResult {
        val binding = prepared.binding as? PhoneMediaBinding.Media ?: return unverified()
        val before = binding.state ?: return unverified(ToolResult.Stage.READ)
        val session = boundMediaSession(binding.session, PlaybackState.ACTION_SEEK_TO) ?: return ToolResult.Ambiguous
        if (session.metadataId() != binding.metadataId || session.state()?.queueItemId != before.queueItemId) {
            return ToolResult.Ambiguous
        }
        val requested = (prepared.command.args as A.Seek).positionMs.toLong()
        return awaitMedia(session, { session.seekTo(requested) }, { event, dispatchedAt ->
            val state = event.state ?: return@awaitMedia false
            if (event.kind != PhoneMediaEventKind.PLAYBACK || state.positionMs < 0) return@awaitMedia false
            val elapsed = (event.atMs - dispatchedAt).coerceAtLeast(0)
            val expected = requested.toDouble() + elapsed * state.speed.toDouble()
            kotlin.math.abs(state.positionMs.toDouble() - expected) <= 1_000.0
        })
    }

    private suspend fun awaitMedia(
        session: PhoneMediaSession,
        dispatch: () -> Unit,
        matches: (PhoneMediaEvent, Long) -> Boolean,
    ): ToolResult {
        val matched = CompletableDeferred<PhoneMediaEvent>()
        val dispatched = java.util.concurrent.atomic.AtomicBoolean(false)
        val dispatchedAt = clock()
        val registration = session.register { event ->
            if (dispatched.get() && sameMediaToken(event.token, session.token) && matches(event, dispatchedAt)) {
                matched.complete(event)
            }
        }
        try {
            currentCoroutineContext().ensureActive()
            dispatched.set(true)
            try {
                dispatch()
            } catch (_: Exception) {
                return ToolResult.Failed(ToolResult.Stage.DISPATCH)
            }
            val event = withTimeoutOrNull(callbackTimeoutMs) { matched.await() }
                ?: return unverified(ToolResult.Stage.VERIFY)
            val stillBound = resolveMediaSession(session) != null
            return if (sameMediaToken(event.token, session.token) && stillBound) {
                ToolResult.Verified(ToolResult.Evidence.CALLBACK)
            } else unverified()
        } finally {
            try {
                registration.close()
            } catch (_: Exception) {
            }
        }
    }

    // ---- Private files --------------------------------------------------

    private fun prepareFileRead(command: PhoneCommand): PreparedPhoneMediaCommand {
        val name = (command.args as A.FileName).name
        if (!safeFileName(name, true)) return prepared(command, failure = ToolResult.Unavailable("Invalid private filename"))
        val target = backend.readFile(name) ?: return prepared(command, failure = unverified(ToolResult.Stage.READ))
        return prepared(command, PhoneMediaBinding.File(target, emptyList()))
    }

    private fun prepareFileWrite(command: PhoneCommand): PreparedPhoneMediaCommand {
        val args = command.args
        val name = when (args) {
            is A.FileText -> args.name
            is A.FileName -> args.name
            else -> return prepared(command, failure = ToolResult.Unavailable("Invalid file arguments"))
        }
        if (!safeFileName(name, true)) return prepared(command, failure = ToolResult.Unavailable("Invalid private filename"))
        val files = immutable(backend.files())
        val target = backend.readFile(name)
        if (command.tool.id == "file.create" && target != null) {
            return prepared(command, failure = ToolResult.Ambiguous)
        }
        if (command.tool.id != "file.create" && target == null) {
            return prepared(command, failure = unverified(ToolResult.Stage.READ))
        }
        return prepared(command, PhoneMediaBinding.File(target, files))
    }

    private fun readFile(prepared: PreparedPhoneMediaCommand): ToolResult {
        val name = (prepared.command.args as A.FileName).name
        val binding = prepared.binding as? PhoneMediaBinding.File ?: return unverified(ToolResult.Stage.READ)
        val target = binding.target ?: return unverified(ToolResult.Stage.READ)
        val current = backend.readFile(name) ?: return ToolResult.Ambiguous
        if (!sameFile(current, target)) return ToolResult.Ambiguous
        val text = decodeUtf8(current.bytes) ?: return unverified(ToolResult.Stage.READ)
        return ToolResult.Answer(text, current {
            backend.readFile(name)?.let { sameFile(it, target) } == true
        })
    }

    private suspend fun createFile(prepared: PreparedPhoneMediaCommand): ToolResult {
        val args = prepared.command.args as A.FileText
        val binding = prepared.binding as? PhoneMediaBinding.File ?: return unverified()
        val before = binding.files
        if (!safeFileName(args.name, true) || backend.readFile(args.name) != null ||
            before.any { it.name == args.name } || !sameFiles(immutable(backend.files()), before)
        ) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (!backend.createFile(args.name)) return unverified()
        val created = backend.readFile(args.name) ?: return unverified()
        val bytes = args.text.toByteArray(StandardCharsets.UTF_8)
        if (!backend.writeFile(args.name, bytes)) return unverified()
        val after = backend.readFile(args.name) ?: return unverified()
        if (after.id != created.id || after.name != args.name || !after.bytes.contentEquals(bytes)) return unverified()
        val afterFiles = immutable(backend.files()).associateBy { it.id }
        val beforeFiles = before.associateBy { it.id }
        if (afterFiles.keys != beforeFiles.keys + created.id) return unverified()
        if (beforeFiles.any { (id, snapshot) -> afterFiles[id]?.let { sameFile(snapshot, it) } != true }) {
            return unverified()
        }
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private suspend fun editFile(prepared: PreparedPhoneMediaCommand): ToolResult {
        val args = prepared.command.args as A.FileText
        val binding = prepared.binding as? PhoneMediaBinding.File ?: return unverified()
        val target = binding.target ?: return unverified(ToolResult.Stage.READ)
        val current = backend.readFile(args.name)
        if (!safeFileName(args.name, true) || args.name != target.name || current == null ||
            !sameFile(current, target) || !sameFiles(immutable(backend.files()), binding.files)
        ) return ToolResult.Ambiguous
        val bytes = args.text.toByteArray(StandardCharsets.UTF_8)
        currentCoroutineContext().ensureActive()
        if (!backend.writeFile(args.name, bytes)) return unverified()
        val after = backend.readFile(args.name) ?: return unverified()
        if (after.id != target.id || after.name != target.name || !after.bytes.contentEquals(bytes)) return unverified()
        val beforeFiles = binding.files.associateBy { it.id }
        val afterFiles = immutable(backend.files()).associateBy { it.id }
        if (beforeFiles.keys != afterFiles.keys) return unverified()
        for ((id, old) in beforeFiles) {
            val new = afterFiles.getValue(id)
            if (id == target.id) {
                if (new.name != target.name || !new.bytes.contentEquals(bytes)) return unverified()
            } else if (!sameFile(old, new)) return unverified()
        }
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private suspend fun deleteFile(prepared: PreparedPhoneMediaCommand): ToolResult {
        val name = (prepared.command.args as A.FileName).name
        val binding = prepared.binding as? PhoneMediaBinding.File ?: return unverified()
        val target = binding.target ?: return unverified(ToolResult.Stage.READ)
        val current = backend.readFile(name)
        if (!safeFileName(name, true) || name != target.name || current == null ||
            !sameFile(current, target) || !sameFiles(immutable(backend.files()), binding.files)
        ) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (!backend.deleteFile(name)) return unverified()
        val afterFiles = immutable(backend.files()).associateBy { it.id }
        val beforeFiles = binding.files.associateBy { it.id }
        if (afterFiles.keys != beforeFiles.keys - target.id) return unverified()
        if (beforeFiles.any { (id, snapshot) ->
            id != target.id && afterFiles[id]?.let { sameFile(snapshot, it) } != true
        }) return unverified()
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private fun sameFile(a: PhoneFileSnapshot, b: PhoneFileSnapshot) =
        a.id == b.id && a.name == b.name && a.fileKey == b.fileKey && a.bytes.contentEquals(b.bytes)

    private fun sameFiles(a: List<PhoneFileSnapshot>, b: List<PhoneFileSnapshot>): Boolean {
        if (a.size != b.size) return false
        val right = b.associateBy { it.id }
        return right.size == b.size && a.all { snapshot ->
            right[snapshot.id]?.let { sameFile(snapshot, it) } == true
        }
    }

    // ---- Own primary-volume MediaStore images --------------------------

    private fun ownedImage(image: PhoneMediaImage) =
        image.ownerPackage == context.packageName && image.volume == MediaStore.VOLUME_EXTERNAL_PRIMARY

    private fun ownedImages(name: String? = null): List<PhoneMediaImage> =
        immutable(backend.images(name).filter(::ownedImage))

    private fun prepareImageRead(command: PhoneCommand): PreparedPhoneMediaCommand {
        val args = command.args as A.Image
        if (!safeImageName(args.name)) return prepared(command, failure = ToolResult.Unavailable("Invalid image name"))
        val matches = ownedImages(args.name)
        if (matches.isEmpty()) return prepared(command, failure = ToolResult.Unavailable("Owned image not found"))
        if (matches.size != 1) return prepared(command, failure = ToolResult.Ambiguous)
        val image = matches.single()
        if (image.pending) return prepared(command, failure = unverified(ToolResult.Stage.READ))
        return prepared(command, PhoneMediaBinding.Image(image, immutable(ownedImages()), null))
    }

    private fun prepareImageWrite(command: PhoneCommand): PreparedPhoneMediaCommand {
        val args = command.args
        val name = when (args) {
            is A.CreateImage -> args.name
            is A.Image -> args.name
            is A.RenameImage -> args.name
            else -> return prepared(command, failure = ToolResult.Unavailable("Invalid image arguments"))
        }
        if (!safeImageName(name)) return prepared(command, failure = ToolResult.Unavailable("Invalid image name"))
        val images = immutable(ownedImages())
        val matches = ownedImages(name)
        if (matches.size > 1) return prepared(command, failure = ToolResult.Ambiguous)
        val target = matches.singleOrNull()
        when (command.tool.id) {
            "mediaStore.create" -> {
                if (target != null) return prepared(command, failure = ToolResult.Ambiguous)
                val source = (args as A.CreateImage).source
                val bytes = backend.imageSource(source)?.copyOf()
                    ?: return prepared(command, failure = ToolResult.Unavailable("Image source is not available"))
                if (bytes.isEmpty()) return prepared(command, failure = ToolResult.Unavailable("Image source is empty"))
                return prepared(command, PhoneMediaBinding.Image(null, images, bytes))
            }
            "mediaStore.edit", "mediaStore.delete" -> {
                if (target == null) return prepared(command, failure = ToolResult.Unavailable("Owned image not found"))
                if (target.pending) return prepared(command, failure = unverified(ToolResult.Stage.READ))
                val bytes = if (command.tool.id == "mediaStore.edit") {
                    backend.readImage(target)?.copyOf() ?: return prepared(command, failure = unverified(ToolResult.Stage.READ))
                } else null
                return prepared(command, PhoneMediaBinding.Image(target, images, bytes))
            }
        }
        return prepared(command, failure = ToolResult.Unavailable("Unsupported image operation"))
    }

    private fun readImage(prepared: PreparedPhoneMediaCommand): ToolResult {
        val binding = prepared.binding as? PhoneMediaBinding.Image ?: return unverified(ToolResult.Stage.READ)
        val target = binding.target ?: return unverified(ToolResult.Stage.READ)
        val current = ownedImages(target.name).singleOrNull()
        if (current == null || current.id != target.id || current.uri != target.uri || current.pending ||
            imageExceptName(current) != imageExceptName(target)
        ) return ToolResult.Ambiguous
        val bytes = backend.readImage(current) ?: return unverified(ToolResult.Stage.READ)
        val text = "id=${current.id};name=${current.name};bytes=${bytes.size}"
        return ToolResult.Answer(text, current {
            val now = ownedImages(target.name).singleOrNull() ?: return@current false
            now.id == target.id && now.uri == target.uri && now.name == target.name && !now.pending &&
                backend.readImage(now)?.contentEquals(bytes) == true
        })
    }

    private suspend fun createImage(prepared: PreparedPhoneMediaCommand): ToolResult {
        val args = prepared.command.args as A.CreateImage
        val binding = prepared.binding as? PhoneMediaBinding.Image ?: return unverified()
        val source = binding.bytes?.copyOf() ?: return unverified(ToolResult.Stage.READ)
        val currentSource = backend.imageSource(args.source)?.copyOf()
        if (!safeImageName(args.name) || ownedImages(args.name).isNotEmpty() ||
            currentSource == null || !currentSource.contentEquals(source) ||
            !sameImages(ownedImages(), binding.images)
        ) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        val inserted = backend.insertImage(
            args.name, context.packageName, MediaStore.VOLUME_EXTERNAL_PRIMARY, "Pictures/Velody/", "image/jpeg",
        ) ?: return unverified()
        fun fail(): ToolResult {
            rollbackPendingImage(inserted, binding.images)
            return unverified()
        }
        try {
            if (inserted.id <= 0 || inserted.uri.isBlank() || inserted.name != args.name ||
                !ownedImage(inserted) || !inserted.pending
            ) return fail()
            currentCoroutineContext().ensureActive()
            if (!backend.writeImage(inserted.uri, source)) return fail()
            currentCoroutineContext().ensureActive()
            if (!backend.publishImage(inserted.uri)) return fail()
            val matches = ownedImages(args.name).filter { it.id == inserted.id && it.uri == inserted.uri }
            if (matches.size != 1) return fail()
            val published = matches.single()
            if (published.pending || published.name != args.name) return fail()
            val bytes = backend.readImage(published) ?: return fail()
            if (!bytes.contentEquals(source)) return fail()
            val after = immutable(ownedImages()).associateBy { it.uri }
            val before = binding.images.associateBy { it.uri }
            if (after.keys != before.keys + inserted.uri) return fail()
            if (before.any { (uri, image) -> after[uri] != image }) return fail()
            return ToolResult.Verified(ToolResult.Evidence.READBACK)
        } catch (cancel: CancellationException) {
            rollbackPendingImage(inserted, binding.images)
            throw cancel
        } catch (failure: Exception) {
            rollbackPendingImage(inserted, binding.images)
            throw failure
        }
    }

    /** Only the exact, still-pending row returned by our insert may be rolled back. */
    private fun rollbackPendingImage(inserted: PhoneMediaImage, before: List<PhoneMediaImage>) {
        if (inserted.id <= 0 || inserted.uri.isBlank() ||
            before.any { it.uri == inserted.uri || it.id == inserted.id }
        ) return
        try {
            val current = ownedImages().singleOrNull { it.uri == inserted.uri } ?: return
            if (current != inserted || !current.pending || !ownedImage(current)) return
            backend.deleteImage(current.uri)
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
        }
    }

    private suspend fun editImage(prepared: PreparedPhoneMediaCommand): ToolResult {
        val args = prepared.command.args as A.RenameImage
        val binding = prepared.binding as? PhoneMediaBinding.Image ?: return unverified()
        val target = binding.target ?: return unverified(ToolResult.Stage.READ)
        val oldBytes = binding.bytes?.copyOf() ?: return unverified(ToolResult.Stage.READ)
        val current = ownedImages(args.name).singleOrNull()
        val collision = ownedImages(args.newName).firstOrNull { it.id != target.id || it.uri != target.uri }
        val currentBytes = backend.readImage(target)
        if (!safeImageName(args.name) || !safeImageName(args.newName) || args.name != target.name ||
            args.newName == target.name || current == null || current.id != target.id || current.uri != target.uri ||
            current.pending || imageExceptName(current) != imageExceptName(target) || collision != null ||
            currentBytes == null || !currentBytes.contentEquals(oldBytes) ||
            !sameImages(ownedImages(), binding.images)
        ) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (backend.updateImage(target.uri, args.newName) != 1) return unverified()
        val matches = ownedImages(args.newName).filter { it.id == target.id && it.uri == target.uri }
        if (matches.size != 1) return unverified()
        val updated = matches.single()
        if (updated.pending || updated.name != args.newName || imageExceptName(updated) != imageExceptName(target)) {
            return unverified()
        }
        val newBytes = backend.readImage(updated) ?: return unverified()
        if (!newBytes.contentEquals(oldBytes)) return unverified()
        val before = binding.images.associateBy { it.uri }
        val after = immutable(ownedImages()).associateBy { it.uri }
        if (before.keys != after.keys) return unverified()
        for ((uri, old) in before) {
            val new = after.getValue(uri)
            if (uri == target.uri) {
                if (imageExceptName(old) != imageExceptName(new)) return unverified()
            } else if (old != new) return unverified()
        }
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private suspend fun deleteImage(prepared: PreparedPhoneMediaCommand): ToolResult {
        val binding = prepared.binding as? PhoneMediaBinding.Image ?: return unverified()
        val target = binding.target ?: return unverified(ToolResult.Stage.READ)
        val current = ownedImages(target.name).singleOrNull()
        if (current == null || current.id != target.id || current.uri != target.uri || current.pending ||
            imageExceptName(current) != imageExceptName(target) || !sameImages(ownedImages(), binding.images)
        ) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (backend.deleteImage(target.uri) != 1) return unverified()
        val before = binding.images.associateBy { it.uri }
        val after = immutable(ownedImages()).associateBy { it.uri }
        if (after.keys != before.keys - target.uri) return unverified()
        if (before.any { (uri, image) -> uri != target.uri && after[uri] != image }) return unverified()
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private fun imageExceptName(image: PhoneMediaImage) = image.copy(
        name = "",
        fields = image.fields - MediaStore.MediaColumns.DISPLAY_NAME,
    )

    private fun sameImages(a: List<PhoneMediaImage>, b: List<PhoneMediaImage>): Boolean {
        if (a.size != b.size) return false
        val right = b.associateBy { it.uri }
        return right.size == b.size && a.all { right[it.uri] == it }
    }

    // ---- Notifications, listener snapshot and channels -----------------

    private fun ownNotifications(): List<PhoneNotification> =
        immutable(backend.activeNotifications().filter { it.packageName == context.packageName })

    private fun prepareNotificationWrite(command: PhoneCommand): PreparedPhoneMediaCommand {
        val items = immutable(ownNotifications())
        if (command.tool.id == "notification.post") {
            if (Build.VERSION.SDK_INT >= 33 &&
                context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
            ) return prepared(command, failure = ToolResult.Unavailable("Notification permission is not granted"))
            if (!backend.notificationsEnabled()) return prepared(command, failure = ToolResult.Unavailable("Notifications are disabled"))
            val args = command.args as A.Post
            val channel = backend.channel(args.channel)
            if (channel == null || channel.id != args.channel || channel.importance != NotificationManager.IMPORTANCE_DEFAULT) {
                return prepared(command, failure = ToolResult.Unavailable("Practice notification channel is not available"))
            }
            val previous = items.filter { it.tag == args.channel && it.id == args.id }
            if (previous.any { it.foregroundService }) {
                return prepared(command, failure = ToolResult.Unavailable("Foreground-service notification is not cancellable here"))
            }
            return prepared(command, PhoneMediaBinding.Notifications(items, channel))
        }
        val args = command.args as A.NotificationId
        val previous = items.filter { it.tag == A.Channel.channelId && it.id == args.id }
        if (previous.isEmpty()) return prepared(command, failure = unverified(ToolResult.Stage.READ))
        if (previous.any { it.foregroundService }) {
            return prepared(command, failure = ToolResult.Unavailable("Foreground-service notification is excluded"))
        }
        return prepared(command, PhoneMediaBinding.Notifications(items, null))
    }

    private fun readNotifications(): ToolResult {
        val items = immutable(ownNotifications())
        val keys = items.map { notificationKey(it) }
        return ToolResult.Answer("notifications=${keys.joinToString(",")}", current {
            ownNotifications().map(::notificationKey) == keys
        })
    }

    private fun notificationKey(notification: PhoneNotification) =
        "${notification.packageName}/${notification.tag.orEmpty()}/${notification.id}"

    private suspend fun postNotification(prepared: PreparedPhoneMediaCommand): ToolResult {
        val args = prepared.command.args as A.Post
        val binding = prepared.binding as? PhoneMediaBinding.Notifications ?: return unverified()
        val before = binding.items
        val channel = binding.channel ?: return unverified(ToolResult.Stage.READ)
        if (Build.VERSION.SDK_INT >= 33 &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return ToolResult.Unavailable("Notification permission is not granted")
        if (!backend.notificationsEnabled() || backend.channel(args.channel) != channel) return ToolResult.Ambiguous
        if (ownNotifications() != before) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (!backend.postNotification(args.channel, args.id, args.channel, args.text)) return unverified()
        val active = ownNotifications().filter { it.tag == args.channel && it.id == args.id }
        if (active.size != 1) return unverified()
        val posted = active.single()
        if (posted.channelId != args.channel || posted.importance != NotificationManager.IMPORTANCE_DEFAULT ||
            posted.text != args.text || posted.foregroundService || posted.redacted
        ) return unverified()
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private suspend fun cancelNotification(prepared: PreparedPhoneMediaCommand): ToolResult {
        val args = prepared.command.args as A.NotificationId
        val binding = prepared.binding as? PhoneMediaBinding.Notifications ?: return unverified()
        val before = binding.items
        if (ownNotifications() != before) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (!backend.cancelNotification(A.Channel.channelId, args.id)) return unverified()
        val after = ownNotifications()
        if (after.any { it.tag == A.Channel.channelId && it.id == args.id }) return unverified()
        if (after != before.filterNot { it.tag == A.Channel.channelId && it.id == args.id }) return unverified()
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private fun prepareListenerRead(command: PhoneCommand): PreparedPhoneMediaCommand {
        if (backend.listenerNotifications() == null || backend.currentUserId() == null) {
            return prepared(command, failure = ToolResult.Unavailable("Notification listener is not connected"))
        }
        return prepared(command)
    }

    private fun readListenerNotifications(): ToolResult {
        val items = backend.listenerNotifications()
            ?: return ToolResult.Unavailable("Notification listener is not connected")
        val userId = backend.currentUserId()
            ?: return ToolResult.Unavailable("Notification listener profile is not available")
        val visible = immutable(items.filter { !it.redacted && it.userId == userId })
        val keys = visible.map(::notificationKey)
        return ToolResult.Answer("notifications=${keys.joinToString(",")}", current {
            val now = backend.listenerNotifications() ?: return@current false
            val id = backend.currentUserId() ?: return@current false
            now.filter { !it.redacted && it.userId == id }.map(::notificationKey) == keys
        })
    }

    private fun prepareChannelWrite(command: PhoneCommand): PreparedPhoneMediaCommand {
        val items = immutable(backend.channels())
        val id = when (val args = command.args) {
            is A.Channel -> args.channelId
            is A.CreateChannel -> args.channelId
            is A.RenameChannel -> args.channelId
            else -> return prepared(command, failure = ToolResult.Unavailable("Invalid channel arguments"))
        }
        if (id.isBlank()) return prepared(command, failure = ToolResult.Unavailable("Invalid channel ID"))
        val channel = backend.channel(id)
        if (command.tool.id == "channel.create") {
            if (channel != null) return prepared(command, failure = ToolResult.Ambiguous)
            val args = command.args as A.CreateChannel
            if (args.name.isBlank() || args.importance != "DEFAULT") {
                return prepared(command, failure = ToolResult.Unavailable("Invalid channel creation arguments"))
            }
            return prepared(command, PhoneMediaBinding.Channels(items, null))
        }
        if (channel == null) return prepared(command, failure = unverified(ToolResult.Stage.READ))
        if (command.tool.id == "channel.change" && (command.args as A.RenameChannel).name.isBlank()) {
            return prepared(command, failure = ToolResult.Unavailable("Invalid channel name"))
        }
        return prepared(command, PhoneMediaBinding.Channels(items, channel))
    }

    private fun readChannel(command: PhoneCommand): ToolResult {
        val id = (command.args as A.Channel).channelId
        val channel = backend.channel(id)
        if (channel == null) {
            return ToolResult.Answer("channel=$id;exists=false", current { backend.channel(id) == null })
        }
        return ToolResult.Answer(
            "channel=${channel.id};exists=true;name=${channel.name};importance=${channel.importance}",
            current { backend.channel(id) == channel },
        )
    }

    private suspend fun createChannel(prepared: PreparedPhoneMediaCommand): ToolResult {
        val args = prepared.command.args as A.CreateChannel
        val binding = prepared.binding as? PhoneMediaBinding.Channels ?: return unverified()
        if (backend.channel(args.channelId) != null || backend.channels() != binding.items) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (!backend.createChannel(args.channelId, args.name, NotificationManager.IMPORTANCE_DEFAULT)) return unverified()
        val channel = backend.channel(args.channelId) ?: return unverified()
        if (channel.id != args.channelId || channel.name != args.name ||
            channel.importance != NotificationManager.IMPORTANCE_DEFAULT
        ) return unverified()
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private suspend fun changeChannel(prepared: PreparedPhoneMediaCommand): ToolResult {
        val args = prepared.command.args as A.RenameChannel
        val binding = prepared.binding as? PhoneMediaBinding.Channels ?: return unverified()
        val before = binding.channel ?: return unverified(ToolResult.Stage.READ)
        if (backend.channel(args.channelId) != before || backend.channels() != binding.items ||
            args.name == before.name
        ) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (!backend.renameChannel(args.channelId, args.name)) return unverified()
        val after = backend.channel(args.channelId) ?: return unverified()
        if (after.id != before.id || after.name != args.name || after.copy(name = before.name) != before) {
            return unverified()
        }
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private suspend fun deleteChannel(prepared: PreparedPhoneMediaCommand): ToolResult {
        val id = (prepared.command.args as A.Channel).channelId
        val binding = prepared.binding as? PhoneMediaBinding.Channels ?: return unverified()
        val before = binding.channel ?: return unverified(ToolResult.Stage.READ)
        if (backend.channel(id) != before || backend.channels() != binding.items) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (!backend.deleteChannel(id)) return unverified()
        val after = immutable(backend.channels())
        if (after.any { it.id == id }) return unverified()
        if (after != binding.items.filterNot { it.id == id }) return unverified()
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    // ---- Wallpaper IDs and policy --------------------------------------

    private fun prepareWallpaperWrite(command: PhoneCommand): PreparedPhoneMediaCommand {
        val args = command.args
        val which = when (args) {
            is A.Wallpaper -> if (args.which == A.Wallpaper.which) {
                WallpaperManager.FLAG_SYSTEM
            } else return prepared(command, failure = ToolResult.Unavailable("Only SYSTEM wallpaper is supported"))
            is A.WallpaperImage -> if (args.which == A.Wallpaper.which) {
                WallpaperManager.FLAG_SYSTEM
            } else return prepared(command, failure = ToolResult.Unavailable("Only SYSTEM wallpaper is supported"))
            else -> return prepared(command, failure = ToolResult.Unavailable("Only SYSTEM wallpaper is supported"))
        }
        if (context.checkSelfPermission(Manifest.permission.SET_WALLPAPER) != PackageManager.PERMISSION_GRANTED) {
            return prepared(command, failure = ToolResult.Unavailable("SET_WALLPAPER permission is not granted"))
        }
        val supported = backend.wallpaperSupported()
        val allowed = backend.wallpaperAllowed()
        if (!supported || !allowed) return prepared(command, failure = ToolResult.Unavailable("Wallpaper policy does not allow this operation"))
        val id = backend.wallpaperId(which)
        val bytes = if (command.tool.id == "wallpaper.set") {
            val image = (command.args as A.WallpaperImage).image
            if (image.isBlank()) return prepared(command, failure = ToolResult.Unavailable("Wallpaper image is missing"))
            backend.imageSource(image)?.copyOf()
                ?: return prepared(command, failure = ToolResult.Unavailable("Wallpaper image is not available"))
        } else null
        return prepared(command, PhoneMediaBinding.Wallpaper(id, supported, allowed, bytes))
    }

    private fun prepareWallpaperGet(command: PhoneCommand): PreparedPhoneMediaCommand {
        backend.wallpaperId(WallpaperManager.FLAG_SYSTEM)
        return prepared(command)
    }

    private fun readWallpaper(): ToolResult {
        val id = backend.wallpaperId(WallpaperManager.FLAG_SYSTEM)
        return ToolResult.Answer("wallpaper=$id", current {
            backend.wallpaperId(WallpaperManager.FLAG_SYSTEM) == id
        })
    }

    private suspend fun setWallpaper(prepared: PreparedPhoneMediaCommand): ToolResult {
        val binding = prepared.binding as? PhoneMediaBinding.Wallpaper ?: return unverified()
        val args = prepared.command.args as A.WallpaperImage
        val source = binding.bytes?.copyOf() ?: return unverified(ToolResult.Stage.READ)
        val currentSource = backend.imageSource(args.image)?.copyOf()
        if (source.isEmpty() || currentSource == null || !currentSource.contentEquals(source)) {
            return ToolResult.Ambiguous
        }
        if (context.checkSelfPermission(Manifest.permission.SET_WALLPAPER) != PackageManager.PERMISSION_GRANTED) {
            return ToolResult.Unavailable("SET_WALLPAPER permission is not granted")
        }
        if (!backend.wallpaperSupported() || !backend.wallpaperAllowed() ||
            backend.wallpaperId(WallpaperManager.FLAG_SYSTEM) != binding.id
        ) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        val returned = backend.setWallpaper(source, WallpaperManager.FLAG_SYSTEM)
        if (returned == 0) return unverified()
        val current = backend.wallpaperId(WallpaperManager.FLAG_SYSTEM)
        if (current != returned || !backend.wallpaperSupported() || !backend.wallpaperAllowed()) {
            return unverified()
        }
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }

    private suspend fun clearWallpaper(prepared: PreparedPhoneMediaCommand): ToolResult {
        val binding = prepared.binding as? PhoneMediaBinding.Wallpaper ?: return unverified()
        if (context.checkSelfPermission(Manifest.permission.SET_WALLPAPER) != PackageManager.PERMISSION_GRANTED) {
            return ToolResult.Unavailable("SET_WALLPAPER permission is not granted")
        }
        if (!backend.wallpaperSupported() || !backend.wallpaperAllowed() ||
            backend.wallpaperId(WallpaperManager.FLAG_SYSTEM) != binding.id
        ) return ToolResult.Ambiguous
        currentCoroutineContext().ensureActive()
        if (!backend.clearWallpaper(WallpaperManager.FLAG_SYSTEM)) return unverified()
        val current = backend.wallpaperId(WallpaperManager.FLAG_SYSTEM)
        if (current == 0 || current == binding.id || !backend.wallpaperSupported() || !backend.wallpaperAllowed()) {
            return unverified()
        }
        return ToolResult.Verified(ToolResult.Evidence.READBACK)
    }
}

private fun freezeMediaBinding(binding: PhoneMediaBinding): PhoneMediaBinding = when (binding) {
    is PhoneMediaBinding.Media -> binding.copy(state = binding.state?.copy())
    is PhoneMediaBinding.File -> binding.copy(
        target = binding.target?.let { PhoneFileSnapshot(it.id, it.name, it.bytes.copyOf(), it.fileKey) },
        files = binding.files.map { PhoneFileSnapshot(it.id, it.name, it.bytes.copyOf(), it.fileKey) },
    )
    is PhoneMediaBinding.Image -> binding.copy(
        target = binding.target?.let { it.copy(fields = it.fields.toMap()) },
        images = binding.images.map { it.copy(fields = it.fields.toMap()) },
        bytes = binding.bytes?.copyOf(),
    )
    is PhoneMediaBinding.Notifications -> binding.copy(
        items = binding.items.map { it.copy() },
        channel = binding.channel?.let { it.copy(settings = it.settings.toMap()) },
    )
    is PhoneMediaBinding.Channels -> binding.copy(
        items = binding.items.map { it.copy(settings = it.settings.toMap()) },
        channel = binding.channel?.let { it.copy(settings = it.settings.toMap()) },
    )
    is PhoneMediaBinding.Wallpaper -> binding.copy(bytes = binding.bytes?.copyOf())
}

private fun safeFileName(name: String, requireTxt: Boolean): Boolean =
    name.isNotEmpty() && name.length <= 255 && name != "." && name != ".." &&
        !name.contains("..") && !name.contains('/') && !name.contains('\\') &&
        name.none { it.isISOControl() } && (!requireTxt || name.endsWith(".txt") && name.length > 4)

private fun safeImageName(name: String): Boolean =
    name.isNotEmpty() && name.length <= 255 && name != "." && name != ".." &&
        !name.contains("..") && !name.contains('/') && !name.contains('\\') &&
        name.none { it.isISOControl() } && name.endsWith(".jpg") && name.length > 4

private fun safeSourceName(name: String): Boolean =
    name.isNotEmpty() && name.length <= 255 && name != "." && name != ".." &&
        !name.contains("..") && !name.contains('/') && !name.contains('\\') && name.none { it.isISOControl() }

private const val PRACTICE_IMAGE_SOURCE = "앱 예시 이미지"
private const val MAX_PHONE_FILE_BYTES = 4 * 1024 * 1024
private const val MAX_PHONE_IMAGE_BYTES = 8 * 1024 * 1024
private const val MAX_PHONE_IMAGE_SIDE = 2048
private const val MAX_PHONE_IMAGE_PIXELS = 4 * 1024 * 1024

/** MediaSession.Token implementations may be distinct objects for the same underlying session. */
private fun sameMediaToken(first: Any, second: Any): Boolean = first == second

/** Read at most limit + 1 bytes, so an untrusted stream cannot drive an unbounded allocation. */
private fun readBounded(input: InputStream, limit: Int): ByteArray? {
    if (limit <= 0) return null
    val output = ByteArrayOutputStream(minOf(limit, 8192))
    val buffer = ByteArray(minOf(limit, 8192))
    var total = 0
    while (true) {
        val count = input.read(buffer, 0, minOf(buffer.size, limit - total + 1))
        if (count < 0) break
        if (count == 0) {
            val next = input.read()
            if (next < 0) break
            total += 1
            if (total > limit) return null
            output.write(next)
            continue
        }
        total += count
        if (total > limit) return null
        output.write(buffer, 0, count)
    }
    return output.toByteArray()
}

/** The fixed practice source is drawn locally; it never selects a user photo or an asset. */
private fun createPracticeImageJpeg(): ByteArray? {
    val bitmap = try {
        Bitmap.createBitmap(128, 128, Bitmap.Config.ARGB_8888)
    } catch (_: Exception) {
        return null
    }
    return try {
        val canvas = Canvas(bitmap)
        canvas.drawColor(Color.rgb(238, 242, 255))
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.rgb(37, 99, 235)
            style = Paint.Style.FILL
        }
        canvas.drawCircle(64f, 64f, 42f, paint)
        paint.color = Color.WHITE
        paint.textAlign = Paint.Align.CENTER
        paint.textSize = 22f
        canvas.drawText("Velody", 64f, 71f, paint)
        val output = ByteArrayOutputStream()
        if (!bitmap.compress(Bitmap.CompressFormat.JPEG, 90, output)) return null
        output.toByteArray().takeIf { it.isNotEmpty() && it.size <= MAX_PHONE_IMAGE_BYTES }
    } catch (_: Exception) {
        null
    } finally {
        bitmap.recycle()
    }
}

/** Decode only after bounding both the encoded bytes and the sampled pixel allocation. */
private fun decodeBoundedBitmap(bytes: ByteArray): Bitmap? {
    if (bytes.isEmpty() || bytes.size > MAX_PHONE_IMAGE_BYTES) return null
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return null
    var sampleSize = 1
    while (sampleSize < 1024) {
        val width = (bounds.outWidth.toLong() + sampleSize - 1) / sampleSize
        val height = (bounds.outHeight.toLong() + sampleSize - 1) / sampleSize
        if (width <= MAX_PHONE_IMAGE_SIDE && height <= MAX_PHONE_IMAGE_SIDE &&
            width * height <= MAX_PHONE_IMAGE_PIXELS
        ) break
        sampleSize *= 2
    }
    val width = (bounds.outWidth.toLong() + sampleSize - 1) / sampleSize
    val height = (bounds.outHeight.toLong() + sampleSize - 1) / sampleSize
    if (width <= 0 || height <= 0 || width > MAX_PHONE_IMAGE_SIDE || height > MAX_PHONE_IMAGE_SIDE ||
        width * height > MAX_PHONE_IMAGE_PIXELS
    ) return null
    val options = BitmapFactory.Options().apply { inSampleSize = sampleSize }
    val decoded = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options) ?: return null
    if (decoded.width > MAX_PHONE_IMAGE_SIDE || decoded.height > MAX_PHONE_IMAGE_SIDE ||
        decoded.width.toLong() * decoded.height > MAX_PHONE_IMAGE_PIXELS
    ) {
        decoded.recycle()
        return null
    }
    return decoded
}

private fun decodeUtf8(bytes: ByteArray): String? = try {
    StandardCharsets.UTF_8.newDecoder()
        .onMalformedInput(CodingErrorAction.REPORT)
        .onUnmappableCharacter(CodingErrorAction.REPORT)
        .decode(ByteBuffer.wrap(bytes))
        .toString()
} catch (_: Exception) {
    null
}

/** Android implementation. Tests inject PhoneMediaBackend and never reach these methods. */
internal class AndroidPhoneMediaBackend(
    private val context: Context,
    private val listener: NotificationListenerService? = null,
    private val listenerComponent: ComponentName? = null,
) : PhoneMediaBackend {
    private val notificationManager: NotificationManager
        get() = requireNotNull(context.getSystemService(NotificationManager::class.java))
    private val wallpaperManager: WallpaperManager
        get() = requireNotNull(WallpaperManager.getInstance(context))
    private val practiceImageBytes: ByteArray? by lazy { createPracticeImageJpeg() }

    override fun mediaSessions(): List<PhoneMediaSession>? {
        val component = listenerComponent ?: listener?.let { ComponentName(context, it.javaClass) } ?: return null
        return try {
            context.getSystemService(MediaSessionManager::class.java)
                ?.getActiveSessions(component)
                ?.map { AndroidMediaSession(it) }
                .orEmpty()
        } catch (_: Exception) {
            null
        }
    }

    override fun files(): List<PhoneFileSnapshot> {
        var remaining = MAX_PHONE_FILE_BYTES
        return context.fileList().filter { safeFileName(it, true) }.map { name ->
            val snapshot = checkNotNull(readFile(name))
            remaining -= snapshot.bytes.size
            check(remaining >= 0) { "Private file snapshot exceeds its limit" }
            snapshot
        }
    }

    override fun readFile(name: String): PhoneFileSnapshot? {
        if (!safeFileName(name, false)) return null
        return try {
            val file = context.getFileStreamPath(name).canonicalFile
            if (file.parentFile != context.filesDir.canonicalFile || !file.isFile ||
                file.length() > MAX_PHONE_FILE_BYTES
            ) return null
            val fileKey = try {
                Files.readAttributes(file.toPath(), BasicFileAttributes::class.java).fileKey()?.toString()
            } catch (_: Exception) {
                null
            }
            context.openFileInput(name).use { input ->
                val bytes = readBounded(input, MAX_PHONE_FILE_BYTES) ?: return null
                PhoneFileSnapshot(file.path, name, bytes, fileKey)
            }
        } catch (_: Exception) {
            null
        }
    }

    override fun createFile(name: String): Boolean {
        if (!safeFileName(name, false)) return false
        return try {
            val file = context.getFileStreamPath(name).canonicalFile
            file.parentFile == context.filesDir.canonicalFile && file.createNewFile()
        } catch (_: Exception) {
            false
        }
    }

    override fun writeFile(name: String, bytes: ByteArray): Boolean {
        if (!safeFileName(name, false)) return false
        return try {
            val directory = context.filesDir.canonicalFile
            val file = context.getFileStreamPath(name).canonicalFile
            if (file.parentFile != directory || !file.isFile) return false
            val temporary = File.createTempFile(".velody-", ".tmp", directory)
            try {
                temporary.outputStream().use { output ->
                    output.write(bytes)
                    output.flush()
                }
                Files.move(
                    temporary.toPath(), file.toPath(),
                    StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING,
                )
                true
            } finally {
                try {
                    temporary.delete()
                } catch (_: Exception) {
                }
            }
        } catch (_: Exception) {
            false
        }
    }

    override fun deleteFile(name: String): Boolean {
        if (!safeFileName(name, false)) return false
        return try {
            val file = context.getFileStreamPath(name).canonicalFile
            file.parentFile == context.filesDir.canonicalFile && context.deleteFile(name)
        } catch (_: Exception) {
            false
        }
    }

    private fun imageCollectionUri(): Uri = MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)

    private fun imageProjection(): Array<String> = arrayOf(
        BaseColumns._ID,
        MediaStore.MediaColumns.DISPLAY_NAME,
        MediaStore.MediaColumns.IS_PENDING,
        MediaStore.MediaColumns.OWNER_PACKAGE_NAME,
        MediaStore.MediaColumns.VOLUME_NAME,
        MediaStore.MediaColumns.RELATIVE_PATH,
        MediaStore.MediaColumns.MIME_TYPE,
    )

    private fun queryImages(selection: String, args: Array<String>): List<PhoneMediaImage> {
        val cursor = context.contentResolver.query(
            imageCollectionUri(), imageProjection(), selection, args, null,
        ) ?: error("MediaStore query failed")
        return cursor.use { readImages(it) }
    }

    private fun readImages(cursor: Cursor): List<PhoneMediaImage> {
        val result = mutableListOf<PhoneMediaImage>()
        while (cursor.moveToNext()) {
            check(result.size < 4096) { "Too many images to bind safely" }
            val id = cursor.getLong(cursor.getColumnIndexOrThrow(BaseColumns._ID))
            val name = cursor.getString(cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.DISPLAY_NAME))
            val pending = cursor.getInt(cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.IS_PENDING)) != 0
            val owner = cursor.getString(cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.OWNER_PACKAGE_NAME))
            val volume = cursor.getString(cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.VOLUME_NAME))
            val relativePath = cursor.getString(cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.RELATIVE_PATH))
            val mime = cursor.getString(cursor.getColumnIndexOrThrow(MediaStore.MediaColumns.MIME_TYPE))
            val uri = ContentUris.withAppendedId(imageCollectionUri(), id).toString()
            result += PhoneMediaImage(
                id, uri, name, pending, owner, volume,
                mapOf(
                    MediaStore.MediaColumns.IS_PENDING to pending.toString(),
                    MediaStore.MediaColumns.OWNER_PACKAGE_NAME to owner,
                    MediaStore.MediaColumns.VOLUME_NAME to volume,
                    MediaStore.MediaColumns.RELATIVE_PATH to relativePath,
                    MediaStore.MediaColumns.MIME_TYPE to mime,
                ),
            )
        }
        return result
    }

    override fun images(name: String?): List<PhoneMediaImage> {
        val selection = StringBuilder(
            "${MediaStore.MediaColumns.OWNER_PACKAGE_NAME} = ? AND " +
                "${MediaStore.MediaColumns.VOLUME_NAME} = ? AND ${MediaStore.MediaColumns.IS_TRASHED} = 0",
        )
        val args = mutableListOf(context.packageName, MediaStore.VOLUME_EXTERNAL_PRIMARY)
        if (name != null) {
            selection.append(" AND ${MediaStore.MediaColumns.DISPLAY_NAME} = ?")
            args += name
        }
        return queryImages(selection.toString(), args.toTypedArray())
    }

    private fun imageByUri(uri: String): PhoneMediaImage? {
        val parsed = Uri.parse(uri)
        val base = imageCollectionUri()
        if (parsed.scheme != base.scheme || parsed.authority != base.authority ||
            parsed.path?.startsWith("${base.path}/") != true
        ) return null
        val id = ContentUris.parseId(parsed)
        return queryImages(
            "${BaseColumns._ID} = ? AND ${MediaStore.MediaColumns.OWNER_PACKAGE_NAME} = ? AND " +
                "${MediaStore.MediaColumns.VOLUME_NAME} = ? AND ${MediaStore.MediaColumns.IS_TRASHED} = 0",
            arrayOf(id.toString(), context.packageName, MediaStore.VOLUME_EXTERNAL_PRIMARY),
        ).singleOrNull { it.uri == uri }
    }

    override fun imageSource(source: String): ByteArray? {
        if (!safeSourceName(source)) return null
        if (source == PRACTICE_IMAGE_SOURCE) return practiceImageBytes?.copyOf()
        if (context.fileList().contains(source)) return readFile(source)?.bytes
        try {
            context.assets.open(source).use { return readBounded(it, MAX_PHONE_IMAGE_BYTES) }
        } catch (_: Exception) {
        }
        return images(source).singleOrNull { !it.pending }?.let { readImage(it) }
    }

    override fun insertImage(
        name: String,
        ownerPackage: String,
        volume: String,
        relativePath: String,
        mimeType: String,
    ): PhoneMediaImage? {
        if (ownerPackage != context.packageName || volume != MediaStore.VOLUME_EXTERNAL_PRIMARY) return null
        val values = ContentValues().apply {
            put(MediaStore.MediaColumns.DISPLAY_NAME, name)
            put(MediaStore.MediaColumns.MIME_TYPE, mimeType)
            put(MediaStore.MediaColumns.IS_PENDING, 1)
            put(MediaStore.MediaColumns.OWNER_PACKAGE_NAME, ownerPackage)
            put(MediaStore.MediaColumns.RELATIVE_PATH, relativePath)
        }
        val uri = context.contentResolver.insert(imageCollectionUri(), values) ?: return null
        return imageByUri(uri.toString())
    }

    override fun writeImage(uri: String, bytes: ByteArray): Boolean {
        val image = imageByUri(uri) ?: return false
        if (!image.pending || bytes.size > MAX_PHONE_IMAGE_BYTES) return false
        return try {
            context.contentResolver.openOutputStream(Uri.parse(uri), "w")?.use {
                it.write(bytes)
                it.flush()
            } ?: return false
            true
        } catch (_: Exception) {
            false
        }
    }

    override fun publishImage(uri: String): Boolean {
        if (imageByUri(uri)?.pending != true) return false
        val values = ContentValues().apply { put(MediaStore.MediaColumns.IS_PENDING, 0) }
        return try {
            context.contentResolver.update(Uri.parse(uri), values, null, null) == 1
        } catch (_: Exception) {
            false
        }
    }

    override fun updateImage(uri: String, newName: String): Int {
        if (imageByUri(uri) == null || !safeImageName(newName)) return 0
        val values = ContentValues().apply { put(MediaStore.MediaColumns.DISPLAY_NAME, newName) }
        return try {
            context.contentResolver.update(Uri.parse(uri), values, null, null)
        } catch (_: Exception) {
            0
        }
    }

    override fun deleteImage(uri: String): Int {
        if (imageByUri(uri) == null) return 0
        return try {
            context.contentResolver.delete(Uri.parse(uri), null, null)
        } catch (_: Exception) {
            0
        }
    }

    override fun readImage(image: PhoneMediaImage): ByteArray? {
        if (imageByUri(image.uri)?.id != image.id) return null
        return try {
            context.contentResolver.openInputStream(Uri.parse(image.uri))?.use { readBounded(it, MAX_PHONE_IMAGE_BYTES) }
        } catch (_: Exception) {
            null
        }
    }

    private fun notificationSnapshot(notification: StatusBarNotification): PhoneNotification {
        val value = notification.notification
        val channelId = value.channelId
        val channel = notificationManager.getNotificationChannel(channelId)
        return PhoneNotification(
            notification.key,
            notification.packageName,
            notification.tag,
            notification.id,
            channelId,
            channel?.importance ?: NotificationManager.IMPORTANCE_UNSPECIFIED,
            value.extras?.getCharSequence(Notification.EXTRA_TEXT)?.toString(),
            value.flags and Notification.FLAG_FOREGROUND_SERVICE != 0,
            value.visibility == Notification.VISIBILITY_SECRET,
            notification.userId,
        )
    }

    override fun activeNotifications(): List<PhoneNotification> =
        notificationManager.activeNotifications.map(::notificationSnapshot)

    override fun listenerNotifications(): List<PhoneNotification>? = try {
        listener?.activeNotifications?.map(::notificationSnapshot)
    } catch (_: Exception) {
        null
    }

    override fun currentUserId(): Int? = try {
        Process.myUserHandle().hashCode()
    } catch (_: Exception) {
        null
    }

    override fun notificationsEnabled(): Boolean = notificationManager.areNotificationsEnabled()

    override fun postNotification(tag: String, id: Int, channelId: String, text: String): Boolean {
        return try {
            val notification = Notification.Builder(context, channelId)
                .setContentTitle("Velody")
                .setContentText(text)
                .setSmallIcon(android.R.drawable.ic_dialog_info)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setOnlyAlertOnce(true)
                .build()
            notificationManager.notify(tag, id, notification)
            true
        } catch (_: Exception) {
            false
        }
    }

    override fun cancelNotification(tag: String, id: Int): Boolean = try {
        notificationManager.cancel(tag, id)
        true
    } catch (_: Exception) {
        false
    }

    private fun channelSnapshot(channel: NotificationChannel): PhoneChannel = PhoneChannel(
        channel.id,
        channel.name?.toString().orEmpty(),
        channel.importance,
        channel.hasUserSetImportance(),
        channel.sound?.toString(),
        channel.hasUserSetSound(),
        mapOf(
            "importance" to channel.importance.toString(),
            "userSetImportance" to channel.hasUserSetImportance().toString(),
            "sound" to channel.sound?.toString(),
            "userSetSound" to channel.hasUserSetSound().toString(),
            "vibrationPattern" to channel.vibrationPattern?.joinToString(","),
            "showLights" to channel.shouldShowLights().toString(),
            "showBadge" to channel.canShowBadge().toString(),
        ),
    )

    override fun channel(id: String): PhoneChannel? =
        notificationManager.getNotificationChannel(id)?.let(::channelSnapshot)

    override fun channels(): List<PhoneChannel> = notificationManager.notificationChannels.map(::channelSnapshot)

    override fun createChannel(id: String, name: String, importance: Int): Boolean = try {
        notificationManager.createNotificationChannel(NotificationChannel(id, name, importance))
        true
    } catch (_: Exception) {
        false
    }

    override fun renameChannel(id: String, name: String): Boolean = try {
        val channel = notificationManager.getNotificationChannel(id) ?: return false
        channel.setName(name)
        notificationManager.createNotificationChannel(channel)
        true
    } catch (_: Exception) {
        false
    }

    override fun deleteChannel(id: String): Boolean = try {
        notificationManager.deleteNotificationChannel(id)
        true
    } catch (_: Exception) {
        false
    }

    override fun wallpaperSupported(): Boolean = try {
        wallpaperManager.isWallpaperSupported()
    } catch (_: Exception) {
        false
    }

    override fun wallpaperAllowed(): Boolean = try {
        wallpaperManager.isSetWallpaperAllowed()
    } catch (_: Exception) {
        false
    }

    override fun wallpaperId(which: Int): Int = wallpaperManager.getWallpaperId(which)

    @androidx.annotation.RequiresPermission(value = Manifest.permission.SET_WALLPAPER, conditional = true)
    override fun setWallpaper(bytes: ByteArray, which: Int): Int {
        if (which != WallpaperManager.FLAG_SYSTEM) return 0
        if (context.checkSelfPermission(Manifest.permission.SET_WALLPAPER) != PackageManager.PERMISSION_GRANTED) return 0
        val bitmap = decodeBoundedBitmap(bytes) ?: return 0
        return try {
            wallpaperManager.setBitmap(bitmap, null, true, which)
        } catch (_: Exception) {
            0
        }
    }

    @androidx.annotation.RequiresPermission(value = Manifest.permission.SET_WALLPAPER, conditional = true)
    override fun clearWallpaper(which: Int): Boolean {
        if (which != WallpaperManager.FLAG_SYSTEM) return false
        if (context.checkSelfPermission(Manifest.permission.SET_WALLPAPER) != PackageManager.PERMISSION_GRANTED) return false
        return try {
            wallpaperManager.clear(which)
            true
        } catch (_: Exception) {
            false
        }
    }
}

private class AndroidMediaSession(private val controller: MediaController) : PhoneMediaSession {
    override val token: Any = controller.sessionToken
    override val label: String = "${controller.packageName}/${controller.tag}"

    override fun state(): PhoneMediaState? {
        val state = controller.playbackState ?: return null
        return PhoneMediaState(
            state.state,
            state.actions,
            state.position,
            state.lastPositionUpdateTime,
            state.playbackSpeed,
            state.activeQueueItemId,
        )
    }

    override fun metadataId(): String? = controller.metadata?.getString(MediaMetadata.METADATA_KEY_MEDIA_ID)

    override fun register(callback: (PhoneMediaEvent) -> Unit): AutoCloseable {
        val mediaCallback = object : MediaController.Callback() {
            override fun onPlaybackStateChanged(state: PlaybackState?) {
                callback(PhoneMediaEvent(token, PhoneMediaEventKind.PLAYBACK, SystemClock.elapsedRealtime(), state = state?.let {
                    PhoneMediaState(it.state, it.actions, it.position, it.lastPositionUpdateTime, it.playbackSpeed, it.activeQueueItemId)
                }))
            }

            override fun onMetadataChanged(metadata: MediaMetadata?) {
                callback(PhoneMediaEvent(
                    token, PhoneMediaEventKind.METADATA, SystemClock.elapsedRealtime(),
                    metadataId = metadata?.getString(MediaMetadata.METADATA_KEY_MEDIA_ID),
                ))
            }

            override fun onQueueChanged(queue: MutableList<MediaSession.QueueItem>?) {
                callback(PhoneMediaEvent(
                    token, PhoneMediaEventKind.QUEUE, SystemClock.elapsedRealtime(),
                    queueItemId = controller.playbackState?.activeQueueItemId,
                ))
            }
        }
        controller.registerCallback(mediaCallback, Handler(Looper.getMainLooper()))
        return AutoCloseable { controller.unregisterCallback(mediaCallback) }
    }

    override fun play() = controller.transportControls.play()
    override fun pause() = controller.transportControls.pause()
    override fun skipToNext() = controller.transportControls.skipToNext()
    override fun seekTo(positionMs: Long) = controller.transportControls.seekTo(positionMs)
}
