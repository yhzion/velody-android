package io.github.yhzion.velody.tasks

import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.Socket
import java.security.MessageDigest
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.util.Base64
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.ThreadFactory
import java.util.concurrent.TimeUnit
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509TrustManager

private const val MAX_FRAME = 16_384
private const val MAX_TEXT = 1_600

internal fun rideKeyBytes(value: String): ByteArray {
    require(value.length == 43)
    val bytes = Base64.getUrlDecoder().decode(value)
    // The decoder alone also accepts padding and nonzero unused bits.
    require(bytes.size == 32 && Base64.getUrlEncoder().withoutPadding().encodeToString(bytes) == value)
    return bytes
}

private fun decimal(value: String, range: IntRange): Int {
    val number = value.toIntOrNull() ?: throw IOException()
    require(number in range && number.toString() == value)
    return number
}

internal class RideWire(val address: String, port: String, pin: String, private val remote: Boolean, private val bind: ((Socket, String) -> Unit)?) {
    private val target: InetSocketAddress
    private val digest = rideKeyBytes(pin)
    private var closed = false
    private var active: Socket? = null

    init {
        val parts = address.split('.')
        require(parts.size == 4)
        val ip = ByteArray(4) { decimal(parts[it], 0..255).toByte() }
        if (remote) require(ip[0].toInt() == 100 && ip[1].toInt() in 64..127)
        else require(address == "127.0.0.1")
        target = InetSocketAddress(InetAddress.getByAddress(address, ip), decimal(port, 1024..65535))
    }

    fun claim(secret: String): String {
        val fields = exchange("""{"v":1,"op":"claim","key":"$secret"}""")
        val token = fields["token"] as? String ?: throw IOException()
        require(fields.size == 2 && token != secret)
        rideKeyBytes(token)
        return token
    }

    fun request(op: String, key: String, id: String, rev: Int?, quotedText: String?): RideStatus {
        val fields = exchange(buildString {
            append("{\"v\":1,\"op\":\"$op\",\"key\":\"$key\",\"id\":\"$id\"")
            if (rev != null) append(",\"rev\":").append(rev)
            if (quotedText != null) append(",\"text\":").append(quotedText)
            append('}')
        })
        require(fields["id"] == id)
        val revision = fields["rev"] as? Int ?: throw IOException()
        val seq = fields["seq"] as? Int ?: throw IOException()
        val steps = fields["steps"] as? Int ?: throw IOException()
        val state = fields["state"] as? String ?: throw IOException()
        require(seq > 0)
        val text = when (state) {
            "reply" -> (fields["text"] as? String ?: throw IOException()).also(::validateText)
            "approval", "running", "guidance", "sharing", "verified", "blocked", "uncertain", "cancelled", "declined" -> null
            else -> throw IOException()
        }
        val press = state == "blocked" && fields["reason"] == "press"
        require(fields.size == if (text == null && !press) 6 else 7)
        require(state != "approval" || revision == 0)
        require(state != "guidance" || revision > 0)
        return RideStatus(revision, seq, steps, state, text, press)
    }

    private fun exchange(request: String): Map<String, Any> {
        val socket = synchronized(this) {
            check(!closed && active == null)
            Socket(Proxy.NO_PROXY).also { active = it }
        }
        try {
            val response = socket.use { tcp ->
                // SO_TIMEOUT alone bounds neither a slow trickle nor a blocked write.
                val deadline = deadlines.schedule(Runnable { tcp.close() }, 8, TimeUnit.SECONDS)
                try {
                    if (remote) checkNotNull(bind)
                    bind?.invoke(tcp, address)
                    tcp.connect(target, 3_000)
                    // New context per connection: a resumed TLS session cannot skip the pin check.
                    val trust = LeafPin(digest)
                    val context = SSLContext.getInstance("TLS")
                    context.init(emptyArray(), arrayOf(trust), null)
                    val tls = context.socketFactory.createSocket(tcp, address, target.port, true) as SSLSocket
                    tls.use {
                        tls.soTimeout = 4_000
                        tls.enabledProtocols = tls.supportedProtocols.filter {
                            it == "TLSv1.2" || it == "TLSv1.3"
                        }.toTypedArray()
                        tls.startHandshake()
                        check(trust.verified)
                        val bytes = request.encodeToByteArray(throwOnInvalidSequence = true)
                        require(bytes.size in 1..MAX_FRAME)
                        val output = DataOutputStream(tls.outputStream)
                        output.writeInt(bytes.size)
                        output.write(bytes)
                        output.flush()
                        readRideFrame(DataInputStream(tls.inputStream))
                    }
                } finally {
                    deadline.cancel(false)
                }
            }
            return ReplyReader(response).read()
        } finally {
            synchronized(this) { active = null }
        }
    }

