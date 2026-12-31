package dev.winisland.receive

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import org.json.JSONObject
import java.io.Closeable
import java.io.IOException
import java.net.*
import java.security.*
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.security.spec.ECGenParameterSpec
import java.util.Date
import java.util.concurrent.*
import javax.net.ssl.*
import javax.security.auth.x500.X500Principal
import kotlin.concurrent.thread

private const val KEY = "winisland-receiver-tls-v2"

internal fun fingerprint(cert: X509Certificate): String =
    MessageDigest.getInstance("SHA-256").digest(cert.encoded).joinToString("") { "%02X".format(it) }

internal object PhoneIdentity {
    @Synchronized fun load(): KeyStore.PrivateKeyEntry {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        if (!store.containsAlias(KEY)) {
            val t = System.currentTimeMillis()
            val spec = KeyGenParameterSpec.Builder(KEY, KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY)
                .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                // Conscrypt passes the already-hashed handshake to AndroidKeyStore for signing.
                .setDigests(KeyProperties.DIGEST_NONE, KeyProperties.DIGEST_SHA256)
                .setCertificateSubject(X500Principal("CN=WinIsland Phone"))
                .setCertificateNotBefore(Date(t - 86_400_000L))
                .setCertificateNotAfter(Date(t + 315_360_000_000L))
                .build()
            KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore").apply {
                initialize(spec)
                generateKeyPair()
            }
        }
        return store.getEntry(KEY, null) as KeyStore.PrivateKeyEntry
    }
}

internal class Keys(val entry: KeyStore.PrivateKeyEntry) : X509ExtendedKeyManager() {
    override fun getPrivateKey(alias: String?) = if (alias == KEY) entry.privateKey else null
    override fun getCertificateChain(alias: String?) =
        if (alias == KEY) arrayOf(entry.certificate as X509Certificate) else null
    override fun chooseServerAlias(type: String?, issuers: Array<out Principal>?, socket: Socket?) =
        if (type == "EC") KEY else null
    override fun chooseEngineServerAlias(type: String?, issuers: Array<out Principal>?, engine: SSLEngine?) =
        chooseServerAlias(type, issuers, null)
    override fun getServerAliases(type: String?, issuers: Array<out Principal>?) =
        if (type == "EC") arrayOf(KEY) else null
    override fun chooseClientAlias(types: Array<out String>?, issuers: Array<out Principal>?, socket: Socket?) =
        if (types?.contains("EC") == true) KEY else null
    override fun getClientAliases(type: String?, issuers: Array<out Principal>?) = getServerAliases(type, issuers)
}

// Private, self-signed desktop identities have no system CA. Check their DER pin here
// and check the negotiated session peer again, including on resumed sessions.
@android.annotation.SuppressLint("CustomX509TrustManager")
internal class PairedPc(private val pin: () -> String) : X509TrustManager {
    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    override fun checkClientTrusted(chain: Array<out X509Certificate>?, type: String?) {
        val leaf = chain?.firstOrNull() ?: throw CertificateException("No client certificate")
        if (!matchesPin(pin(), fingerprint(leaf))) throw CertificateException("Unknown PC")
    }
    override fun checkServerTrusted(chain: Array<out X509Certificate>?, type: String?) {
        val leaf = chain?.firstOrNull() ?: throw CertificateException("No PC certificate")
        if (!matchesPin(pin(), fingerprint(leaf))) throw CertificateException("Unknown PC")
    }
}

internal data class WifiLink(val ip: Inet4Address, val prefix: Int, val device: String) {
    fun allows(address: InetAddress): Boolean {
        if (address !is Inet4Address || !address.isSiteLocalAddress || prefix !in 1..32) return false
        val a = address.address
        val b = ip.address
        for (i in 0 until prefix) {
            val mask = 128 shr (i % 8)
            if (((a[i/8].toInt() xor b[i/8].toInt()) and mask) != 0) return false
        }
        return true
    }
}

