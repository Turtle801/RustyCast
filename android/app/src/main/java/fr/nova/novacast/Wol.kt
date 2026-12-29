package fr.nova.novacast

import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.NetworkInterface

/** Six octets FF, puis seize fois l'adresse MAC. */
fun magicPacket(mac: String): ByteArray {
    val bytes = mac.split(':', '-').map { it.toInt(16).toByte() }
    require(bytes.size == 6) { "Adresse MAC invalide" }
    return ByteArray(6) { 0xFF.toByte() } + ByteArray(96) { bytes[it % 6] }
}

/** À appeler hors du thread principal. */
fun sendMagicPacket(mac: String) {
    val packet = magicPacket(mac)
    val targets = NetworkInterface.getNetworkInterfaces().asSequence()
        .filter { it.isUp && !it.isLoopback }
        .flatMap { it.interfaceAddresses }
        .mapNotNull { it.broadcast }
        .plus(InetAddress.getByName("255.255.255.255"))
        .toSet()
    DatagramSocket().use { socket ->
        socket.broadcast = true
        repeat(3) {
            // Une interface peut refuser la diffusion : les autres doivent partir quand même.
            for (t in targets) runCatching { socket.send(DatagramPacket(packet, packet.size, t, 9)) }
        }
    }
}
