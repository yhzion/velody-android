package io.github.yhzion.velody.tasks

import android.app.NotificationManager
import android.app.WallpaperManager
import android.content.ContextWrapper
import android.content.pm.PackageManager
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

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [30])
class PhoneMediaExecutorsTest {
    private val owner = "io.github.yhzion.velody.test"
    private val now = ZonedDateTime.parse("2027-01-01T08:00:00Z")

    private fun phone() = object : ContextWrapper(RuntimeEnvironment.getApplication()) {
        override fun getPackageName(): String = owner
        override fun checkSelfPermission(permission: String): Int = PackageManager.PERMISSION_GRANTED
    }

    private fun executor(backend: FakeBackend) = PhoneMediaExecutors(phone(), backend, 20) { 0 }

    private fun parse(text: String) = requireNotNull(PhoneCommandParser.parse(text, now)) { text }

    private fun readback(result: ToolResult) {
        assertTrue(result is ToolResult.Verified)
        assertEquals(ToolResult.Evidence.READBACK, (result as ToolResult.Verified).evidence)
    }

    private fun unverified(result: ToolResult, stage: ToolResult.Stage = ToolResult.Stage.VERIFY) {
        assertTrue(result is ToolResult.Unverified)
        assertEquals(stage, (result as ToolResult.Unverified).stage)
    }

    @Test
    fun supportedIdsAreExactlyTheSettledMediaFileAndServiceOperations() {
        val expected = setOf(
            "media.sessions", "media.state", "media.play", "media.pause", "media.skip", "media.seek",
            "file.read", "file.create", "file.edit", "file.delete",
            "mediaStore.read", "mediaStore.create", "mediaStore.edit", "mediaStore.delete",
            "notification.read", "notification.post", "notification.cancel", "listener.read",
            "channel.read", "channel.create", "channel.change", "channel.delete",
            "wallpaper.get", "wallpaper.set", "wallpaper.clear",
        )
        val executor = executor(FakeBackend(owner))
        assertEquals(25, executor.supportedIds.size)
        assertEquals(expected, executor.supportedIds)
        assertTrue(executor.supportedIds.none { PhoneToolCatalog[it]?.mode == PhoneTool.Mode.X })
    }

    @Test
    fun prepareRetainsOriginalAndDispatchIsSingleUse() = runTest {
        val backend = FakeBackend(owner)
        val executor = executor(backend)
        val command = parse("앱 전용 파일 예시.txt 내용을 연습으로 저장해 줘")
        val prepared = executor.prepare(command)!!
        assertTrue(executor.prepare(command) == null)
        assertSame(command, prepared.command)
        assertEquals(0, backend.createCalls)
        readback(executor.dispatch(prepared))
        assertEquals("연습", backend.readFile("예시.txt")!!.bytes.decodeToString())
        assertEquals(1, backend.createCalls)
        assertSame(ToolResult.Ambiguous, executor.dispatch(prepared))
        assertEquals(1, backend.createCalls)
    }

    @Test
    fun foreignPreparedSnapshotCannotDispatch() = runTest {
        val backend = FakeBackend(owner)
        backend.putFile("예시.txt", "before")
        val command = parse("앱 전용 파일 예시.txt 값을 연습으로 변경해 줘")
        val foreign = PreparedMediaCommand(command, PhoneMediaBinding.File(null, emptyList()))
        assertSame(ToolResult.Ambiguous, executor(backend).dispatch(foreign))
        assertEquals(0, backend.writeCalls)
    }

    @Test
    fun changedFileBindingCannotDispatchAndWrongBytesAreUnverified() = runTest {
        val backend = FakeBackend(owner)
        backend.putFile("예시.txt", "before")
        val executor = executor(backend)
        val edit = parse("앱 전용 파일 예시.txt 값을 연습으로 변경해 줘")
        val prepared = executor.prepare(edit)!!
        backend.putFile("예시.txt", "raced")
        assertSame(ToolResult.Ambiguous, executor.execute(edit))
        assertEquals(0, backend.writeCalls)
        assertSame(ToolResult.Ambiguous, executor.execute(edit))

        backend.putFile("예시.txt", "before")
        backend.fileWriteOverride = { _, _ -> "wrong".encodeToByteArray() }
        unverified(executor.execute(parse("앱 전용 파일 예시.txt 값을 연습으로 변경해 줘")))
        assertEquals("wrong", backend.readFile("예시.txt")!!.bytes.decodeToString())
        backend.fileWriteOverride = null
        readback(executor.execute(parse("앱 전용 파일 예시.txt 값을 연습으로 변경해 줘")))
        assertEquals("연습", backend.readFile("예시.txt")!!.bytes.decodeToString())
    }

