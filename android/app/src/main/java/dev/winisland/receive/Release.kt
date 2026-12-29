package dev.winisland.receive

import org.json.JSONObject
import java.io.InputStream
import java.io.OutputStream
import java.security.MessageDigest

private val stable = Regex("""v(0|[1-9]\d{0,3})\.(0|[1-9]\d{0,2})\.(0|[1-9]\d{0,2})""")
private const val APK = "WinIsland-Receiver.apk"
internal const val LATEST = "https://api.github.com/repos/mehrab3d/WinIsland/releases/latest"

internal data class Release(val tag: String, val code: Long, val size: Long, val sha256: String) {
    val url get() = "https://github.com/mehrab3d/WinIsland/releases/download/$tag/$APK"

    companion object {
        fun newer(json: String, installedCode: Long): Release? {
            val release = JSONObject(json)
            if (release.getBoolean("draft") || release.getBoolean("prerelease")) return null
            val tag = release.getString("tag_name")
            val (major, minor, patch) = requireNotNull(stable.matchEntire(tag)).destructured
            require(major.toInt() <= 2099)
            val code = major.toLong() * 1_000_000 + minor.toLong() * 1_000 + patch.toLong()
            if (code <= installedCode) return null
            val assets = release.getJSONArray("assets")
            val asset = (0 until assets.length()).map { assets.getJSONObject(it) }
                .single { it.getString("name") == APK && it.getString("state") == "uploaded" }
            val size = asset.getLong("size")
            require(size in 1..64L * 1024 * 1024)
            val digest = asset.getString("digest")
            require(digest.matches(Regex("sha256:[a-fA-F0-9]{64}")))
            return Release(tag, code, size, digest.substringAfter(':'))
        }
    }

    fun copyVerified(input: InputStream, output: OutputStream) {
        val hash = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(65536)
        var remaining = size
        while (remaining > 0) {
            val n = input.read(buffer, 0, minOf(remaining, buffer.size.toLong()).toInt())
            require(n > 0)
            output.write(buffer, 0, n)
            hash.update(buffer, 0, n)
            remaining -= n
        }
        require(input.read() == -1)
        val actual = hash.digest().joinToString("") { "%02x".format(it) }
        require(actual.equals(sha256, ignoreCase = true))
    }
}
