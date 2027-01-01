package dev.winisland.receive

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.SystemClock
import org.json.JSONObject
import java.io.*
import java.net.*
import java.security.SecureRandom
import java.security.cert.X509Certificate
import javax.net.ssl.*

internal const val SHARE_PORT = 53319
internal class ShareProblem(message: String) : IOException(message)
internal data class SharedFile(val name: String, val size: Long,
    val fileType: String = "application/octet-stream", val open: () -> InputStream)

internal fun sharedText(text: String): SharedFile {
    val candidate = text.trim()
    val link = candidate.length <= 8192 && runCatching {
        val uri = URI(candidate)
        (uri.scheme.equals("https",true) || uri.scheme.equals("http",true)) &&
            !uri.host.isNullOrBlank() && uri.userInfo == null && uri.port <= 65535 &&
            candidate.toByteArray().size <= 8192
    }.getOrDefault(false)
    val data = (if (link) candidate else text).toByteArray()
    return SharedFile(if (link) "Shared link.txt" else "Shared text.txt", data.size.toLong(),
        if (link) "text/uri-list" else "text/plain") { data.inputStream() }
}

// Providers can omit both OpenableColumns.SIZE and the descriptor length.
// Reuse bytes read while counting, with a single budget for the whole selection.
internal class SharedFileCache(private var remaining: Int = 4 * 1024 * 1024) {
    private val buffer by lazy { ByteArray(64 * 1024) }

    fun measure(name: String, stream: InputStream? = null, open: () -> InputStream): SharedFile {
        var cached: ByteArrayOutputStream? = ByteArrayOutputStream()
        var size = 0L
        (stream ?: open()).use { input ->
            while (true) {
                if (Thread.currentThread().isInterrupted) throw InterruptedIOException()
                val count = input.read(buffer)
                if (count < 0) break
                if (count == 0) throw IOException("Cannot read file")
                size += count
                if (size > (1L shl 42)) throw ShareProblem("This file is too large.")
                if (size > remaining) cached = null else cached?.write(buffer, 0, count)
            }
        }
        val bytes = cached?.toByteArray() ?: return SharedFile(name, size, open = open)
        remaining -= bytes.size
        return SharedFile(name, size) { bytes.inputStream() }
    }
}

internal fun windowsName(source: String, index: Int): String {
    val safe = source.map { c ->
        if (c.isISOControl() || c in "\\/:*?\"<>|\u200e\u200f" || c in '\u202a'..'\u202e' ||
            c in '\u2066'..'\u2069') '_' else c
    }.joinToString("").trim().trimEnd('.', ' ')
    val ext = safe.substringAfterLast('.', "").takeIf { it.length in 1..16 && '.' in safe }?.let { ".$it" } ?: ""
    val stem = safe.removeSuffix(ext).take(220 - ext.length).trimEnd('.', ' ')
    val reserved = Regex("CON|PRN|AUX|NUL|CONIN\\$|CONOUT\\$|CLOCK\\$|(?:COM|LPT)[0-9¹²³]", RegexOption.IGNORE_CASE)
    return when {
        stem.isBlank() -> "file-$index$ext"
        reserved.matches(stem.substringBefore('.').trimEnd()) || safe.lowercase() in setOf("desktop.ini","autorun.inf") -> "_$stem$ext"
        else -> stem + ext
    }
}

internal fun shareOffer(phone: String, files: List<SharedFile>): ByteArray {
    require(files.size in 1..128)
    val metadata = JSONObject()
    files.forEachIndexed { index, file ->
        require(file.size in 0..(1L shl 42))
        val id = index.toString()
        metadata.put(id, JSONObject().put("id", id).put("fileName",windowsName(file.name,index+1))
            .put("size",file.size).put("fileType",file.fileType))
    }
    val info = JSONObject().put("alias","Island " + phone.take(6)).put("fingerprint",phone)
    return JSONObject().put("info",info).put("files",metadata).toString().toByteArray()
}

