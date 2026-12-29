package fr.nova.novacast

import org.junit.Assert.*
import org.junit.Test

class LogicTest {
    @Test fun volumeKeysFollowTheLocalAudioSession() {
        val ui = UiState(link = Link.Connected)
        assertTrue(ui.controlsReceiverVolume())
        assertFalse(ui.copy(sharing = true).controlsReceiverVolume())
        assertFalse(ui.copy(soundHere = true).controlsReceiverVolume())
        assertFalse(ui.copy(link = Link.Offline).controlsReceiverVolume())
        assertFalse(ui.copy(cast = CastState(power = PowerMode.Light)).controlsReceiverVolume())
        assertTrue(ui.copy(cast = CastState(playback = Playback.Casting)).controlsReceiverVolume())
    }

    @Test fun magicPacketHasTheRightShape() {
        val p = magicPacket("00:24:8c:b3:91:29")
        assertEquals(102, p.size)
        assertTrue(p.take(6).all { it == 0xFF.toByte() })
        val mac = listOf(0x00, 0x24, 0x8c, 0xb3, 0x91, 0x29).map { it.toByte() }
        for (i in 0 until 16) assertEquals(mac, p.slice(6 + i * 6 until 12 + i * 6))
        assertThrows(IllegalArgumentException::class.java) { magicPacket("00:24") }
    }

    @Test fun linkIsFoundInsideSharedText() {
        assertEquals("https://youtu.be/abc?si=x", extractUrl("Super vidéo https://youtu.be/abc?si=x"))
        assertEquals("https://a.fr/v.mp4", extractUrl("(voir https://a.fr/v.mp4)."))
        assertNull(extractUrl("rien ici"))
        assertNull(extractUrl(null))
    }

    @Test fun youTubeHosts() {
        assertTrue(isYouTube("https://m.youtube.com/watch?v=1"))
        assertTrue(isYouTube("https://youtu.be/1"))
        assertFalse(isYouTube("https://notyoutube.com/1"))
        assertFalse(isYouTube("https://a.fr/youtube.com"))
    }

    @Test fun stateIsParsed() {
        val s = parseState("""{"power":"light","playback":"paused","title":null,"url":"https://a","position":12.0,"duration":null,
            "live":false,"volume":40,"queue":[{"id":3,"url":"https://b","title":null},{"id":4,"url":"u","title":"T"}],"error":null}""")
        assertEquals(CastState(PowerMode.Light, Playback.Paused, "https://a", 12.0, null, false, 40, listOf(QueueItem(3, "https://b"), QueueItem(4, "T")), null), s)
    }

    @Test fun partyIsParsed() {
        val s = parseState("""{"power":"active","playback":"idle","title":null,"url":null,"position":0,"duration":null,"live":false,"volume":40,
            "queue":[{"id":3,"url":"u","title":"T","by":""},{"id":4,"url":"u","title":"T","by":null}],"error":null,"sound":["PC"],"party":{"url":"http://a/fete/x","qr":true},"wifi":"Maison"}""")
        assertEquals(Party("http://a/fete/x", true), s.party)
        assertEquals(listOf("", null), s.queue.map { it.by })
        assertEquals("Maison", s.wifi)
        assertEquals(listOf("PC"), s.sound)
        assertEquals(1, org.json.JSONObject(command("move", move(3, 1))).getJSONObject("value").getInt("to"))
        assertTrue(wifiValid("Maison", "") && wifiValid("Maison", "12345678"))
        assertFalse(wifiValid("", "12345678") || wifiValid("Maison", "1234567") || wifiValid("é".repeat(17), ""))
    }

    @Test fun messagesMatchTheProtocol() {
        assertEquals("""{"cmd":"toggle"}""", command("toggle"))
        assertEquals(-10, org.json.JSONObject(command("seek_by", -10)).getInt("value"))
        assertFalse(link("https://a", null).contains("title"))
        assertEquals("Non", parseError("""{"error":{"code":"x","message":"Non"}}"""))
        assertNull(parseError("<html>"))
    }

    @Test fun onlyMyOwnNewerAppIsInstalled() {
        val mine = ApkId("fr.nova.novacast", 2, setOf("cle"))
        assertEquals(null, refusal(mine, mine.copy(version = 3)))
        for (bad in listOf(null, mine, mine.copy(version = 1), mine.copy(packageName = "x", version = 3), mine.copy(version = 3, signers = setOf("autre")), mine.copy(version = 3, signers = emptySet())))
            assertTrue("$bad", refusal(mine, bad) != null)
        assertEquals(Release(3, "0.3.0", 9, "ab"), parseRelease("""{"version_code":3,"version_name":"0.3.0","size":9,"sha256":"ab"}"""))
    }

    private fun block(from: Int, n: Int) = ByteArray(n * FRAME).also { b ->
        for (i in 0 until n) java.nio.ByteBuffer.wrap(b).order(java.nio.ByteOrder.LITTLE_ENDIAN).putInt(i * FRAME, from + i)
    }
    private fun first(b: ByteArray): Pair<Int, Int> {
        val buffer = java.nio.ByteBuffer.wrap(b).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        val i = (0 until b.size / FRAME).first { buffer.getInt(it * FRAME) != 0 }
        return i to buffer.getInt(i * FRAME)
    }

    @Test fun soundStartsExactlyOnTime() {
        val out = ByteArray(240 * FRAME)
        val p = Pacer().apply { push(1012.0, block(1, 4800), 0) }
        for (t in listOf(1000.0, 1005.0)) { p.pull(t, out); assertTrue(out.all { it == 0.toByte() }) }
        p.pull(1010.0, out)
        assertTrue("${first(out)}", first(out).first in 95..97 && first(out).second == 1)
        val late = Pacer().apply { push(990.0, block(1, 4800), 0) }
        late.pull(1000.0, out)
        assertTrue("${first(out)}", first(out).first == 0 && first(out).second in 455..482)
    }

    @Test fun driftIsAbsorbedAndLiveSoundNeverPilesUp() {
        val out = ByteArray(240 * FRAME)
        val p = Pacer()
        for (i in 0 until 24_000) { p.push(100 + i * 5.0, block(1, 240), 0); p.pull(i * 5 * 1.0002, out) }
        assertTrue("${p.error} ${p.jumps}", p.jumps == 0 && kotlin.math.abs(p.error) < 2.5)
        val live = Pacer()
        repeat(200) { live.push(null, block(1, 240), 0) }
        var n = 0
        while (true) { live.pull(0.0, out); if (out.all { it == 0.toByte() }) break; n++ }
        assertTrue("$n", n in 10..30)
    }

    @Test fun clocksAndBlocks() {
        val c = ClockOffset().apply { add(0.0, 40.0, 1035.0); add(100.0, 102.0, 1101.0) }
        assertEquals(1000.0, c.get()!!, 1e-9)
        assertEquals(258L, soundTime(byteArrayOf(2, 1, 0, 0, 0, 0, 0, 0, 9)))
    }

    @Test fun times() {
        assertEquals("0:05", formatTime(5.9))
        assertEquals("1:01:01", formatTime(3661.0))
    }
}