    @Test
    fun currentRejectsChangedBindingWithoutDispatching() = runTest {
        val backend = FakeBackend(owner)
        backend.putFile("예시.txt", "before")
        val executor = executor(backend)
        val command = parse("앱 전용 파일 예시.txt 값을 연습으로 변경해 줘")
        val prepared = executor.prepare(command)!!
        assertTrue(executor.current(prepared))
        backend.putFile("예시.txt", "raced")
        assertFalse(executor.current(prepared))
        assertEquals(0, backend.writeCalls)
    }

    @Test
    fun fileDeleteRequiresTheBoundIdentityAndLeavesOtherFiles() = runTest {
        val backend = FakeBackend(owner)
        backend.putFile("예시.txt", "delete")
        backend.putFile("다른.txt", "keep")
        val executor = executor(backend)
        readback(executor.execute(parse("앱 전용 파일 예시.txt 삭제해 줘")))
        assertEquals(null, backend.readFile("예시.txt"))
        assertEquals("keep", backend.readFile("다른.txt")!!.bytes.decodeToString())
    }

    @Test
    fun mediaStoreRequiresOwnedIdentityAndExactContentThroughCrud() = runTest {
        val backend = FakeBackend(owner)
        backend.sources["앱 예시 이미지"] = "앱 예시 이미지".encodeToByteArray()
        val executor = executor(backend)
        readback(executor.execute(parse("이 앱이 만든 사진 예시.jpg 생성해 줘")))
        val created = backend.images("예시.jpg").single()
        assertEquals(81L, created.id)
        assertFalse(created.pending)
        assertTrue(backend.readImage(created)!!.contentEquals("앱 예시 이미지".encodeToByteArray()))

        readback(executor.execute(parse("이 앱이 만든 사진 예시.jpg 이름을 연습.jpg로 변경해 줘")))
        val renamed = backend.images("연습.jpg").single()
        assertEquals(created.id, renamed.id)
        assertEquals(created.uri, renamed.uri)
        assertTrue(backend.readImage(renamed)!!.contentEquals("앱 예시 이미지".encodeToByteArray()))

        readback(executor.execute(parse("이 앱이 만든 사진 연습.jpg 삭제해 줘")))
        assertTrue(backend.images(null).isEmpty())
    }

    @Test
    fun foreignMediaRowIsNeverEdited() = runTest {
        val backend = FakeBackend(owner)
        backend.imageRows["foreign"] = image(7, "content://media/external_primary/images/media/7", "예시.jpg", owner = "other")
        val executor = executor(backend)
        val result = executor.execute(parse("이 앱이 만든 사진 예시.jpg 이름을 연습.jpg로 변경해 줘"))
        assertTrue(result is ToolResult.Unavailable)
        assertEquals(0, backend.updateCalls)
    }

    @Test
    fun mediaCallbacksMustComeFromTheSameToken() = runTest {
        val foreign = FakeMediaSession(token = Any(), emitForeign = true)
        val backend = FakeBackend(owner, sessionList = listOf(foreign))
        val result = executor(backend).execute(parse("선택한 미디어 세션 재생해 줘"))
        unverified(result)

        val own = FakeMediaSession()
        val ownBackend = FakeBackend(owner, sessionList = listOf(own))
        val verified = executor(ownBackend).execute(parse("선택한 미디어 세션 재생해 줘"))
        assertTrue(verified is ToolResult.Verified)
        assertEquals(ToolResult.Evidence.CALLBACK, (verified as ToolResult.Verified).evidence)

        val silent = FakeMediaSession(emitCallbacks = false)
        unverified(executor(FakeBackend(owner, sessionList = listOf(silent))).execute(parse("선택한 미디어 세션 재생해 줘")))
    }

