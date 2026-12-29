package dev.winisland.receive

import android.annotation.SuppressLint
import android.app.*
import android.content.*
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.net.*
import android.os.*
import android.provider.MediaStore
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import android.webkit.MimeTypeMap
import java.io.IOException
import java.io.InputStream
import java.net.Inet4Address
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

internal val Context.settings get() = getSharedPreferences("receiver", Context.MODE_PRIVATE)
internal val Context.pin get() = settings.getString("pin","") ?: ""
internal val Context.enabled get() = settings.getBoolean("enabled",false) && pin.isNotEmpty()

internal fun Context.setReceiving(active: Boolean) {
    val service = Intent(this, ReceiverService::class.java)
    if (active && pin.isNotEmpty()) {
        if (receiver.state.active) return
        settings.edit().putBoolean("enabled",true).remove("state").apply()
        receiver.update(ReceiverState(Phase.STARTING))
        try {
            checkNotNull(startForegroundService(service))
        } catch (e: RuntimeException) {
            android.util.Log.w("WinIsland","Could not start receiver",e)
            receiver.update(ReceiverState(Phase.FAILED))
        }
    } else {
        settings.edit().putBoolean("enabled",false).remove("state").apply()
        receiver.update(ReceiverState(Phase.OFF))
        stopService(service)
    }
}

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_MY_PACKAGE_REPLACED -> {
                Updates.replaced(context)
                if (context.enabled) context.setReceiving(true)
            }
            Intent.ACTION_BOOT_COMPLETED -> if (context.enabled && context.settings.getBoolean("boot",false))
                context.setReceiving(true)
        }
    }
}

class ReceiveTile : TileService() {
    private val render = { drawTile() }
    private val pairing = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
        if (key == "pin") drawTile()
    }

    override fun onStartListening() {
        super.onStartListening()
        receiver.observe(render)
        settings.registerOnSharedPreferenceChangeListener(pairing)
        drawTile()
    }

    override fun onStopListening() {
        receiver.remove(render)
        settings.unregisterOnSharedPreferenceChangeListener(pairing)
        super.onStopListening()
    }

    private fun drawTile() {
        val live = receiver.state
        val paired = pin.isNotEmpty()
        val on = paired && live.active
        val detail = if (paired) live.tileText else "Pair a PC"
        qsTile?.apply {
            state = if (on) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
            icon = Icon.createWithResource(this@ReceiveTile, if (on) R.drawable.ic_receive else R.drawable.ic_receive_off)
            subtitle = detail
            contentDescription = "WinIsland receiving"
            if (Build.VERSION.SDK_INT >= 30) stateDescription = detail
            updateTile()
        }
    }
    @Suppress("DEPRECATION")
    override fun onClick() {
        super.onClick()
        if (isLocked) {
            unlockAndRun { act() }
        } else act()
    }
    // The PendingIntent overload only exists on Android 14 and later.
    @SuppressLint("StartActivityAndCollapseDeprecated")
    @Suppress("DEPRECATION")
    private fun act() {
        if (pin.isNotEmpty()) {
            setReceiving(!receiver.state.active)
            if (receiver.state.phase != Phase.FAILED) return
        }
        // If Android denied the background start, retry from a visible activity.
        val intent = Intent(this,MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (Build.VERSION.SDK_INT >= 34) startActivityAndCollapse(
            PendingIntent.getActivity(this,0,intent,PendingIntent.FLAG_IMMUTABLE))
        else startActivityAndCollapse(intent)
    }
}

