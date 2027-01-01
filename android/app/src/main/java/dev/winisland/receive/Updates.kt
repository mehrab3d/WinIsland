package dev.winisland.receive

import android.annotation.SuppressLint
import android.app.*
import android.app.job.*
import android.content.*
import android.content.pm.PackageManager
import android.os.Handler
import android.os.Looper
import androidx.core.content.FileProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.net.URL
import java.util.concurrent.Executors
import java.util.concurrent.Future
import javax.net.ssl.HttpsURLConnection

private const val JOB = 301
private const val DAY = 86_400_000L
private const val NOTICE = 3
private const val CHANNEL = "updates"
internal const val REVIEW = "dev.winisland.receive.REVIEW_UPDATE"

@Suppress("DEPRECATION")
internal val Context.installed get() = packageManager.getPackageInfo(packageName, PackageManager.GET_SIGNING_CERTIFICATES)
internal val Context.automatic get() = settings.getBoolean("autoUpdates", true)

// Foreground checks catch new releases between daily jobs. A failed request
// may retry sooner, without making a new request for every share or resume.
internal fun updateDue(enabled: Boolean, now: Long, checked: Long, attempted: Long): Boolean {
    val current = checked > 0 && now - checked in 0 until 6 * 3_600_000L
    val retryDelay = attempted > 0 && now - attempted in 0 until 15 * 60_000L
    return enabled && !current && !retryDelay
}

internal fun shouldPromptForUpdate(tag: String?, automatic: Boolean, shown: String?,
                                   foreground: Boolean, busy: Boolean): Boolean =
    automatic && foreground && !busy && !tag.isNullOrBlank() && tag != shown