    @Test
    fun mediaSkipAndSeekRequireOperationSpecificCallbacks() = runTest {
        val skip = FakeMediaSession()
        val skipResult = executor(FakeBackend(owner, sessionList = listOf(skip))).execute(
            parse("선택한 미디어 세션 다음 곡으로 옮겨 줘"),
        )
        assertTrue(skipResult is ToolResult.Verified)
        assertEquals(ToolResult.Evidence.CALLBACK, (skipResult as ToolResult.Verified).evidence)

        val seek = FakeMediaSession()
        val seekResult = executor(FakeBackend(owner, sessionList = listOf(seek))).execute(
            parse("선택한 미디어 세션 30초 지점으로 옮겨 줘"),
        )
        assertTrue(seekResult is ToolResult.Verified)
        assertEquals(30_200L, seek.currentState.positionMs)
    }

    @Test
    fun notificationsRequireActiveMatchingStateAndListenerFiltersProfile() = runTest {
        val backend = FakeBackend(owner)
        backend.channelRows[A.Channel.channelId] = channel(A.Channel.channelId, A.CreateChannel.name)
        val executor = executor(backend)
        readback(executor.execute(parse("이 앱의 알림 7번 연습이라는 내용으로 게시해 줘")))
        assertEquals("연습", backend.activeNotifications().single { it.id == 7 }.text)

        backend.postedTextOverride = "wrong"
        unverified(executor.execute(parse("이 앱의 알림 8번 연습이라는 내용으로 게시해 줘")))
        backend.suppressPost = true
        unverified(executor.execute(parse("이 앱의 알림 9번 연습이라는 내용으로 게시해 줘")))
        backend.suppressPost = false

        backend.listenerRows = listOf(
            notification("visible", "visible", 1, redacted = false, userId = 0),
            notification("secret", "secret", 2, redacted = true, userId = 0),
            notification("other", "other", 3, redacted = false, userId = 10),
        )
        val answer = executor.execute(parse("알림 접근이 허용된 앱의 현재 알림 알려 줘")) as ToolResult.Answer
        assertTrue(answer.text.contains("visible/1"))
        assertFalse(answer.text.contains("secret"))
        assertFalse(answer.text.contains("other"))

        backend.suppressCancel = true
        unverified(executor.execute(parse("이 앱의 알림 8번 취소해 줘")))
        backend.suppressCancel = false
        readback(executor.execute(parse("이 앱의 알림 7번 취소해 줘")))
        assertTrue(backend.activeNotifications().none { it.id == 7 })
    }

    @Test
    fun channelsRequireReadbackAndPreserveUserOwnedSettings() = runTest {
        val backend = FakeBackend(owner)
        val executor = executor(backend)
        readback(executor.execute(parse("이 앱의 연습 알림 채널 기본 중요도로 생성해 줘")))
        backend.channelRows[A.Channel.channelId] = backend.channelRows.getValue(A.Channel.channelId).copy(
            userSetImportance = true, userSetSound = true, sound = "content://sound",
        )
        readback(executor.execute(parse("이 앱의 연습 알림 채널 이름을 학습로 변경해 줘")))
        val changed = backend.channel(A.Channel.channelId)!!
        assertEquals("학습", changed.name)
        assertTrue(changed.userSetImportance)
        assertTrue(changed.userSetSound)
        assertEquals("content://sound", changed.sound)
        readback(executor.execute(parse("이 앱의 연습 알림 채널 삭제해 줘")))
        assertEquals(null, backend.channel(A.Channel.channelId))
        val missing = executor.execute(parse("이 앱의 연습 알림 채널 알려 줘")) as ToolResult.Answer
        assertTrue(missing.text.contains("exists=false"))
    }

    @Test
    fun wallpaperRequiresPolicyAndReturnedCurrentIdEvidence() = runTest {
        val backend = FakeBackend(owner)
        backend.sources["예시"] = "image".encodeToByteArray()
        val executor = executor(backend)
        readback(executor.execute(parse("홈 화면 배경화면 앱의 예시 사진으로 설정해 줘")))
        assertEquals(22, backend.wallpaperIdValue)
        readback(executor.execute(parse("홈 화면 배경화면 기본값으로 초기화해 줘")))
        assertEquals(23, backend.wallpaperIdValue)

        backend.clearWallpaperId = 23
        unverified(executor.execute(parse("홈 화면 배경화면 기본값으로 초기화해 줘")))
        backend.clearWallpaperResult = false
        unverified(executor.execute(parse("홈 화면 배경화면 기본값으로 초기화해 줘")))
        backend.wallpaperAllowedValue = false
        backend.wallpaperSupportedValue = false
        val calls = backend.clearCalls
        assertTrue(executor.execute(parse("홈 화면 배경화면 기본값으로 초기화해 줘")) is ToolResult.Unavailable)
        assertEquals(calls, backend.clearCalls)
    }

