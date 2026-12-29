package fr.nova.novacast

import java.util.ArrayDeque
import kotlin.math.max
import kotlin.math.min

/** Échantillons par milliseconde, et octets par échantillon (stéréo, 16 bits). */
const val RATE = 48.0
const val FRAME = 4

/**
 * Aligne les blocs reçus sur l'horloge de la sortie du téléphone, enceinte Bluetooth comprise.
 * Même méthode que `speaker.rs` sur le PC.
 */
class Pacer {
    /** `due` : heure locale (ms) du prochain échantillon, ou `null` pour « dès que possible ». */
    private class Block(var due: Double?, val pcm: ByteArray, var pos: Int)

    private val blocks = ArrayDeque<Block>()
    private var locked = false
    var error = 0.0
        private set
    var jumps = 0
        private set

    @Synchronized fun push(due: Double?, data: ByteArray, from: Int) {
        blocks.add(Block(due, data, from))
        // Diffusion en direct : au-delà de 150 ms d'attente, on rattrape.
        var waiting = blocks.sumOf { if (it.due == null) it.pcm.size - it.pos else 0 }
        if (waiting > 150 * 48 * FRAME) {
            while (waiting > 60 * 48 * FRAME) waiting -= blocks.poll()?.let { it.pcm.size - it.pos } ?: break
            jumps++
        }
    }

    @Synchronized fun flush() {
        blocks.clear()
        locked = false
    }

    /** Remplit `out` avec ce qui doit s'entendre à partir de `playAt`. */
    @Synchronized fun pull(playAt: Double, out: ByteArray) {
        var n = 0
        while (n < out.size) {
            val b = blocks.peek()
            if (b == null) {
                locked = false
                break
            }
            if (b.pos >= b.pcm.size) {
                blocks.poll()
                continue
            }
            val due = b.due
            if (due != null) {
                val e = due - (playAt + n / FRAME / RATE)
                val slack = if (locked) 20.0 else 0.5
                if (e > slack || e < -slack) {
                    if (locked) jumps++
                    locked = false
                    val frames = max(1, (kotlin.math.abs(e) * RATE).toInt())
                    if (e > 0) {
                        val silence = min(frames * FRAME, out.size - n)
                        out.fill(0, n, n + silence)
                        n += silence
                    } else {
                        val skipped = min(frames * FRAME, b.pcm.size - b.pos)
                        b.pos += skipped
                        b.due = due + skipped / FRAME / RATE
                    }
                    continue
                }
                if (!locked) {
                    locked = true
                    error = 0.0
                }
                error += (e - error) / 64
                // Les deux horloges dérivent : un échantillon de plus ou de moins ne s'entend pas.
                if (error > 1.5) {
                    b.pcm.copyInto(out, n, b.pos, b.pos + FRAME)
                    n += FRAME
                } else if (error < -1.5) {
                    b.pos += FRAME
                    b.due = b.due!! + 1 / RATE
                }
            }
            val size = min(b.pcm.size - b.pos, out.size - n)
            b.pcm.copyInto(out, n, b.pos, b.pos + size)
            b.pos += size
            n += size
            b.due = b.due?.plus(size / FRAME / RATE)
        }
        out.fill(0, n, out.size)
    }
}

/** Écart entre l'horloge du récepteur et la nôtre, pris sur l'aller-retour le plus rapide. */
class ClockOffset {
    private val seen = ArrayDeque<Pair<Double, Double>>()

    @Synchronized fun add(sent: Double, received: Double, theirs: Double) {
        seen.add((received - sent) to (theirs - (sent + received) / 2))
        if (seen.size > 20) seen.poll()
    }

    @Synchronized fun get(): Double? = seen.minByOrNull { it.first }?.second

    @Synchronized fun clear() = seen.clear()
}