internal object Updates {
    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())

    private fun <T> request(url: String, body: (InputStream) -> T): T {
        val connection = URL(url).openConnection() as HttpsURLConnection
        return try {
            connection.connectTimeout = 10000
            connection.readTimeout = 20000
            connection.instanceFollowRedirects = url != LATEST
            connection.useCaches = false
            connection.setRequestProperty("User-Agent", "WinIsland-Receiver")
            check(connection.responseCode == 200 && connection.url.protocol == "https")
            connection.inputStream.use(body)
        } finally {
            connection.disconnect()
        }
    }

    private fun checkLatest(context: Context): Release? {
        val release = request(LATEST) { input ->
            val bytes = ByteArrayOutputStream()
            val buffer = ByteArray(8192)
            while (true) {
                val n = input.read(buffer)
                if (n < 0) break
                require(bytes.size() + n <= 512 * 1024)
                bytes.write(buffer, 0, n)
            }
            Release.newer(bytes.toString("UTF-8"), context.installed.longVersionCode)
        }
        context.settings.edit().putLong("checked", System.currentTimeMillis())
            .putString("available", release?.tag).apply()
        if (release == null) context.getSystemService(NotificationManager::class.java).cancel(NOTICE)
        return release
    }

    fun manual(context: Context, done: (Result<Release?>) -> Unit) {
        val app = context.applicationContext
        worker.execute {
            val result = runCatching { checkLatest(app) }
            main.post { done(result) }
        }
    }

    // The daily job also works when receiving is paused. Opening the app catches
    // up after Android has deferred a job, without rechecking on every resume.
    fun schedule(context: Context) {
        val app = context.applicationContext
        val jobs = app.getSystemService(JobScheduler::class.java)
        if (!app.automatic) {
            jobs.cancel(JOB)
            app.getSystemService(NotificationManager::class.java).cancel(NOTICE)
            return
        }
        if (jobs.getPendingJob(JOB) == null) {
            jobs.schedule(JobInfo.Builder(JOB, ComponentName(app, UpdateJob::class.java))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .setPersisted(true).setPeriodic(DAY).build())
        }
        background(app)
    }

    fun background(app: Context, finished: (Boolean) -> Unit = {}): Future<*> = worker.submit {
        val result = runCatching {
            val now = System.currentTimeMillis()
            if (updateDue(app.automatic, now, app.settings.getLong("checked", 0),
                    app.settings.getLong("updateAttempt", 0))) {
                app.settings.edit().putLong("updateAttempt", now).apply()
                checkLatest(app)
            }
            // A previous check may have finished before notification permission was granted.
            if (app.automatic && !Thread.currentThread().isInterrupted) {
                app.settings.getString("available", null)?.let { notifyUpdate(app, it) }
            }
        }
        main.post { finished(result.isFailure) }
    }

    @SuppressLint("MissingPermission")
    private fun notifyUpdate(app: Context, tag: String) {
        val notices = app.getSystemService(NotificationManager::class.java)
        if (!notices.areNotificationsEnabled() || app.settings.getString("notified", null) == tag) return
        notices.createNotificationChannel(NotificationChannel(CHANNEL, "App updates", NotificationManager.IMPORTANCE_DEFAULT))
        if (notices.getNotificationChannel(CHANNEL)?.importance == NotificationManager.IMPORTANCE_NONE) return
        val review = PendingIntent.getActivity(app, NOTICE, Intent(app, MainActivity::class.java)
            .setAction(REVIEW), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        notices.notify(NOTICE, Notification.Builder(app, CHANNEL).setSmallIcon(R.drawable.ic_receive)
            .setContentTitle("WinIsland update available")
            .setContentText("Version $tag is ready. Tap to update WinIsland.")
            .setContentIntent(review).setAutoCancel(true).build())
        app.settings.edit().putString("notified", tag).apply()
    }

    @Suppress("DEPRECATION")
    fun download(context: Context, release: Release, done: (Result<Intent>) -> Unit) {
        val app = context.applicationContext
        worker.execute {
            val dir = File(app.cacheDir, "updates")
            val apk = File(dir, "${release.tag}.apk")
            val result = runCatching {
                check(dir.isDirectory || dir.mkdirs())
                if (!apk.exists() || !runCatching {
                    apk.inputStream().use { release.copyVerified(it, Discard) }
                }.isSuccess) {
                    val temp = File.createTempFile("update", ".part", dir)
                    try {
                        request(release.url) { input -> temp.outputStream().use { release.copyVerified(input, it) } }
                        check(temp.renameTo(apk))
                    } finally {
                        temp.delete()
                    }
                }
                val current = app.installed
                val candidate = requireNotNull(app.packageManager.getPackageArchiveInfo(
                    apk.absolutePath, PackageManager.GET_SIGNING_CERTIFICATES))
                check(candidate.packageName == app.packageName && candidate.longVersionCode == release.code &&
                    candidate.longVersionCode > current.longVersionCode && candidate.versionName == release.tag.drop(1))
                val signers = requireNotNull(current.signingInfo).apkContentsSigners
                check(signers.size == 1 && signers.contentEquals(requireNotNull(candidate.signingInfo).apkContentsSigners))
                val uri = FileProvider.getUriForFile(app, app.packageName + ".updates", apk)
                Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive")
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            }
            if (result.isFailure) apk.delete()
            main.post { done(result) }
        }
    }

    private object Discard : java.io.OutputStream() {
        override fun write(b: Int) {}
        override fun write(b: ByteArray, off: Int, len: Int) {}
    }

    fun replaced(context: Context) {
        context.settings.edit().remove("available").remove("checked").remove("updateAttempt").remove("notified").apply()
        context.getSystemService(NotificationManager::class.java).cancel(NOTICE)
        File(context.cacheDir, "updates").listFiles()?.forEach { it.delete() }
        schedule(context)
    }
}

class UpdateJob : JobService() {
    private var pending: Future<*>? = null

    override fun onStartJob(params: JobParameters): Boolean {
        pending = Updates.background(applicationContext) { retry ->
            if (pending != null) jobFinished(params, retry)
            pending = null
        }
        return true
    }

    override fun onStopJob(params: JobParameters): Boolean {
        pending?.cancel(true)
        pending = null
        return true
    }
}