internal fun readReply(input: InputStream): ByteArray {
    val line = ByteArrayOutputStream()
    var status: Int? = null
    var length: Int? = null
    for (i in 0 until 16384) {
        val b = input.read()
        if (b == -1) throw EOFException()
        if (b != 10) {
            line.write(b)
            continue
        }
        val header = line.toString("US-ASCII").removeSuffix("\r")
        line.reset()
        if (status == null) {
            if (!header.startsWith("HTTP/1.1 ")) throw IOException()
            status = header.split(" ").getOrNull(1)?.toIntOrNull() ?: throw IOException()
        } else if (header.isEmpty()) {
            when (status) {
                200 -> Unit
                409 -> throw ShareProblem("Your PC is receiving another transfer. Try again shortly.")
                400 -> throw ShareProblem("Your PC could not read this file. Check the name and try again.")
                500 -> throw ShareProblem("Check free space and the save folder on your PC.")
                else -> throw ShareProblem("Your PC declined the transfer. Check Phone connection in WinIsland.")
            }
            val size = length ?: throw IOException()
            val data = ByteArrayOutputStream()
            copyExactly(input, data, size.toLong()) {}
            return data.toByteArray()
        } else if (header.substringBefore(':').equals("content-length", true)) {
            if (length != null) throw IOException()
            length = header.substringAfter(':').trim().toIntOrNull()?.takeIf { it in 0..131072 } ?: throw IOException()
        }
    }
    throw IOException()
}

internal fun desktopReply(data: String, pin: String): Boolean = runCatching {
    val json = JSONObject(data)
    json.getString("protocol") == "https" && json.getInt("port") == SHARE_PORT &&
        matchesPin(pin, json.getString("fingerprint"))
}.getOrDefault(false)

internal class Sender(private val context: Context, private val expected: String) : Closeable {
    @Volatile private var running: Closeable? = null
    @Volatile private var closed = false

    override fun close() {
        closed = true
        runCatching { running?.close() }
    }

    private fun checkActive() {
        if (closed || Thread.currentThread().isInterrupted || context.pin != expected)
            throw InterruptedIOException()
    }

