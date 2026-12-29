package fr.nova.novacast

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import java.net.Inet4Address

data class Found(val name: String, val host: String, val port: Int)

const val RECEIVER_SERVICE = "_novacast._tcp"
const val PC_SERVICE = "_novacast-pc._tcp"

/** Émet chaque appareil de ce type visible sur le réseau, jusqu'à l'arrêt de la collecte. */
@Suppress("DEPRECATION") // resolveService et host : seules API disponibles avant Android 14.
fun discover(context: Context, type: String = RECEIVER_SERVICE): Flow<Found> = callbackFlow {
    val nsd = context.getSystemService(NsdManager::class.java)
    val waiting = ArrayDeque<NsdServiceInfo>()
    var busy = false

    // NsdManager ne résout qu'un service à la fois.
    fun next() {
        val service = synchronized(waiting) {
            if (busy) return
            waiting.removeFirstOrNull()?.also { busy = true }
        } ?: return
        fun done() {
            synchronized(waiting) { busy = false }
            next()
        }
        nsd.resolveService(service, object : NsdManager.ResolveListener {
            override fun onServiceResolved(info: NsdServiceInfo) {
                (info.host as? Inet4Address)?.hostAddress?.let { trySend(Found(info.serviceName, it, info.port)) }
                done()
            }
            override fun onResolveFailed(info: NsdServiceInfo, code: Int) = done()
        })
    }

    val listener = object : NsdManager.DiscoveryListener {
        override fun onServiceFound(info: NsdServiceInfo) {
            synchronized(waiting) { waiting.addLast(info) }
            next()
        }
        override fun onServiceLost(info: NsdServiceInfo) = Unit
        override fun onDiscoveryStarted(type: String) = Unit
        override fun onDiscoveryStopped(type: String) = Unit
        override fun onStartDiscoveryFailed(type: String, code: Int) { close() }
        override fun onStopDiscoveryFailed(type: String, code: Int) = Unit
    }
    nsd.discoverServices(type, NsdManager.PROTOCOL_DNS_SD, listener)
    awaitClose { runCatching { nsd.stopServiceDiscovery(listener) } }
}
