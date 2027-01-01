package dev.winisland.receive

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.IOException

class SenderTest {
    private val pin = "A2".repeat(32)

    @Test fun sharesOnlyStandaloneWebLinksAsUris() {
        for (link in listOf("https://example.org/a?x=1&b=2#top", "HTTP://localhost:8080/path")) {
            val item = sharedText(" $link\n")
            val offer = JSONObject(String(shareOffer(pin,listOf(item)))).getJSONObject("files").getJSONObject("0")
            assertEquals("text/uri-list",offer.getString("fileType"))
            assertEquals(link.toByteArray().size.toLong(),item.size)
            assertEquals(link,String(item.open().readBytes()))
        }
        for (text in listOf("Hello", "see https://example.org", "file:///test", "https://", "https://a\nhttps://b", "https://a@b")) {
            val item = sharedText(text)
            assertEquals("text/plain",item.fileType)
            assertEquals(text,String(item.open().readBytes()))
        }
    }

    @Test fun batchPreservesSizesAndSanitizesWindowsNames() {
        val items = listOf(SharedFile("notes 🌱.txt",0) { error("opened too soon") },
            SharedFile("a:b.png",4_294_967_297L) { error("opened too soon") })
        val offer = JSONObject(String(shareOffer(pin,items)))
        assertEquals(pin,offer.getJSONObject("info").getString("fingerprint"))
        val files = offer.getJSONObject("files")
        assertEquals(2,files.length())
        assertEquals("notes 🌱.txt",files.getJSONObject("0").getString("fileName"))
        assertEquals("a_b.png",files.getJSONObject("1").getString("fileName"))
        assertEquals(4_294_967_297L,files.getJSONObject("1").getLong("size"))
        assertEquals("_NUL.txt",windowsName("NUL.txt",1))
        assertEquals("_desktop.ini",windowsName("desktop.ini",1))
        assertFalse(windowsName("../a\\x.exe",1).contains('/'))
        assertEquals("file-7",windowsName("...",7))
        assertTrue(windowsName("x".repeat(260)+".jpg",1).endsWith(".jpg"))
    }

    @Test fun discoveryRequiresPairedDesktopAndSecurePort() {
        val reply = JSONObject().put("fingerprint",pin).put("port",53319).put("protocol","https")
        assertTrue(desktopReply(reply.toString(),pin))
        assertTrue(desktopReply(reply.toString(),pin.take(16)))
        assertFalse(desktopReply(reply.toString(),"B".repeat(64)))
        assertFalse(desktopReply(reply.put("port",53317).toString(),pin))
        assertFalse(desktopReply(reply.put("port",53319).put("protocol","http").toString(),pin))
        assertFalse(desktopReply("bad",pin))
    }

    @Test fun replyIsBoundedAndFailsOnIncompleteOrRejectedTransfer() {
        fun reply(status: Int, length: Int, body: String) =
            readReply("HTTP/1.1 $status Test\r\nContent-Length: $length\r\n\r\n$body".byteInputStream())
        assertEquals("{}",String(reply(200,2,"{}")))
        assertEquals(0,reply(200,0,"").size)
        assertThrows(IOException::class.java) { reply(200,100,"too short") }
        assertThrows(IOException::class.java) { reply(200,200000,"") }
        assertThrows(ShareProblem::class.java) { reply(409,2,"{}") }
    }

    @Test fun measuringSmallUnknownSizeFilesReusesTheOriginalBytes() {
        val contents = "cloud file".toByteArray()
        var opens = 0
        val file = SharedFileCache(contents.size).measure("small.txt") {
            opens++
            ByteArrayInputStream(contents)
        }
        assertEquals(contents.size.toLong(),file.size)
        assertEquals(1,opens)
        assertArrayEquals(contents,file.open().use { it.readBytes() })
        assertEquals(1,opens)
    }

    @Test fun anOpenDescriptorCanSupplyTheOnlyReadOfAnUnknownSizeFile() {
        var closed = false
        val descriptor = object : ByteArrayInputStream("sample".toByteArray()) {
            override fun close() { closed = true; super.close() }
        }
        val file = SharedFileCache().measure("sample.txt",descriptor) { error("reopened the provider") }
        assertTrue(closed)
        assertEquals(6L,file.size)
        assertEquals("sample",file.open().use { String(it.readBytes()) })
    }

    @Test fun measuringLargeUnknownSizeFilesKeepsMemoryBoundedAndReopensForUpload() {
        val contents = ByteArray(70_000) { (it % 251).toByte() }
        var opens = 0
        val file = SharedFileCache(64 * 1024).measure("large.bin") {
            opens++
            ByteArrayInputStream(contents)
        }
        assertEquals(contents.size.toLong(),file.size)
        assertEquals(1,opens)
        assertArrayEquals(contents,file.open().use { it.readBytes() })
        assertEquals(2,opens)
    }

    @Test fun cacheBudgetIsSharedAndOversizedFilesLeaveRoomForLaterFiles() {
        val cache = SharedFileCache(5)
        val opened = mutableListOf<String>()
        val files = listOf("abc", "123", "de", "f", "").map { content ->
            cache.measure("sample") { opened.add(content); content.byteInputStream() }
        }
        opened.clear()
        assertEquals(listOf("abc", "123", "de", "f", ""),
            files.map { file -> file.open().use { String(it.readBytes()) } })
        assertEquals(listOf("123", "f"),opened)
    }
}
