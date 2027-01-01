package dev.winisland.receive

import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.InputStream
import java.io.OutputStream
import java.net.URLDecoder
import java.util.UUID

internal const val PORT = 53318
internal const val DISCOVERY = 53317
internal const val GROUP = "224.0.0.167"
internal const val BASE = "/api/localsend/v2/"
internal data class Item(val name: String, val size: Long, val token: String = UUID.randomUUID().toString())
internal class Rejected(val status: Int, message: String) : Exception(message)
private fun checkRequest(ok: Boolean, status: Int = 400, message: String = "Invalid request") {
    if (!ok) throw Rejected(status, message)
}

internal fun pairingFingerprint(text: String?): String? {
    val value = text?.takeIf { it.startsWith("WINISLAND:1:") }?.substringAfter("WINISLAND:1:")
    return value?.takeIf { it.matches(Regex("[0-9A-F]{64}")) }
}

internal fun matchesPin(pin: String, actual: String): Boolean =
    (pin.length == 16 || pin.length == 64) && actual.matches(Regex("[A-Fa-f0-9]{64}")) &&
        actual.startsWith(pin, ignoreCase = true)

internal fun canDiscover(request: String, pin: String): Boolean = runCatching {
    val json = JSONObject(request)
    json.optBoolean("announce", json.optBoolean("announcement")) &&
        json.optString("protocol") == "https" && matchesPin(pin, json.optString("fingerprint"))
}.getOrDefault(false)

internal fun parseFiles(json: JSONObject): Map<String, Item> {
    checkRequest(json.length() in 1..128, 413, "Choose 1 to 128 files")
    return json.keys().asSequence().associateWith { id ->
        val obj = json.getJSONObject(id)
        val name = obj.getString("fileName")
        val size = obj.get("size").toString().toLongOrNull()
        checkRequest(id.matches(Regex("[0-9]{1,4}")) && obj.getString("id") == id)
        checkRequest(name.isNotBlank() && name == name.trim() && name != "." && name != ".." &&
            name.toByteArray().size <= 240 && name.none { it.isISOControl() || it in "/\\:*?\"<>|\u202a\u202b\u202c\u202d\u202e" },
            400, "Rename the file and try again")
        checkRequest(size != null && size in 0..(1L shl 42), 413, "Invalid file size")
        Item(name, size!!)
    }
}

internal fun copyExactly(input: InputStream, output: OutputStream, size: Long, progress: (Long) -> Unit) {
    val buf = ByteArray(65536)
    var done = 0L
    while (done < size) {
        if (Thread.currentThread().isInterrupted) throw InterruptedException()
        val n = input.read(buf, 0, minOf(buf.size.toLong(), size - done).toInt())
        if (n <= 0) throw EOFException("Transfer interrupted")
        output.write(buf, 0, n)
        done += n
        progress(done)
    }
}

internal data class Request(val route: String, val params: Map<String, String>, val length: Long) {
    companion object {
        fun read(input: InputStream): Request {
            var remaining = 16384
            fun line(): String {
                val bytes = ByteArrayOutputStream()
                while (--remaining >= 0) {
                    val n = input.read()
                    if (n == -1) throw EOFException()
                    if (n == 10) return bytes.toString("US-ASCII").removeSuffix("\r")
                    checkRequest(n in 32..126 || n == 13)
                    bytes.write(n)
                }
                throw Rejected(431, "Request headers too large")
            }
            val first = line().split(" ")
            checkRequest(first.size == 3 && first[2] == "HTTP/1.1" && first[1].startsWith(BASE))
            val endpoint = first[1].removePrefix(BASE)
            val route = endpoint.substringBefore('?')
            checkRequest(first[0] == (if (route == "info") "GET" else "POST"), 405)
            var length: Long? = null
            while (true) {
                val header = line()
                if (header.isEmpty()) break
                checkRequest(':' in header)
                when (header.substringBefore(':').trim().lowercase()) {
                    "transfer-encoding" -> throw Rejected(400, "Length required")
                    "content-length" -> {
                        val value = header.substringAfter(':').trim().toLongOrNull()
                        checkRequest(length == null && value != null && value >= 0)
                        length = value
                    }
                }
            }
            checkRequest(length != null || route == "info", 411)
            val query = endpoint.substringAfter('?', "")
            val params = if (query.isEmpty()) emptyMap() else query.split('&').associate {
                it.substringBefore('=') to URLDecoder.decode(it.substringAfter('='), "UTF-8")
            }
            return Request(route, params, length ?: 0)
        }
    }
}

