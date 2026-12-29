package fr.nova.novacast

import org.json.JSONObject

enum class Playback { Idle, Loading, Playing, Paused, Casting }
enum class PowerMode { Active, Light, Deep }

/** `by` : prénom de l'invité, vide s'il n'en a pas donné, `null` pour un ajout fait depuis l'appli. */
data class QueueItem(val id: Long, val title: String, val by: String? = null)

/** Mode fête en cours. `url` manque quand le récepteur n'a pas de réseau. */
data class NewYear(val year: Int, val always: Boolean)
data class Party(val url: String?, val qr: Boolean, val newYear: NewYear? = null)

data class CastState(
    val power: PowerMode = PowerMode.Active,
    val playback: Playback = Playback.Idle,
    val title: String? = null,
    val position: Double = 0.0,
    val duration: Double? = null,
    val live: Boolean = false,
    val volume: Int = 70,
    val queue: List<QueueItem> = emptyList(),
    val error: String? = null,
    /** Appareils qui jouent le son à la place du projecteur. */
    val sound: List<String> = emptyList(),
    val party: Party? = null,
    /** Nom du Wi-Fi proposé aux invités. */
    val wifi: String? = null,
    val artist: String? = null,
    val coverId: Long? = null,
)

data class ReceiverInfo(val name: String, val mac: String?, val wolReady: Boolean)

/** `optString` rendrait le texte "null" pour une valeur JSON nulle. */
private fun JSONObject.text(key: String): String? = if (isNull(key)) null else getString(key)

fun parseState(json: String): CastState {
    val o = JSONObject(json)
    val queue = o.getJSONArray("queue")
    return CastState(
        power = when (o.getString("power")) {
            "light" -> PowerMode.Light
            "deep" -> PowerMode.Deep
            else -> PowerMode.Active
        },
        playback = when (o.getString("playback")) {
            "loading" -> Playback.Loading
            "playing" -> Playback.Playing
            "paused" -> Playback.Paused
            "casting" -> Playback.Casting
            else -> Playback.Idle
        },
        title = o.text("title") ?: o.text("url"),
        position = o.getDouble("position"),
        duration = if (o.isNull("duration")) null else o.getDouble("duration"),
        live = o.getBoolean("live"),
        volume = o.getInt("volume"),
        queue = (0 until queue.length()).map {
            val q = queue.getJSONObject(it)
            QueueItem(q.getLong("id"), q.text("title") ?: q.getString("url"), q.text("by"))
        },
        error = o.text("error"),
        sound = o.optJSONArray("sound")?.let { a -> (0 until a.length()).map(a::getString) }.orEmpty(),
        party = o.optJSONObject("party")?.let { Party(it.text("url"), it.getBoolean("qr"), it.optJSONObject("new_year")?.let { c -> NewYear(c.getInt("year"), c.getBoolean("always")) }) },
        coverId = if (o.isNull("cover_id")) null else o.getLong("cover_id"),
        artist = o.text("artist"),
        wifi = o.text("wifi"),
    )
}

fun parseInfo(json: String): ReceiverInfo {
    val o = JSONObject(json)
    return ReceiverInfo(o.getString("name"), o.text("mac"), o.getBoolean("wol_ready"))
}

fun parseError(json: String): String? =
    runCatching { JSONObject(json).getJSONObject("error").getString("message") }.getOrNull()

fun command(name: String, value: Any? = null): String =
    JSONObject().put("cmd", name).apply { if (value != null) put("value", value) }.toString()

fun move(id: Long, to: Int): JSONObject = JSONObject().put("id", id).put("to", to)

/** Limites du WPA : 32 octets pour le nom, 8 à 64 caractères pour le mot de passe, ou aucun. */
fun wifiValid(ssid: String, password: String) =
    ssid.toByteArray().size in 1..32 && (password.isEmpty() || password.toByteArray().size in 8..64)

fun link(url: String, title: String?): String =
    JSONObject().put("url", url).apply { if (title != null) put("title", title) }.toString()

private val urlPattern = Regex("""https?://[^\s<>"]+""", RegexOption.IGNORE_CASE)

/** Les applis partagent souvent « Titre de la vidéo https://… » : on ne garde que le lien. */
fun extractUrl(text: String?): String? =
    text?.let { urlPattern.find(it)?.value?.trimEnd('.', ',', ';', ')', ']', '!', '\'', '»') }

fun isYouTube(url: String): Boolean {
    val host = url.substringAfter("://").substringBefore('/').lowercase()
    return host == "youtu.be" || host == "youtube.com" || host.endsWith(".youtube.com")
}

fun formatTime(seconds: Double): String {
    val s = seconds.toLong().coerceAtLeast(0)
    val mm = (s / 60 % 60)
    val ss = (s % 60).toString().padStart(2, '0')
    return if (s >= 3600) "${s / 3600}:${mm.toString().padStart(2, '0')}:$ss" else "$mm:$ss"
}