internal class Endpoint(
    private val context: Context, private val link: WifiLink,
    private val pin: () -> String, private val protocol: (String) -> Protocol,
    private val failed: () -> Unit
) : Closeable {
    private val lock = context.applicationContext.getSystemService(WifiManager::class.java)
        .createMulticastLock("WinIsland:discovery").apply { setReferenceCounted(false) }
    private val clients = ConcurrentHashMap.newKeySet<SSLSocket>()
    private val workers = ThreadPoolExecutor(0, 4, 30, TimeUnit.SECONDS, SynchronousQueue())
    private val udp = MulticastSocket(null)
    private lateinit var tls: SSLServerSocket
    @Volatile private var closed = false
    private lateinit var service: Protocol

    fun start(): String {
        val entry = PhoneIdentity.load()
        val fp = fingerprint(entry.certificate as X509Certificate)
        val alias = "Island " + fp.take(6)
        val info = JSONObject().put("alias",alias).put("version","2.0").put("deviceType","mobile")
            .put("deviceModel", Build.MODEL).put("fingerprint",fp).put("protocol","https")
            .put("port",PORT).put("download",false).put("announce",false).toString()
        service = protocol(info)
        val ssl = SSLContext.getInstance("TLS")
        ssl.init(arrayOf(Keys(entry)), arrayOf(PairedPc(pin)), SecureRandom())
        tls = (ssl.serverSocketFactory.createServerSocket() as SSLServerSocket).apply {
            reuseAddress = true
            needClientAuth = true
            enabledProtocols = supportedProtocols.filter { it == "TLSv1.2" || it == "TLSv1.3" }.toTypedArray()
            bind(InetSocketAddress(link.ip, PORT), 6)
        }
        val iface = NetworkInterface.getByName(link.device) ?: throw IOException("Wi-Fi changed")
        val group = InetSocketAddress(GROUP, DISCOVERY)
        lock.acquire()
        udp.reuseAddress = true
        udp.bind(InetSocketAddress(DISCOVERY))
        udp.networkInterface = iface
        udp.timeToLive = 1
        udp.joinGroup(group, iface)
        listen("Island discovery") {
            val packet = DatagramPacket(ByteArray(4096),4096)
            val data = info.toByteArray()
            while (!closed) {
                packet.length = packet.data.size
                udp.receive(packet)
                if (!link.allows(packet.address)) continue
                if (!canDiscover(String(packet.data, 0, packet.length, Charsets.UTF_8), pin())) continue
                // Direct response also works if the desktop had to bind an ephemeral port.
                runCatching { udp.send(DatagramPacket(data, data.size, packet.address, packet.port)) }
            }
        }
        listen("Island receive") {
            while (!closed) {
                val socket = tls.accept() as SSLSocket
                if (closed || !link.allows(socket.inetAddress)) {
                    socket.close()
                    continue
                }
                clients.add(socket)
                try {
                    workers.execute {
                        try {
                            socket.use { handle(it) }
                        } catch (_: Exception) {
                            // A failed handshake or disconnected client only ends this request.
                        } finally { clients.remove(socket) }
                    }
                } catch (_: RejectedExecutionException) {
                    clients.remove(socket)
                    socket.close()
                }
            }
        }
        return alias
    }

    private fun listen(name: String, work: () -> Unit) = thread(name = name) {
        try { work() } catch (_: Exception) { if (!closed) failed() }
    }

    private fun handle(socket: SSLSocket) {
        socket.soTimeout = 8000
        socket.startHandshake()
        val peer = fingerprint(socket.session.peerCertificates[0] as X509Certificate)
        if (!matchesPin(pin(), peer) || closed) return
        if (context.settings.getString("pcAddress", null) != socket.inetAddress.hostAddress)
            context.settings.edit().putString("pcAddress", socket.inetAddress.hostAddress).apply()
        socket.soTimeout = 25000
        var status = 200
        val text = try {
            service.respond(peer, socket.inputStream.buffered())
        } catch (e: Rejected) {
            status = e.status
            JSONObject().put("message", e.message).toString()
        } catch (e: IOException) {
            status = 500
            """{"message":"Storage or connection error"}"""
        } catch (_: Exception) {
            status = 400
            """{"message":"Request could not be processed"}"""
        }
        val bytes = text.toByteArray()
        val reason = if (status == 200) "OK" else "Error"
        val head = "HTTP/1.1 $status $reason\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: " + bytes.size + "\r\n\r\n"
        socket.outputStream.apply { write(head.toByteArray()); write(bytes); flush() }
    }

    override fun close() {
        closed = true
        udp.close()
        if (::tls.isInitialized) runCatching { tls.close() }
        workers.shutdownNow()
        clients.forEach { runCatching { it.close() } }
        if (::service.isInitialized) service.close()
        if (lock.isHeld) lock.release()
    }
}
