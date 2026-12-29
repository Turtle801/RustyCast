package fr.nova.novacast

import android.content.Context
import androidx.core.content.edit

data class Receiver(val name: String, val host: String, val port: Int, val token: String, val mac: String?)

class Store(context: Context) {
    private val prefs = context.getSharedPreferences("receiver", Context.MODE_PRIVATE)

    fun load(): Receiver? {
        val host = prefs.getString("host", null) ?: return null
        val token = prefs.getString("token", null) ?: return null
        return Receiver(prefs.getString("name", null) ?: "RustyCast", host, prefs.getInt("port", 8787), token, prefs.getString("mac", null))
    }

    fun save(r: Receiver) = prefs.edit {
        putString("name", r.name).putString("host", r.host).putInt("port", r.port)
        putString("token", r.token).putString("mac", r.mac)
    }

    fun clear() = prefs.edit { clear() }
}