    @Synchronized
    fun close() {
        closed = true
        try {
            active?.close()
        } catch (_: IOException) {
            // Already revoked; the operation also owns the socket and its deadline.
        }
    }

    private companion object {
        val deadlines = ScheduledThreadPoolExecutor(1, ThreadFactory { task ->
            Thread(task, "Ride deadline").apply { isDaemon = true }
        }).apply { removeOnCancelPolicy = true }
    }
}

private class LeafPin(private val expected: ByteArray) : X509TrustManager {
    @Volatile var verified = false
        private set

    override fun checkServerTrusted(chain: Array<out X509Certificate>, authType: String) {
        val leaf = chain.firstOrNull() ?: throw CertificateException()
        val actual = MessageDigest.getInstance("SHA-256").digest(leaf.encoded)
        if (!MessageDigest.isEqual(expected, actual)) throw CertificateException()
        leaf.checkValidity()
        verified = true
    }

    override fun checkClientTrusted(chain: Array<out X509Certificate>, authType: String): Unit =
        throw CertificateException()

    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
}

internal fun readRideFrame(input: DataInputStream): String {
    val size = input.readInt()
    if (size !in 1..MAX_FRAME) throw IOException()
    val bytes = ByteArray(size)
    input.readFully(bytes)
    if (input.read() != -1) throw IOException()
    return bytes.decodeToString(throwOnInvalidSequence = true)
}

private fun validateText(text: String) {
    require(text.length in 1..MAX_TEXT && text.isNotBlank())
    var i = 0
    while (i < text.length) {
        val cp = Character.codePointAt(text, i)
        require(cp !in 0xd800..0xdfff && (cp == 10 || !Character.isISOControl(cp)))
        i += Character.charCount(cp)
    }
}

internal fun quoteRideText(text: String): String {
    validateText(text)
    return buildString(text.length + 2) {
        append('"')
        for (c in text) when (c) {
            '"', '\\' -> append('\\').append(c)
            '\n' -> append("\\n")
            else -> append(c)
        }
        append('"')
    }
}

// v1 is one flat object of strings and nonnegative decimal Ints. Android's JSONObject
// accepts duplicate names, comments and coercions. Never recurse into peer input.
private class ReplyReader(private val source: String) {
    private var at = 0

    fun read(): Map<String, Any> {
        val fields = HashMap<String, Any>()
        require(take('{'))
        do {
            require(fields.size < 7 && take('"'))
            val key = stringBody()
            require(key !in fields && take(':'))
            fields[key] = if (take('"')) stringBody() else integer()
        } while (take(','))
        require(take('}'))
        spaces()
        require(at == source.length && fields["v"] == 1)
        return fields
    }

    private fun spaces() {
        while (at < source.length && source[at] in " \r\n\t") at++
    }

    private fun take(c: Char): Boolean {
        spaces()
        if (source.getOrNull(at) != c) return false
        at++
        return true
    }

    private fun integer(): Int {
        val start = at
        while (at < source.length && source[at] in '0'..'9') at++
        require(at - start in 1..10)
        return decimal(source.substring(start, at), 0..Int.MAX_VALUE)
    }

    private fun next(): Char = source.getOrNull(at++) ?: throw IOException()

    private fun stringBody(): String = buildString {
        while (true) {
            val c = next()
            if (c == '"') break
            require(length < MAX_TEXT && c >= ' ')
            if (c != '\\') append(c) else when (val escape = next()) {
                '"', '\\', '/' -> append(escape)
                'n' -> append('\n')
                'u' -> {
                    var code = 0
                    repeat(4) {
                        val digit = next()
                        require(digit in "0123456789abcdefABCDEF")
                        code = code * 16 + digit.digitToInt(16)
                    }
                    append(code.toChar())
                }
                else -> throw IOException()
            }
        }
    }
}