class ReceiverService : Service() {
    private val main = Handler(Looper.getMainLooper())
    private val control = Executors.newSingleThreadScheduledExecutor()
    private val cm by lazy { getSystemService(ConnectivityManager::class.java) }
    private val notices by lazy { getSystemService(NotificationManager::class.java) }
    private var endpoint: Endpoint? = null
    private var network: Network? = null
    private var current: WifiLink? = null
    private var blocked = false
    private var registered = false
    @Volatile private var stopped = false
    @Volatile private var generation = 0
    private val alive get() = !stopped && enabled
    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onLinkPropertiesChanged(n: Network, props: LinkProperties) {
            val addr = props.linkAddresses.firstOrNull { it.address is Inet4Address && it.address.isSiteLocalAddress }
            val link = if (addr != null && props.interfaceName != null)
                WifiLink(addr.address as Inet4Address,addr.prefixLength,props.interfaceName!!) else null
            submit {
                if (n != network || link != current) {
                    if (n != network) blocked = false
                    network = n
                    current = link
                    reconnect()
                }
            }
        }
        override fun onBlockedStatusChanged(n: Network, isBlocked: Boolean) = submit {
            if (network == n && blocked != isBlocked) {
                blocked = isBlocked
                reconnect()
            }
        }
        override fun onLost(n: Network) = submit {
            if (network == n) {
                network = null
                blocked = false
                current = null
                reconnect()
            }
        }
    }
    private fun submit(work: () -> Unit) {
        if (!stopped) runCatching { control.execute { if (alive) work() } }
    }

    override fun onBind(i: Intent?): IBinder? = null
    override fun onCreate() {
        super.onCreate()
        notices.createNotificationChannel(NotificationChannel("receiver","Receiving",NotificationManager.IMPORTANCE_LOW))
        notices.createNotificationChannel(NotificationChannel("files","Saved files",NotificationManager.IMPORTANCE_DEFAULT))
    }

    override fun onStartCommand(i: Intent?, flags: Int, startId: Int): Int {
        if (i?.action == "pause" || !enabled) {
            setReceiving(false)
            return START_NOT_STICKY
        }
        if (registered) return START_STICKY
        val state = ReceiverState(Phase.WAITING)
        try {
            startForeground(1,notice(state.title),ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
            receiver.update(state)
            val request = NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build()
            cm.registerNetworkCallback(request,callback)
            registered = true
        } catch (e: RuntimeException) {
            android.util.Log.w("WinIsland","Receiver unavailable",e)
            receiver.update(ReceiverState(Phase.FAILED))
            stopSelf(startId)
            return START_NOT_STICKY
        }
        return START_STICKY
    }

    private fun reconnect() {
        val serial = ++generation
        endpoint?.close()
        endpoint = null
        val link = current
        if (!alive) return
        if (link == null) { publish(Phase.WAITING, serial); return }
        if (blocked) { publish(Phase.BLOCKED, serial); return }
        publish(Phase.STARTING, serial)
        try {
            val server = createEndpoint(link, serial)
            endpoint = server
            val name = server.start()
            if (!alive) { server.close(); return }
            settings.edit().putString("alias",name).apply()
            publish(Phase.READY, serial)
        } catch (e: Exception) {
            android.util.Log.w("WinIsland","Could not start receiver",e)
            retry(serial)
        }
    }

    // Persist the complete pin before issuing upload tokens. This runs off the UI thread.
    @SuppressLint("ApplySharedPref")
    private fun createEndpoint(link: WifiLink, serial: Int): Endpoint {
        return Endpoint(this,link,{ pin }, { info ->
            val fp = org.json.JSONObject(info).getString("fingerprint")
            settings.edit().putString("phone",fp).apply()
            Protocol(info, { peer, alias ->
                synchronized(settings) {
                    if (!alive || generation != serial || !matchesPin(pin,peer)) false
                    else if (pin == peer && settings.getString("pc","") == alias) true
                    else settings.edit().putString("pin",peer).putString("pc",alias).commit()
                }
            }, {
                val volume = Environment.getExternalStorageDirectory()
                val storage = getSystemService(android.os.storage.StorageManager::class.java)
                runCatching { storage.getAllocatableBytes(storage.getUuidForPath(volume)) }
                    .getOrElse { StatFs(volume.absolutePath).availableBytes }
            },
                { item, body, cancelled -> save(item,body,serial) { cancelled() || !alive || serial != generation } })
        }) { submit { if (serial == generation) retry(serial) } }
    }

    private fun retry(serial: Int) {
        endpoint?.close()
        endpoint = null
        if (!alive) return
        publish(Phase.RECONNECTING, serial)
        control.schedule({ if (alive && generation == serial) reconnect() }, 5, TimeUnit.SECONDS)
    }

    private fun openApp(): PendingIntent = PendingIntent.getActivity(this,0,Intent(this,MainActivity::class.java),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)

    private fun notice(state: String, percent: Int? = null): Notification {
        val pause = PendingIntent.getService(this,1,Intent(this,ReceiverService::class.java).setAction("pause"),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val alias = settings.getString("alias","WinIsland")
        return Notification.Builder(this,"receiver").setSmallIcon(R.drawable.ic_receive)
            .setContentTitle(if (percent != null) "Receiving file" else "WinIsland")
            .setContentText(if (state == "Ready") "Ready to receive  ·  $alias" else state)
            .setOnlyAlertOnce(true).setShowWhen(false).setContentIntent(openApp())
            .setOngoing(true).setVisibility(Notification.VISIBILITY_PRIVATE)
            .addAction(Notification.Action.Builder(null,"Pause",pause).build())
            .apply { if (percent != null) setProgress(100,percent,false) }.build()
    }

    private fun publish(phase: Phase, serial: Int, percent: Int? = null) {
        main.post {
            // Ignore callbacks from a paused service or a superseded Wi-Fi link.
            if (!alive || serial != generation) return@post
            val state = ReceiverState(phase, percent)
            receiver.update(state)
            if (notices.areNotificationsEnabled()) notices.notify(1, notice(state.title,percent))
        }
    }

    @SuppressLint("MissingPermission")
    private fun completed(name: String, uri: Uri, mime: String) {
        val action = Intent(Intent.ACTION_VIEW).setDataAndType(uri,mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
        val open = PendingIntent.getActivity(this,2,Intent.createChooser(action,"Open file"),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        if (notices.areNotificationsEnabled()) notices.notify(2, Notification.Builder(this,"files")
            .setSmallIcon(R.drawable.ic_receive).setContentTitle("Saved to Downloads / WinIsland")
            .setContentText(name).setVisibility(Notification.VISIBILITY_PRIVATE).setContentIntent(open)
            .setAutoCancel(true).build())
    }

    private fun save(item: Item, body: InputStream, serial: Int, cancelled: () -> Boolean) {
        val lock = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK,"WinIsland:upload")
        lock.acquire(30 * 60 * 1000L)
        var partial: Uri? = null
        try {
            val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(item.name.substringAfterLast('.', "").lowercase())
                ?: "application/octet-stream"
            val values = ContentValues().apply {
                put(MediaStore.MediaColumns.DISPLAY_NAME,item.name)
                put(MediaStore.MediaColumns.MIME_TYPE,mime)
                put(MediaStore.MediaColumns.RELATIVE_PATH,Environment.DIRECTORY_DOWNLOADS + "/WinIsland/")
                put(MediaStore.MediaColumns.IS_PENDING,1)
            }
            val uri = contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI,values) ?: throw IOException()
            partial = uri
            var last = 0L
            contentResolver.openOutputStream(uri,"w")?.use { out ->
                copyExactly(body,out,item.size) { bytes ->
                    if (cancelled()) throw IOException("Cancelled")
                    val now = SystemClock.elapsedRealtime()
                    if (now - last >= 500) {
                        val pct = (bytes * 100 / item.size).toInt()
                        publish(Phase.RECEIVING,serial,pct)
                        last = now
                    }
                }
            } ?: throw IOException()
            if (cancelled()) throw IOException("Cancelled")
            values.clear()
            values.put(MediaStore.MediaColumns.IS_PENDING,0)
            if (contentResolver.update(uri,values,null,null) != 1) throw IOException()
            partial = null
            val name = runCatching {
                contentResolver.query(uri,arrayOf(MediaStore.MediaColumns.DISPLAY_NAME),null,null,null)
                    ?.use { if (it.moveToFirst()) it.getString(0) else null }
            }.getOrNull() ?: item.name
            settings.edit().putString("last",name).putString("uri",uri.toString())
                .putString("mime",mime).putLong("size",item.size).putLong("time",System.currentTimeMillis()).apply()
            runCatching { completed(name,uri,mime) }
        } finally {
            partial?.let { runCatching { contentResolver.delete(it,null,null) } }
            if (lock.isHeld) lock.release()
            publish(Phase.READY,serial)
        }
    }

    override fun onDestroy() {
        stopped = true
        if (registered) runCatching { cm.unregisterNetworkCallback(callback) }
        control.execute { endpoint?.close() }
        control.shutdown()
        stopForeground(STOP_FOREGROUND_REMOVE)
        if (receiver.state.phase != Phase.FAILED) receiver.update(ReceiverState(Phase.OFF))
        super.onDestroy()
    }
}
