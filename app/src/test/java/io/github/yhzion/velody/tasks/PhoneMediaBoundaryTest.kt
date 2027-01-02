package io.github.yhzion.velody.tasks

import android.content.ContextWrapper
import android.content.pm.PackageManager
import android.graphics.BitmapFactory
import android.media.session.PlaybackState
import io.github.yhzion.velody.tasks.PhoneArgs as A
import java.time.ZonedDateTime
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [30])
class PhoneMediaBoundaryTest {
    private val owner = "io.github.yhzion.velody.test"
    private val now = ZonedDateTime.parse("2027-01-01T08:00:00Z")

    private fun phone() = object : ContextWrapper(RuntimeEnvironment.getApplication()) {
        override fun getPackageName(): String = owner
        override fun checkSelfPermission(permission: String): Int = PackageManager.PERMISSION_GRANTED
    }

    private fun executor(backend: PhoneMediaBackend) = PhoneMediaExecutors(phone(), backend, 20) { 0 }
    private fun parse(text: String) = requireNotNull(PhoneCommandParser.parse(text, now)) { text }

    @Test
    fun equalButDistinctTokensUseTheLiveSameTarget() = runTest {
        val backend = BoundaryBackend(owner)
        val original = BoundaryMediaSession(ValueToken("same"), ValueToken("same"))
        backend.sessionList = listOf(original)
        val executor = executor(backend)
        val prepared = executor.prepare(parse("선택한 미디어 세션 재생해 줘"))!!
        val live = BoundaryMediaSession(ValueToken("same"), ValueToken("same"))
        backend.sessionList = listOf(live)

        val result = executor.dispatch(prepared)

        assertTrue(result is ToolResult.Verified)
        assertEquals(0, original.playCalls)
        assertEquals(1, live.playCalls)
    }

    @Test
    fun foreignTokenCannotTakeOverPreparedTarget() = runTest {
        val backend = BoundaryBackend(owner)
        val original = BoundaryMediaSession(ValueToken("original"))
        backend.sessionList = listOf(original)
        val executor = executor(backend)
        val prepared = executor.prepare(parse("선택한 미디어 세션 재생해 줘"))!!
        val foreign = BoundaryMediaSession(ValueToken("foreign"))
        backend.sessionList = listOf(foreign)

        assertSame(ToolResult.Ambiguous, executor.dispatch(prepared))
        assertEquals(0, original.playCalls)
        assertEquals(0, foreign.playCalls)
    }

