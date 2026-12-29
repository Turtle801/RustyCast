package fr.nova.novacast

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import okhttp3.HttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.security.MessageDigest
import java.util.concurrent.TimeUnit

/** Le récepteur a répondu, mais par un refus. */
class Refused(val status: Int, message: String) : Exception(message)

class Client {
    private val http = OkHttpClient.Builder()
        .connectTimeout(3, TimeUnit.SECONDS)
        .readTimeout(8, TimeUnit.SECONDS)
        .pingInterval(10, TimeUnit.SECONDS)
        .retryOnConnectionFailure(true)
        .build()
    private val json = "application/json".toMediaType()

    private fun url(host: String, port: Int, path: String) =
        HttpUrl.Builder().scheme("http").host(host).port(port).addPathSegments(path).build()

    private suspend fun call(request: Request): String = withContext(Dispatchers.IO) {
        http.newCall(request).execute().use { r ->
            val body = r.body.string()
            if (!r.isSuccessful) throw Refused(r.code, parseError(body) ?: "Erreur ${r.code}")
            body
        }
    }

    suspend fun info(host: String, port: Int): ReceiverInfo =
        parseInfo(call(Request.Builder().url(url(host, port, "api/info")).build()))

    suspend fun pairStart(host: String, port: Int) {
        call(Request.Builder().url(url(host, port, "api/pair/start")).post("".toRequestBody()).build())
    }

    suspend fun pairFinish(host: String, port: Int, code: String, device: String): String {
        val body = JSONObject().put("code", code).put("device", device).toString().toRequestBody(json)
        return JSONObject(call(Request.Builder().url(url(host, port, "api/pair/finish")).post(body).build())).getString("token")
    }

    suspend fun cover(r: Receiver, id: Long): android.graphics.Bitmap? = withContext(Dispatchers.IO) {
        val request = Request.Builder().url(url(r.host, r.port, "api/cover/$id"))
            .header("Authorization", "Bearer ${r.token}").build()
        http.newCall(request).execute().use { res ->
            if (res.isSuccessful) android.graphics.BitmapFactory.decodeStream(res.body.byteStream()) else null
        }
    }

