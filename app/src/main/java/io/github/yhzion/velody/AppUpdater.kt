package io.github.yhzion.velody

import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.core.content.FileProvider
import kotlinx.coroutines.suspendCancellableCoroutine
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.ResponseBody
import org.json.JSONObject
import java.io.File
import java.security.MessageDigest
import java.util.concurrent.TimeUnit

enum class UpdateState { IDLE, CHECKING, UP_TO_DATE, AVAILABLE, DOWNLOADING, READY, INSTALLING, ERROR }

data class UpdateInfo(
    val tag: String,
    val versionName: String,
    val versionCode: Long,
    val apkUrl: String,
    val sha256: String,
    val notesUrl: String,
    val notes: String,
)

/** Velo-style GitHub Releases update feed: check, download, verify SHA-256, install. */
object AppUpdater {
    private const val REPO = "yhzion/velody-android"
    private const val API = "https://api.github.com/repos/$REPO/releases/latest"
    private const val MANIFEST = "velody-update.json"
    private const val MAX_NOTES = 4000

    @Suppress("DEPRECATION")
    fun versionName(context: Context): String = try {
        context.packageManager.getPackageInfo(context.packageName, 0).versionName.orEmpty()
    } catch (_: Exception) {
        ""
    }

    @Suppress("DEPRECATION")
    fun versionCode(context: Context): Long = try {
        val info = context.packageManager.getPackageInfo(context.packageName, 0)
        if (Build.VERSION.SDK_INT >= 28) info.longVersionCode else info.versionCode.toLong()
    } catch (_: Exception) {
        0L
    }

    fun hasUpdate(info: UpdateInfo, currentCode: Long): Boolean = info.versionCode > currentCode

    private val client by lazy {
        OkHttpClient.Builder().connectTimeout(15, TimeUnit.SECONDS).readTimeout(60, TimeUnit.SECONDS).build()
    }

    suspend fun fetchLatest(): UpdateInfo? {
        val release = JSONObject(get(API, "application/vnd.github+json"))
        val assets = release.optJSONArray("assets")
        var manifestUrl: String? = null
        var apkUrl: String? = null
        if (assets != null) {
            for (i in 0 until assets.length()) {
                val asset = assets.optJSONObject(i) ?: continue
                val name = asset.optString("name")
                val url = asset.optString("browser_download_url")
                if (name == MANIFEST && url.isNotBlank()) manifestUrl = url
                if (name.endsWith(".apk") && url.isNotBlank() && apkUrl == null) apkUrl = url
            }
        }
        if (manifestUrl != null) {
            return parseManifest(get(manifestUrl, "application/json"))
        }
        val tag = release.optString("tag_name")
        val body = release.optString("body")
        val code = Regex("<!-- android-version-code: ([0-9]+) -->").find(body)?.groupValues?.get(1)?.toLongOrNull()
            ?: return null
        val sha = Regex("sha256:([0-9a-fA-F]{64})").find(body)?.groupValues?.get(1)?.lowercase() ?: return null
        val url = apkUrl ?: return null
        return UpdateInfo(
            tag = tag,
            versionName = tag.removePrefix("v"),
            versionCode = code,
            apkUrl = url,
            sha256 = sha,
            notesUrl = release.optString("html_url"),
            notes = cleanNotes(body),
        )
    }

    fun parseManifest(json: String): UpdateInfo? {
        val m = JSONObject(json)
        val info = UpdateInfo(
            tag = m.optString("tag"),
            versionName = m.optString("versionName"),
            versionCode = m.optLong("versionCode", 0L),
            apkUrl = m.optString("apkUrl"),
            sha256 = m.optString("sha256").lowercase(),
            notesUrl = m.optString("notesUrl"),
            notes = m.optString("notes").take(MAX_NOTES),
        )
        val valid =
            info.versionCode > 0 && info.apkUrl.startsWith("https://") && info.sha256.matches(Regex("[0-9a-f]{64}"))
        return if (valid) info else null
    }

    suspend fun download(context: Context, info: UpdateInfo, onProgress: (Long, Long) -> Unit): File {
        val dir = File(context.cacheDir, "updates").apply { mkdirs() }
        val target = File(dir, "velody-${info.versionName}.apk")
        val temp = File(dir, "velody-${info.versionName}.apk.part")
        try {
            transfer(info.apkUrl, "application/vnd.android.package-archive") { body ->
                val total = body.contentLength()
                var read = 0L
                val input = body.byteStream()
                temp.outputStream().use { output ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        output.write(buffer, 0, n)
                        read += n
                        onProgress(read, total)
                    }
                }
            }
            val actual = sha256(temp)
            if (!actual.equals(info.sha256, ignoreCase = true)) {
                throw SecurityException("SHA-256 mismatch")
            }
            if (target.exists()) target.delete()
            if (!temp.renameTo(target)) {
                temp.copyTo(target, overwrite = true)
                temp.delete()
            }
            return target
        } finally {
            temp.delete()
        }
    }

    fun install(context: Context, file: File): Boolean {
        if (!context.packageManager.canRequestPackageInstalls()) return false
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
        val intent = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, "application/vnd.android.package-archive")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(intent)
        return true
    }

    fun openInstallSettings(context: Context) {
        val intent = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${context.packageName}"))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(intent)
    }

    fun canInstall(context: Context): Boolean = context.packageManager.canRequestPackageInstalls()

    private fun cleanNotes(body: String): String {
        var text = body.replace(Regex("<!--.*?-->"), " ")
        text = text.replace(Regex("sha256:[0-9a-fA-F]{64}"), " ")
        return text.lines().joinToString("\n") { it.trim() }.trim().take(MAX_NOTES)
    }

    private fun sha256(file: File): String {
        val digest = MessageDigest.getInstance("SHA-256")
        file.inputStream().use { input ->
            val buffer = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                digest.update(buffer, 0, n)
            }
        }
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    private suspend fun get(url: String, accept: String): String = transfer(url, accept) { it.string() }

    /** The caller owns the IO thread and update lock until the response and partial file are closed. */
    private suspend fun <T> transfer(url: String, accept: String, read: (ResponseBody) -> T): T =
        suspendCancellableCoroutine { result ->
            val request = Request.Builder().url(url).header("Accept", accept).header("User-Agent", "Velody-Android").build()
            val call = client.newCall(request)
            result.invokeOnCancellation { call.cancel() }
            result.resumeWith(runCatching {
                call.execute().use { response ->
                    if (!response.isSuccessful) throw java.io.IOException("HTTP ${response.code}")
                    read(checkNotNull(response.body))
                }
            })
        }
}
