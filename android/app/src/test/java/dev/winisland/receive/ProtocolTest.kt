package dev.winisland.receive

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.IOException

class ProtocolTest {
    private val fp = "AB01".repeat(16)
    private val saved = ByteArrayOutputStream()
    private var millis = 0L
    private var folder = saved
    private var free = 1L shl 34
    private var released = 0
    private var required = 0L
    private val protocol = Protocol("{}", { peer,_ -> peer == fp }, { bytes ->
        required = bytes
        val target = folder
        Destination(free, { released++ }) { item, body, _ -> copyExactly(body, target, item.size) {} }
    }, { millis })

    private fun post(route: String, data: String, length: Int = data.toByteArray().size, peer: String = fp): JSONObject {
        val text = "POST /api/localsend/v2/$route HTTP/1.1\r\nContent-Length: $length\r\n\r\n$data"
        return JSONObject(protocol.respond(peer,text.byteInputStream().buffered()))
    }
    private fun prepare(name: String = "notes.txt", size: Int = 3, claimed: String = fp): JSONObject {
        val info = JSONObject().put("fingerprint",claimed)
        val file = JSONObject().put("id","0").put("size",size).put("fileName",name)
        return post("prepare-upload",JSONObject().put("info",info).put("files",JSONObject().put("0",file)).toString())
    }
    private fun route(obj: JSONObject): String =
        "upload?sessionId=" + obj.getString("sessionId") + "&fileId=0&token=" + obj.getJSONObject("files").getString("0")

    @Test fun pins() {
        assertTrue(matchesPin(fp.take(16),fp.lowercase()))
        assertFalse(matchesPin("",fp))
        assertFalse(matchesPin(fp.take(16),fp.take(16)))
        assertFalse(matchesPin(fp,fp.dropLast(1)+"F"))
        assertFalse(matchesPin("0000",fp))
    }
    @Test fun discoveryMatchesOnlyDesktopAnnouncements() {
        val info = JSONObject().put("fingerprint",fp).put("protocol","https").put("announce",true)
        assertTrue(canDiscover(info.toString(),fp.take(16)))
        assertFalse(canDiscover(info.toString(),"A".repeat(16)))
        assertFalse(canDiscover(info.put("announce",false).toString(),fp))
        assertFalse(canDiscover("junk",fp))
    }
    @Test fun savesUnicodeAndConsumesToken() {
        val path = route(prepare("α β.txt"))
        post(path,"abc")
        assertEquals("abc",saved.toString())
        assertThrows(Rejected::class.java) { post(path,"abc") }
    }
    @Test fun changingFolderAffectsOnlyTheNextBatch() {
        val files = JSONObject()
        for (id in listOf("0","1")) files.put(id, JSONObject().put("id",id)
            .put("size",3).put("fileName","notes.txt"))
        val response = post("prepare-upload",JSONObject().put("info",JSONObject().put("fingerprint",fp))
            .put("files",files).toString())
        assertEquals(8_388_608L + 6,required)
        post(route(response),"one")
        assertEquals(0,released)
        folder = ByteArrayOutputStream()
        post("upload?sessionId=" + response.getString("sessionId") + "&fileId=1&token=" +
            response.getJSONObject("files").getString("1"),"two")
        assertEquals(1,released)
        post(route(prepare()),"new")
        assertEquals(2,released)
        assertEquals("onetwo",saved.toString())
        assertEquals("new",folder.toString())
    }
    @Test fun storageOnlyQueriesReclaimableSpaceWhenNecessary() {
        var queries = 0
        val allocatable = { queries++; 30L }
        assertEquals(20L,availableForBatch(19,20,allocatable))
        assertEquals(20L,availableForBatch(20,20,allocatable))
        assertEquals(0,queries)
        assertEquals(30L,availableForBatch(21,20,allocatable))
        assertEquals(1,queries)
        assertEquals(20L,availableForBatch(21,20) { throw IOException() })
    }
    @Test fun storageCheckUsesTheSelectedDestination() {
        free = 8_388_608L
        assertEquals(507, assertThrows(Rejected::class.java) { prepare() }.status)
        assertEquals(1,released)
        free += 3
        post(route(prepare()),"abc")
        assertEquals("abc",saved.toString())
    }
    @Test fun rejectsPathsAndNegativeSizes() {
        for (bad in listOf("../x","..","a/b","a\\b","A\u0000B","","\u202etest","x".repeat(241))) {
            assertThrows(Rejected::class.java) { prepare(bad) }
        }
        assertThrows(Rejected::class.java) { prepare(size = -1) }
    }
    @Test fun rejectsInvalidSessionOrIdentity() {
        assertThrows(Rejected::class.java) { prepare(claimed="B".repeat(64)) }
        val path = route(prepare())
        assertThrows(Rejected::class.java) { post(path,"abc",peer="C".repeat(64)) }
        assertThrows(Rejected::class.java) { post(path + "X","abc") }
        assertThrows(Rejected::class.java) { post(path,"ab") }
        assertEquals(0,saved.size())
    }
    @Test fun rejectsPartialAndExpiredTransfers() {
        val path = route(prepare())
        assertThrows(EOFException::class.java) { post(path,"ab",3) }
        assertThrows(Rejected::class.java) { post(path,"abc") }
        val next = route(prepare())
        millis = 120001
        assertThrows(Rejected::class.java) { post(next,"abc") }
        assertEquals(2,released)
    }
    @Test fun releasesReplacedAndDisconnectedBatchesOnce() {
        prepare()
        prepare()
        assertEquals(1,released)
        protocol.close()
        protocol.close()
        assertEquals(2,released)
        assertEquals(503,assertThrows(Rejected::class.java) { prepare() }.status)
    }
    @Test fun cancelRemovesBatch() {
        val response = prepare()
        post("cancel?sessionId="+response.getString("sessionId"),"")
        assertEquals(1,released)
        assertThrows(Rejected::class.java) { post(route(response),"abc") }
    }
    @Test fun zeroBytes() {
        post(route(prepare(size=0)),"")
        assertEquals(0,saved.size())
    }
    @Test fun refusesAmbiguousFraming() {
        for (header in listOf("Transfer-Encoding: chunked","Content-Length: 3","Content-Length: -1")) {
            val text = "POST /api/localsend/v2/upload HTTP/1.1\r\n$header\r\nContent-Length: 3\r\n\r\nabc"
            assertThrows(Rejected::class.java) { Request.read(text.byteInputStream()) }
        }
    }
}
