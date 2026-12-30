package dev.winisland.receive

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException

class SenderTest {
    private val pin = "A2".repeat(32)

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
}