// Capture the destination once per offer. Every upload in the same batch
// must land together, even if the user picks a new folder in the meantime.
internal class Destination(val available: Long, val release: () -> Unit,
                           val save: (Item, InputStream, () -> Boolean) -> Unit)

internal class Protocol(
    private val info: String,
    private val confirm: (String, String) -> Boolean,
    private val destination: (Long) -> Destination,
    private val now: () -> Long = { System.nanoTime() / 1_000_000 }
) {
    private class Batch(val peer: String, val files: MutableMap<String, Item>, var touched: Long,
                        val target: Destination) {
        val id = UUID.randomUUID().toString()
        var busy = false
        @Volatile var cancelled = false
    }
    private var batch: Batch? = null
    private var closed = false

    // Called under the protocol lock. In-flight writes keep their grant
    // through cleanup, even if the sender cancels or the link goes away.
    private fun finish() {
        val b = batch ?: return
        b.cancelled = true
        if (!b.busy) {
            batch = null
            b.target.release()
        }
    }

    @Synchronized fun close() {
        closed = true
        finish()
    }

    @Synchronized private fun prepare(peer: String, json: JSONObject): String {
        checkRequest(!closed, 503, "Receiver stopped")
        val sender = json.getJSONObject("info")
        checkRequest(peer.equals(sender.getString("fingerprint"), true), 403, "PC identity mismatch")
        val files = parseFiles(json.getJSONObject("files"))
        checkRequest(batch?.busy != true, 409, "Receiving another file")
        val required = files.values.sumOf { it.size } + 8_388_608
        val target = destination(required)
        try {
            checkRequest(required <= target.available, 507, "Phone storage is full")
            checkRequest(confirm(peer, sender.optString("alias").take(48)), 403, "PC is not paired")
            val next = Batch(peer, files.toMutableMap(), now(), target)
            val reply = JSONObject().put("sessionId", next.id)
                .put("files", JSONObject(files.mapValues { it.value.token })).toString()
            finish()
            batch = next
            return reply
        } catch (e: Exception) {
            target.release()
            throw e
        }
    }

    private fun upload(peer: String, request: Request, body: InputStream): String {
        val id = request.params["fileId"]
        val b: Batch
        val item: Item
        synchronized(this) {
            b = batch ?: throw Rejected(404, "No pending transfer")
            checkRequest(peer == b.peer && request.params["sessionId"] == b.id, 403)
            checkRequest(!b.busy, 409, "Phone is busy")
            if (now() - b.touched > 120000) {
                finish()
                throw Rejected(408, "Transfer expired")
            }
            item = b.files[id] ?: throw Rejected(404, "No pending file")
            checkRequest(item.token == request.params["token"], 403)
            checkRequest(item.size == request.length, 400, "File size changed")
            b.busy = true
            b.files.remove(id)
        }
        try {
            b.target.save(item, body) { b.cancelled }
        } catch (e: Exception) {
            b.cancelled = true
            throw e
        } finally {
            synchronized(this) {
                b.busy = false
                b.touched = now()
                if (b.files.isEmpty() || b.cancelled) finish()
            }
        }
        return "{}"
    }

    fun respond(peer: String, input: BufferedInputStream): String {
        val request = Request.read(input)
        return when (request.route) {
            "info" -> info
            "prepare-upload" -> {
                checkRequest(request.length in 1..262144, 413)
                val data = ByteArrayOutputStream()
                copyExactly(input, data, request.length) {}
                prepare(peer, JSONObject(data.toString("UTF-8")))
            }
            "upload" -> upload(peer, request, input)
            "cancel" -> synchronized(this) {
                val b = batch ?: throw Rejected(404, "No pending transfer")
                checkRequest(b.id == request.params["sessionId"] && b.peer == peer, 403)
                finish()
                "{}"
            }
            else -> throw Rejected(404, "Unknown endpoint")
        }
    }
}