    private fun image(
        id: Long,
        uri: String,
        name: String,
        owner: String = this.owner,
        pending: Boolean = false,
    ) = PhoneMediaImage(
        id, uri, name, pending, owner, "external_primary",
        mapOf("relative" to "Pictures/Velody/", "mime" to "image/jpeg"),
    )

    private fun channel(id: String, name: String) = PhoneChannel(
        id, name, NotificationManager.IMPORTANCE_DEFAULT, false, null, false, emptyMap(),
    )

    private fun notification(
        key: String,
        tag: String,
        id: Int,
        redacted: Boolean,
        userId: Int,
    ) = PhoneNotification(
        key, owner, tag, id, A.Channel.channelId, NotificationManager.IMPORTANCE_DEFAULT,
        "text", false, redacted, userId,
    )

    private class FakeMediaSession(
        override val token: Any = Any(),
        override val label: String = "session",
        var emitCallbacks: Boolean = true,
        var emitForeign: Boolean = false,
    ) : PhoneMediaSession {
        var currentState = PhoneMediaState(
            PlaybackState.STATE_PAUSED,
            PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or
                PlaybackState.ACTION_SKIP_TO_NEXT or PlaybackState.ACTION_SEEK_TO,
            0, 0, 1f, 17,
        )
        var currentMetadata: String? = "old"
        private val callbacks = mutableListOf<(PhoneMediaEvent) -> Unit>()

        override fun state(): PhoneMediaState = currentState
        override fun metadataId(): String? = currentMetadata

        override fun register(callback: (PhoneMediaEvent) -> Unit): AutoCloseable {
            callbacks += callback
            return AutoCloseable { callbacks.remove(callback) }
        }

        private fun emit(event: PhoneMediaEvent) {
            if (emitCallbacks) callbacks.toList().forEach { it(event) }
        }

        private fun eventToken() = if (emitForeign) Any() else token

        override fun play() {
            currentState = currentState.copy(state = PlaybackState.STATE_PLAYING)
            emit(PhoneMediaEvent(eventToken(), PhoneMediaEventKind.PLAYBACK, 0, state = currentState))
        }

        override fun pause() {
            currentState = currentState.copy(state = PlaybackState.STATE_PAUSED)
            emit(PhoneMediaEvent(eventToken(), PhoneMediaEventKind.PLAYBACK, 0, state = currentState))
        }

        override fun skipToNext() {
            currentMetadata = "new"
            currentState = currentState.copy(queueItemId = 18)
            emit(PhoneMediaEvent(eventToken(), PhoneMediaEventKind.METADATA, 0, metadataId = currentMetadata))
        }

        override fun seekTo(positionMs: Long) {
            currentState = currentState.copy(positionMs = positionMs + 200, speed = 1f)
            emit(PhoneMediaEvent(eventToken(), PhoneMediaEventKind.PLAYBACK, 0, state = currentState))
        }
    }