    @Suppress("DEPRECATION")
    private fun wifi(): Pair<Network,WifiLink> {
        val cm = context.getSystemService(ConnectivityManager::class.java)
        for (network in cm.allNetworks) {
            val caps = cm.getNetworkCapabilities(network) ?: continue
            if (!caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ||
                !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)) continue
            val props = cm.getLinkProperties(network) ?: continue
            val addr = props.linkAddresses.firstOrNull { it.address is Inet4Address && it.address.isSiteLocalAddress } ?: continue
            return network to WifiLink(addr.address as Inet4Address,addr.prefixLength,props.interfaceName ?: continue)
        }
        throw ShareProblem("Connect your phone and PC to the same Wi-Fi.")
    }

    private fun find(network: Network, link: WifiLink, phone: String): InetAddress {
        val probe = "WINISLAND-SHARE:1:$phone".toByteArray()
        val group = InetAddress.getByName(GROUP)
        val known = context.settings.getString("pcAddress",null)?.takeIf { it.matches(Regex("[0-9.]{7,15}")) }
            ?.let { runCatching { InetAddress.getByName(it) }.getOrNull() }?.takeIf(link::allows)
        MulticastSocket(null).use { udp ->
            running = udp
            network.bindSocket(udp)
            udp.bind(InetSocketAddress(link.ip,0))
            udp.networkInterface = NetworkInterface.getByName(link.device)
            udp.timeToLive = 1
            udp.soTimeout = 600
            val reply = DatagramPacket(ByteArray(4096),4096)
            repeat(9) {
                checkActive()
                if (known != null) runCatching { udp.send(DatagramPacket(probe,probe.size,known,SHARE_PORT)) }
                // Some access points block multicast but allow the last verified PC.
                runCatching { udp.send(DatagramPacket(probe,probe.size,group,SHARE_PORT)) }
                val until = SystemClock.elapsedRealtime() + 600
                while (SystemClock.elapsedRealtime() < until) {
                    reply.length = reply.data.size
                    try { udp.receive(reply) } catch (_: SocketTimeoutException) { break }
                    if (reply.port == SHARE_PORT && link.allows(reply.address) &&
                        desktopReply(String(reply.data,0,reply.length,Charsets.UTF_8),expected)) return reply.address
                }
            }
            if (known != null) return known
            throw ShareProblem("PC not found. Open WinIsland v0.3.2 or later on the same Wi-Fi and enable Auto-receive in Phone connection.")
        }
    }

    fun send(files: List<SharedFile>, progress: (Int, Int) -> Unit) {
        val (network, link) = wifi()
        val entry = PhoneIdentity.load()
        val phone = fingerprint(entry.certificate as X509Certificate)
        val address = find(network, link, phone)
        val ssl = SSLContext.getInstance("TLS")
        ssl.init(arrayOf(Keys(entry)), arrayOf(PairedPc { expected }), SecureRandom())
        var full = expected
        fun post(route: String, length: Long, cancelling: Boolean = false, body: (OutputStream) -> Unit): ByteArray {
            if (!cancelling) checkActive()
            network.socketFactory.createSocket().use { socket ->
                running = socket
                socket.connect(InetSocketAddress(address, SHARE_PORT), if (cancelling) 1500 else 4500)
                val secure = ssl.socketFactory.createSocket(socket,address.hostAddress,SHARE_PORT,true) as SSLSocket
                secure.use {
                    running = it
                    it.soTimeout = if (cancelling) 2000 else 25000
                    it.enabledProtocols = it.supportedProtocols.filter { p -> p == "TLSv1.2" || p == "TLSv1.3" }.toTypedArray()
                    it.startHandshake()
                    val actual = fingerprint(it.session.peerCertificates.first() as X509Certificate)
                    if (!matchesPin(full,actual)) throw SSLPeerUnverifiedException("Unknown PC")
                    full = actual
                    if (!cancelling) checkActive()
                    val headers = "POST $BASE$route HTTP/1.1\r\nHost: "+address.hostAddress+
                        ":$SHARE_PORT\r\nConnection: close\r\nContent-Length: $length\r\n\r\n"
                    val out = it.outputStream.buffered(65536)
                    out.write(headers.toByteArray(Charsets.US_ASCII))
                    body(out)
                    out.flush()
                    return readReply(it.inputStream.buffered())
                }
            }
        }
        val offer = shareOffer(phone,files)
        val reply = JSONObject(String(post("prepare-upload",offer.size.toLong()) { it.write(offer) }, Charsets.UTF_8))
        fun token(value: String) = value.takeIf { it.matches(Regex("[a-fA-F0-9]{64}")) } ?: throw IOException()
        val session = token(reply.getString("sessionId"))
        try {
            val grants = reply.getJSONObject("files")
            files.forEachIndexed { i, file ->
                val grant = token(grants.getString(i.toString()))
                progress(i,0)
                file.open().use { input ->
                    post("upload?sessionId=$session&fileId=$i&token=$grant",file.size) { out ->
                        copyExactly(input,out,file.size) { bytes ->
                            checkActive()
                            progress(i,(bytes * 100 / file.size).toInt())
                        }
                    }
                }
            }
        } catch (e: Exception) {
            // Release unused grants even if the user closed the share screen
            // between files. The cancellation uses the same authenticated PC.
            val interrupted = Thread.interrupted()
            if (context.pin == expected) runCatching { post("cancel?sessionId=$session",0,true) {} }
            if (interrupted) Thread.currentThread().interrupt()
            throw e
        }
        synchronized(context.settings) {
            if (context.pin == expected) context.settings.edit().putString("pin",full)
                .putString("pcAddress",address.hostAddress).apply()
        }
    }
}
