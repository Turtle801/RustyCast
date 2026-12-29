package fr.nova.novacast

import android.content.Intent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowAudioTrack
import org.robolectric.shadows.ShadowLog
import org.robolectric.shadows.ShadowSystemClock
import java.time.Clock
import java.time.Duration
import java.time.Instant
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

/**
 * Le vrai service, relié à un vrai récepteur qui joue un son continu.
 * Ignoré sans la variable `RUSTYCAST_ESSAI` (`ip:port`, jeton « jeton-d-essai »).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SoundServiceTest {
    private val clock = Clock.systemUTC()
    private val loud = AtomicInteger()
    private val total = AtomicInteger()

    private fun listen(ms: Long): Double {
        loud.set(0)
        total.set(0)
        Thread.sleep(ms)
        return loud.get() / total.get().coerceAtLeast(1).toDouble()
    }

    @Test fun playsTheRealReceiverOnTime() {
        val target = System.getenv("RUSTYCAST_ESSAI")
        assumeTrue(target != null)
        val (host, port) = target!!.split(":")
        val app = RuntimeEnvironment.getApplication()
        val receiver = Receiver("Essai", host, port.toInt(), "jeton-d-essai", null)
        Store(app).save(receiver)

        // Robolectric fige l'horloge : on la fait suivre la vraie.
        thread(isDaemon = true) {
            var last = clock.instant()
            while (true) {
                Thread.sleep(1)
                val now = clock.instant()
                ShadowSystemClock.advanceBy(Duration.between(last, now))
                last = now
            }
        }
        // Une carte son factice, qui garde 80 ms d'avance.
        var start: Instant? = null
        var bytes = 0L
        ShadowAudioTrack.addAudioDataListener(object : ShadowAudioTrack.OnAudioDataWrittenListener {
            override fun onAudioDataWritten(audioTrack: android.media.AudioTrack, audioData: ByteArray, format: android.media.AudioFormat) {
                val from = start ?: clock.instant().also { start = it }
                bytes += audioData.size
                total.incrementAndGet()
                if (audioData.any { it != 0.toByte() }) loud.incrementAndGet()
                val ahead = bytes / 192 - Duration.between(from, clock.instant()).toMillis() - 80
                if (ahead > 0) Thread.sleep(ahead)
            }
        })

        val controller = Robolectric.buildService(SoundService::class.java, Intent()).create().startCommand(0, 1)
        val service = shadowOf(controller.get())
        assertTrue(SoundService.on.value)
        listen(5000)
        val playing = listen(5000)
        val client = Client()
        fun command(c: String) = kotlinx.coroutines.runBlocking { client.post(receiver, "command", command(c, null)) }
        command("pause")
        listen(1000)
        val paused = listen(1000)
        command("resume")
        listen(2500)
        val again = listen(3000)
        val logs = ShadowLog.getLogsForTag("RustyCast").map { it.msg }
        println("joue $playing, pause $paused, reprise $again\n" + logs.joinToString("\n"))
        assertTrue("son continu : $playing", playing > 0.98)
        assertEquals("silence en pause", 0.0, paused, 0.02)
        assertTrue("reprise : $again", again > 0.98)
        assertTrue(!service.isStoppedBySelf)
        command("sound_home")
        Thread.sleep(1500)
        assertTrue("prévenu que le son repart", service.isStoppedBySelf)
        controller.destroy()
        assertTrue(!SoundService.on.value)
    }
}
