package io.github.yhzion.velody

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File
import java.net.InetAddress
import java.net.ServerSocket
import kotlin.concurrent.thread

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class UpdateCancellationTest {
    @Test
    fun `cancelling a stalled download closes its socket and removes the partial file`() = runBlocking {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val part = File(context.cacheDir, "updates/velody-cancel.apk.part")
        val bytesWritten = CompletableDeferred<Unit>()
        val disconnected = CompletableDeferred<Boolean>()
        ServerSocket(0, 1, InetAddress.getByName("127.0.0.1")).use { server ->
            val info = UpdateInfo("test", "cancel", 1, "http://127.0.0.1:${server.localPort}/test", "", "", "")
            val peer = thread(isDaemon = true) {
                server.accept().use { socket ->
                    socket.soTimeout = 6000
                    val input = socket.getInputStream().bufferedReader()
                    while (!input.readLine().isNullOrEmpty()) Unit
                    socket.getOutputStream().write("HTTP/1.1 200 OK\r\nContent-Length: 1024\r\n\r\nfirst".toByteArray())
                    disconnected.complete(input.read() == -1)
                }
            }
            val download = launch(Dispatchers.IO) {
                AppUpdater.download(context, info) { _, _ -> bytesWritten.complete(Unit) }
            }
            withTimeout(5000) {
                bytesWritten.await()
                assertTrue(part.isFile)
                download.cancelAndJoin()
                assertTrue(disconnected.await())
            }
            peer.join(1000)
            assertFalse(part.exists())
        }
    }
}