    suspend fun upload(r: Receiver, context: android.content.Context, uri: android.net.Uri, progress: (Int) -> Unit) = withContext(Dispatchers.IO) {
        val resolver = context.contentResolver
        val mime = resolver.getType(uri) ?: throw IOException()
        val kind = mime.substringBefore('/')
        if (kind !in listOf("audio", "video", "image")) throw Refused(415, "Sélectionne une musique, une photo ou une vidéo.")
        var title = "Média du téléphone"
        var size = -1L
        resolver.query(uri, arrayOf("_display_name", "_size"), null, null, null)?.use {
            if (it.moveToFirst()) {
                it.getString(0)?.let { name -> title = name.substringBeforeLast('.') }
                if (!it.isNull(1)) size = it.getLong(1)
            }
        }
        val limit = 512L * 1024 * 1024
        if (size > limit) throw Refused(413, "Maximum 512 Mio par média.")
        var artist: String? = null
        if (kind == "audio") {
            val tags = android.media.MediaMetadataRetriever()
            try {
                tags.setDataSource(context, uri)
                tags.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_TITLE)?.takeIf { it.isNotBlank() }?.let { title = it }
                artist = tags.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_ARTIST)?.takeIf { it.isNotBlank() }
            } catch (_: RuntimeException) {
                // Sans balises, on conserve le nom du fichier.
            } finally { tags.release() }
        }
        val endpoint = url(r.host, r.port, "api/media").newBuilder()
            .addQueryParameter("kind", kind).addQueryParameter("title", title.take(160))
        artist?.let { endpoint.addQueryParameter("artist", it.take(160)) }
        val body = object : okhttp3.RequestBody() {
            override fun contentType() = mime.toMediaType()
            override fun contentLength() = size
            override fun isOneShot() = true
            override fun writeTo(sink: okio.BufferedSink) {
                val buf = ByteArray(65536)
                var sent = 0L
                var last = -1
                (resolver.openInputStream(uri) ?: throw IOException()).use { input ->
                    while (true) {
                        val count = input.read(buf)
                        if (count < 0) break
                        sent += count
                        if (sent > limit) throw IOException()
                        sink.write(buf, 0, count)
                        val p = if (size > 0) (sent * 100 / size).toInt() else -1
                        if (p != last) { progress(p); last = p }
                    }
                }
            }
        }
        call(Request.Builder().url(endpoint.build()).header("Authorization", "Bearer ${r.token}").post(body).build())
        Unit
    }

    suspend fun post(r: Receiver, path: String, body: String) {
        call(
            Request.Builder().url(url(r.host, r.port, "api/$path"))
                .header("Authorization", "Bearer ${r.token}").post(body.toRequestBody(json)).build()
        )
    }

    /** Wi-Fi proposé aux invités, ou celui du récepteur s'il n'y en a pas encore. */
    suspend fun wifi(r: Receiver): String =
        JSONObject(call(Request.Builder().url(url(r.host, r.port, "api/wifi")).header("Authorization", "Bearer ${r.token}").build())).getString("ssid")

    /** Nom et identité d'un PC qui sert les mises à jour. */
    suspend fun pcInfo(host: String, port: Int): Pair<String, String> =
        JSONObject(call(Request.Builder().url(url(host, port, "api/info")).build())).let { it.getString("name") to it.getString("id") }

    private fun pcRequest(pc: Pc, path: String) =
        Request.Builder().url(url(pc.host, pc.port, path)).header("Authorization", "Bearer ${pc.token}").build()

    suspend fun release(pc: Pc): Release = parseRelease(call(pcRequest(pc, "api/apk")))

    /** Écrit l'APK dans `to` et rend son empreinte SHA-256. */
    suspend fun apk(pc: Pc, size: Long, to: File, progress: (Float) -> Unit): String = withContext(Dispatchers.IO) {
        http.newCall(pcRequest(pc, "api/apk/file")).execute().use { r ->
            if (!r.isSuccessful) throw Refused(r.code, parseError(r.body.string()) ?: "Erreur ${r.code}")
            val hash = MessageDigest.getInstance("SHA-256")
            val buffer = ByteArray(64 * 1024)
            var done = 0L
            to.outputStream().use { out ->
                r.body.byteStream().use { input ->
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        ensureActive()
                        done += n
                        if (done > size) throw IOException("Fichier plus gros qu'annoncé")
                        hash.update(buffer, 0, n)
                        out.write(buffer, 0, n)
                        progress(done.toFloat() / size)
                    }
                }
            }
            hash.digest().joinToString("") { "%02x".format(it) }
        }
    }

    /** Flux d'états. Se termine par une exception quand la liaison tombe. */
    fun states(r: Receiver): Flow<CastState> = callbackFlow {
        val request = Request.Builder().url(url(r.host, r.port, "api/ws")).header("Authorization", "Bearer ${r.token}").build()
        val socket = http.newWebSocket(request, object : WebSocketListener() {
            override fun onMessage(webSocket: WebSocket, text: String) {
                runCatching { parseState(text) }.onSuccess { trySend(it) }
            }
            override fun onClosing(webSocket: WebSocket, code: Int, reason: String) { close(IOException("Liaison fermée")) }
            override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                close(if (response?.code == 401) Refused(401, "Ce téléphone n'est plus associé.") else IOException(t))
            }
        })
        awaitClose { socket.cancel() }
    }

    /** Son du récepteur, bloc par bloc. */
    fun phone(r: Receiver, listener: WebSocketListener): WebSocket = http.newWebSocket(
        Request.Builder().url(url(r.host, r.port, "api/phone")).header("Authorization", "Bearer ${r.token}").build(), listener,
    )

    fun sound(r: Receiver, listener: WebSocketListener): WebSocket = http.newWebSocket(
        Request.Builder().url(url(r.host, r.port, "api/sound")).header("Authorization", "Bearer ${r.token}").build(), listener,
    )

    /** Titre public d'une vidéo YouTube, pour nommer la file sans charger le récepteur. */
    suspend fun youTubeTitle(link: String): String? = runCatching {
        val u = HttpUrl.Builder().scheme("https").host("www.youtube.com").addPathSegment("oembed")
            .addQueryParameter("url", link).addQueryParameter("format", "json").build()
        JSONObject(call(Request.Builder().url(u).build())).getString("title")
    }.getOrNull()
}
