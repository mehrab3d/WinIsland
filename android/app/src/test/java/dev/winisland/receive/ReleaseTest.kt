package dev.winisland.receive

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.io.ByteArrayOutputStream

class ReleaseTest {
    private val digest = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    private val sample = """{"draft":false,"prerelease":false,"tag_name":"v0.10.1",
        "assets":[{"name":"WinIsland-Setup.exe","state":"uploaded"},
        {"name":"WinIsland-Receiver.apk","state":"uploaded","size":3,"digest":"$digest"}]}"""

    @Test fun automaticChecksRespectOptOutFreshnessRetryAndClockChanges() {
        val hour = 3_600_000L
        val now = 48 * hour
        assertFalse(updateDue(false, now, 0, 0))
        assertTrue(updateDue(true, now, 0, 0))
        assertFalse(updateDue(true, now, now - 6 * hour + 1, 0))
        assertTrue(updateDue(true, now, now - 6 * hour, 0))
        assertFalse(updateDue(true, now, 0, now - 60_000L))
        assertTrue(updateDue(true, now, 0, now - 15 * 60_000L))
        assertTrue(updateDue(true, now, now + hour, now + hour))
    }

    @Test fun promptOnlyOncePerOpeningAndOnlyWhenReady() {
        val tag = "v0.10.1"
        assertTrue(shouldPromptForUpdate(tag, true, null, true, false))
        assertTrue(shouldPromptForUpdate(tag, true, "v0.10.0", true, false))
        assertFalse(shouldPromptForUpdate(tag, true, tag, true, false))
        assertFalse(shouldPromptForUpdate(tag, false, null, true, false))
        assertFalse(shouldPromptForUpdate(null, true, null, true, false))
        assertFalse(shouldPromptForUpdate(tag, true, null, false, false))
        assertFalse(shouldPromptForUpdate(tag, true, null, true, true))
    }

    @Test fun stableVersionsOnly() {
        val update = Release.newer(sample, 9999)!!
        assertEquals(10001L, update.code)
        assertEquals("https://github.com/mehrab3d/WinIsland/releases/download/v0.10.1/WinIsland-Receiver.apk", update.url)
        assertNull(Release.newer(sample, 10001))
        assertNull(Release.newer(sample, 10002))
        for (key in listOf("draft", "prerelease")) {
            assertNull(Release.newer(JSONObject(sample).put(key, true).toString(), 1))
        }
    }

    @Test fun unsafeReleases() {
        for (tag in listOf("v01.2.3", "v1.2.3/other", "v2.1.1-beta", "v2.3", "v1.1000.0", "v2100.0.0")) {
            assertThrows(IllegalArgumentException::class.java) { Release.newer(sample.replace("v0.10.1",tag), 1) }
        }
        for ((key, value) in listOf("name" to "other.apk", "state" to "new",
            "size" to -1, "size" to 67108865, "digest" to "sha256:bad")) {
            val json = JSONObject(sample)
            json.getJSONArray("assets").getJSONObject(1).put(key,value)
            assertThrows(Exception::class.java) { Release.newer(json.toString(), 1) }
        }
    }

    @Test fun downloadsMustMatchSizeAndHash() {
        val update = Release.newer(sample,1)!!
        val output = ByteArrayOutputStream()
        update.copyVerified("abc".byteInputStream(), output)
        assertEquals("abc",output.toString())
        for (data in listOf("a", "abcd", "abd")) {
            assertThrows(IllegalArgumentException::class.java) {
                update.copyVerified(data.byteInputStream(), ByteArrayOutputStream())
            }
        }
    }

    @Test fun scanOnlyAcceptsCompleteWinIslandFingerprints() {
        val pin = "AB01".repeat(16)
        assertEquals(pin, pairingFingerprint("WINISLAND:1:$pin"))
        for (text in listOf(null, pin, "https://example.com", "WINISLAND:1:" + pin.take(16),
            "WINISLAND:2:$pin", "WINISLAND:1:$pin ", "WINISLAND:1:" + "G".repeat(64))) {
            assertNull(pairingFingerprint(text))
        }
    }
}