    @Test
    fun foreignCallbackTokenIsNotEvidence() = runTest {
        val backend = BoundaryBackend(owner)
        val session = BoundaryMediaSession(ValueToken("same"), ValueToken("foreign"))
        backend.sessionList = listOf(session)

        val result = executor(backend).execute(parse("선택한 미디어 세션 재생해 줘"))

        assertTrue(result is ToolResult.Unverified)
        assertEquals(1, session.playCalls)
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun cleanInstallPracticeSourceIsGeneratedJpeg() {
        val backend = AndroidPhoneMediaBackend(phone())
        val bytes = requireNotNull(backend.imageSource(A.CreateImage("예시.jpg").source))
        assertTrue(bytes.size > 2)
        assertEquals(255, bytes[0].toInt() and 0xff)
        assertEquals(216, bytes[1].toInt() and 0xff)
        val decoded = requireNotNull(BitmapFactory.decodeByteArray(bytes, 0, bytes.size))
        assertTrue(decoded.width > 0 && decoded.height > 0)
        decoded.recycle()
    }

    @Test
    fun failedImageWriteRollsBackOnlyTheNewPendingRow() = runTest {
        val backend = BoundaryBackend(owner).apply {
            sources["앱 예시 이미지"] = byteArrayOf(1, 2, 3)
            writeResult = false
        }

        val result = executor(backend).execute(parse("이 앱이 만든 사진 예시.jpg 생성해 줘"))

        assertTrue(result is ToolResult.Unverified)
        assertTrue(backend.imageRows.isEmpty())
        assertEquals(1, backend.deleteCalls)
    }

    @Test
    fun failedPublishRollsBackOnlyWhileTheInsertIsStillPending() = runTest {
        val pendingBackend = BoundaryBackend(owner).apply {
            sources["앱 예시 이미지"] = byteArrayOf(1, 2, 3)
            publishResult = false
        }
        val pendingResult = executor(pendingBackend).execute(parse("이 앱이 만든 사진 예시.jpg 생성해 줘"))
        assertTrue(pendingResult is ToolResult.Unverified)
        assertTrue(pendingBackend.imageRows.isEmpty())
        assertEquals(1, pendingBackend.deleteCalls)

        val publishedBackend = BoundaryBackend(owner).apply {
            sources["앱 예시 이미지"] = byteArrayOf(1, 2, 3)
            publishAsPublished = true
        }
        val publishedResult = executor(publishedBackend).execute(parse("이 앱이 만든 사진 예시.jpg 생성해 줘"))
        assertTrue(publishedResult is ToolResult.Unverified)
        assertEquals(1, publishedBackend.imageRows.size)
        assertFalse(publishedBackend.imageRows.values.single().pending)
        assertEquals(0, publishedBackend.deleteCalls)
    }

    @Test
    fun rollbackDoesNotDeleteAReplacedForeignRow() = runTest {
        val backend = BoundaryBackend(owner).apply {
            sources["앱 예시 이미지"] = byteArrayOf(1, 2, 3)
            replaceWithForeign = true
        }

        val result = executor(backend).execute(parse("이 앱이 만든 사진 예시.jpg 생성해 줘"))

        assertTrue(result is ToolResult.Unverified)
        assertEquals(1, backend.imageRows.size)
        assertEquals("other", backend.imageRows.values.single().ownerPackage)
        assertEquals(0, backend.deleteCalls)
    }

    private data class ValueToken(val value: String)

    private class BoundaryMediaSession(
        override val token: Any,
        callbackToken: Any? = null,
    ) : PhoneMediaSession {
        private val eventToken = callbackToken ?: token
        private val callbacks = mutableListOf<(PhoneMediaEvent) -> Unit>()
        var playCalls = 0
        private var currentState = PhoneMediaState(
            PlaybackState.STATE_PAUSED,
            PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or
                PlaybackState.ACTION_SKIP_TO_NEXT or PlaybackState.ACTION_SEEK_TO,
            0, 0, 1f, 17,
        )
        private var currentMetadata: String? = "old"

        override val label: String = "session"
        override fun state(): PhoneMediaState = currentState
        override fun metadataId(): String? = currentMetadata

        override fun register(callback: (PhoneMediaEvent) -> Unit): AutoCloseable {
            callbacks += callback
            return AutoCloseable { callbacks.remove(callback) }
        }

        override fun play() {
            playCalls++
            currentState = currentState.copy(state = PlaybackState.STATE_PLAYING)
            emit(PhoneMediaEvent(eventToken, PhoneMediaEventKind.PLAYBACK, 0, state = currentState))
        }

        override fun pause() {
            currentState = currentState.copy(state = PlaybackState.STATE_PAUSED)
            emit(PhoneMediaEvent(eventToken, PhoneMediaEventKind.PLAYBACK, 0, state = currentState))
        }

        override fun skipToNext() {
            currentMetadata = "new"
            currentState = currentState.copy(queueItemId = 18)
            emit(PhoneMediaEvent(eventToken, PhoneMediaEventKind.METADATA, 0, metadataId = currentMetadata))
        }

        override fun seekTo(positionMs: Long) {
            currentState = currentState.copy(positionMs = positionMs + 200, speed = 1f)
            emit(PhoneMediaEvent(eventToken, PhoneMediaEventKind.PLAYBACK, 0, state = currentState))
        }

        private fun emit(event: PhoneMediaEvent) {
            callbacks.toList().forEach { it(event) }
        }
    }

    private class BoundaryBackend(
        private val owner: String,
        var sessionList: List<PhoneMediaSession>? = emptyList(),
    ) : PhoneMediaBackend {
        val sources = mutableMapOf<String, ByteArray>()
        val imageRows = linkedMapOf<String, PhoneMediaImage>()
        private val imageBytes = mutableMapOf<String, ByteArray>()
        private val fileRows = linkedMapOf<String, PhoneFileSnapshot>()
        private var nextImageId = 81
        var writeResult = true
        var publishResult = true
        var publishAsPublished = false
        var replaceWithForeign = false
        var deleteCalls = 0

        override fun mediaSessions(): List<PhoneMediaSession>? = sessionList
        override fun files(): List<PhoneFileSnapshot> = fileRows.values.toList()
        override fun readFile(name: String): PhoneFileSnapshot? = fileRows[name]
        override fun createFile(name: String): Boolean {
            if (fileRows.containsKey(name)) return false
            fileRows[name] = PhoneFileSnapshot("file-${fileRows.size}", name, ByteArray(0))
            return true
        }
        override fun writeFile(name: String, bytes: ByteArray): Boolean {
            val old = fileRows[name] ?: return false
            fileRows[name] = PhoneFileSnapshot(old.id, name, bytes.copyOf(), old.fileKey)
            return true
        }
        override fun deleteFile(name: String): Boolean = fileRows.remove(name) != null

        override fun images(name: String?): List<PhoneMediaImage> =
            imageRows.values.filter { name == null || it.name == name }.toList()
        override fun imageSource(source: String): ByteArray? = sources[source]?.copyOf()
        override fun insertImage(
            name: String,
            ownerPackage: String,
            volume: String,
            relativePath: String,
            mimeType: String,
        ): PhoneMediaImage? {
            val id = nextImageId++.toLong()
            val uri = "content://media/external_primary/images/media/$id"
            val row = PhoneMediaImage(
                id, uri, name, true, ownerPackage, volume,
                mapOf("relative" to relativePath, "mime" to mimeType),
            )
            imageRows[uri] = row
            imageBytes[uri] = ByteArray(0)
            return row
        }
        override fun writeImage(uri: String, bytes: ByteArray): Boolean {
            if (uri !in imageRows || !writeResult) return false
            imageBytes[uri] = bytes.copyOf()
            return true
        }
        override fun publishImage(uri: String): Boolean {
            val row = imageRows[uri] ?: return false
            if (replaceWithForeign) {
                imageRows[uri] = row.copy(ownerPackage = "other")
                return false
            }
            if (publishAsPublished) {
                imageRows[uri] = row.copy(pending = false)
                return false
            }
            if (!publishResult) return false
            imageRows[uri] = row.copy(pending = false)
            return true
        }
        override fun updateImage(uri: String, newName: String): Int {
            val row = imageRows[uri] ?: return 0
            imageRows[uri] = row.copy(name = newName)
            return 1
        }
        override fun deleteImage(uri: String): Int {
            deleteCalls++
            val removed = imageRows.remove(uri) != null
            if (removed) imageBytes.remove(uri)
            return if (removed) 1 else 0
        }
        override fun readImage(image: PhoneMediaImage): ByteArray? = imageBytes[image.uri]?.copyOf()

        override fun activeNotifications(): List<PhoneNotification> = emptyList()
        override fun listenerNotifications(): List<PhoneNotification>? = emptyList()
        override fun currentUserId(): Int? = 0
        override fun notificationsEnabled(): Boolean = true
        override fun postNotification(tag: String, id: Int, channelId: String, text: String): Boolean = true
        override fun cancelNotification(tag: String, id: Int): Boolean = true
        override fun channel(id: String): PhoneChannel? = null
        override fun channels(): List<PhoneChannel> = emptyList()
        override fun createChannel(id: String, name: String, importance: Int): Boolean = true
        override fun renameChannel(id: String, name: String): Boolean = true
        override fun deleteChannel(id: String): Boolean = true

        override fun wallpaperSupported(): Boolean = true
        override fun wallpaperAllowed(): Boolean = true
        override fun wallpaperId(which: Int): Int = 0
        override fun setWallpaper(bytes: ByteArray, which: Int): Int = 0
        override fun clearWallpaper(which: Int): Boolean = false
    }
}