    private class FakeBackend(
        private val owner: String,
        var sessionList: List<PhoneMediaSession>? = emptyList(),
    ) : PhoneMediaBackend {
        private val fileRows = linkedMapOf<String, PhoneFileSnapshot>()
        val imageRows = linkedMapOf<String, PhoneMediaImage>()
        private val imageBytes = mutableMapOf<String, ByteArray>()
        val sources = mutableMapOf<String, ByteArray>()
        private val notifications = mutableListOf<PhoneNotification>()
        var listenerRows: List<PhoneNotification>? = emptyList()
        val channelRows = linkedMapOf<String, PhoneChannel>()
        var wallpaperSupportedValue = true
        var wallpaperAllowedValue = true
        var wallpaperIdValue = 10
        var setWallpaperResult = 22
        var clearWallpaperResult = true
        var clearWallpaperId = 23
        var postedTextOverride: String? = null
        var suppressPost = false
        var suppressCancel = false
        var fileWriteOverride: ((String, ByteArray) -> ByteArray)? = null
        var createCalls = 0
        var writeCalls = 0
        var updateCalls = 0
        var clearCalls = 0
        private var nextFileId = 81
        private var nextImageId = 81

        override fun mediaSessions(): List<PhoneMediaSession>? = sessionList

        override fun files(): List<PhoneFileSnapshot> = fileRows.values.map(::copyFile)
        override fun readFile(name: String): PhoneFileSnapshot? = fileRows[name]?.let(::copyFile)
        override fun createFile(name: String): Boolean {
            createCalls++
            if (fileRows.containsKey(name)) return false
            fileRows[name] = PhoneFileSnapshot("file-${nextFileId++}", name, ByteArray(0))
            return true
        }
        override fun writeFile(name: String, bytes: ByteArray): Boolean {
            writeCalls++
            val old = fileRows[name] ?: return false
            val value = fileWriteOverride?.invoke(name, bytes) ?: bytes
            fileRows[name] = PhoneFileSnapshot(old.id, name, value.copyOf(), old.fileKey)
            return true
        }
        override fun deleteFile(name: String): Boolean = fileRows.remove(name) != null

        fun putFile(name: String, text: String) {
            val old = fileRows[name]
            fileRows[name] = PhoneFileSnapshot(
                old?.id ?: "file-${nextFileId++}", name, text.encodeToByteArray(), old?.fileKey,
            )
        }

        private fun copyFile(file: PhoneFileSnapshot) =
            PhoneFileSnapshot(file.id, file.name, file.bytes.copyOf(), file.fileKey)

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
            if (uri !in imageRows) return false
            imageBytes[uri] = bytes.copyOf()
            return true
        }
        override fun publishImage(uri: String): Boolean {
            val row = imageRows[uri] ?: return false
            imageRows[uri] = row.copy(pending = false)
            return true
        }
        override fun updateImage(uri: String, newName: String): Int {
            updateCalls++
            val row = imageRows[uri] ?: return 0
            imageRows[uri] = row.copy(name = newName)
            return 1
        }
        override fun deleteImage(uri: String): Int {
            val removed = imageRows.remove(uri) != null
            if (removed) imageBytes.remove(uri)
            return if (removed) 1 else 0
        }
        override fun readImage(image: PhoneMediaImage): ByteArray? = imageBytes[image.uri]?.copyOf()

        override fun activeNotifications(): List<PhoneNotification> = notifications.toList()
        override fun listenerNotifications(): List<PhoneNotification>? = listenerRows
        override fun currentUserId(): Int? = 0
        override fun notificationsEnabled(): Boolean = true
        override fun postNotification(tag: String, id: Int, channelId: String, text: String): Boolean {
            if (suppressPost) return true
            val channel = channelRows[channelId]
            val item = PhoneNotification(
                "$owner/$tag/$id", owner, tag, id, channelId,
                channel?.importance ?: NotificationManager.IMPORTANCE_DEFAULT,
                postedTextOverride ?: text, false, false, 0,
            )
            notifications.removeAll { it.tag == tag && it.id == id }
            notifications += item
            return true
        }
        override fun cancelNotification(tag: String, id: Int): Boolean {
            if (!suppressCancel) notifications.removeAll { it.tag == tag && it.id == id }
            return true
        }
        override fun channel(id: String): PhoneChannel? = channelRows[id]
        override fun channels(): List<PhoneChannel> = channelRows.values.toList()
        override fun createChannel(id: String, name: String, importance: Int): Boolean {
            channelRows[id] = PhoneChannel(id, name, importance, false, null, false, emptyMap())
            return true
        }
        override fun renameChannel(id: String, name: String): Boolean {
            val old = channelRows[id] ?: return false
            channelRows[id] = old.copy(name = name)
            return true
        }
        override fun deleteChannel(id: String): Boolean = channelRows.remove(id) != null

        override fun wallpaperSupported(): Boolean = wallpaperSupportedValue
        override fun wallpaperAllowed(): Boolean = wallpaperAllowedValue
        override fun wallpaperId(which: Int): Int {
            if (which != WallpaperManager.FLAG_SYSTEM) return 0
            return wallpaperIdValue
        }
        override fun setWallpaper(bytes: ByteArray, which: Int): Int {
            if (which != WallpaperManager.FLAG_SYSTEM || setWallpaperResult == 0) return 0
            wallpaperIdValue = setWallpaperResult
            return setWallpaperResult
        }
        override fun clearWallpaper(which: Int): Boolean {
            clearCalls++
            if (which != WallpaperManager.FLAG_SYSTEM || !clearWallpaperResult) return false
            wallpaperIdValue = clearWallpaperId
            return true
        }
    }
}
