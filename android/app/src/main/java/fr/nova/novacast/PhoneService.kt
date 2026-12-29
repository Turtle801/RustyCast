package fr.nova.novacast

import android.annotation.SuppressLint
import android.app.*
import android.content.*
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.media.*
import android.media.projection.*
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.*
import android.service.notification.NotificationListenerService
import androidx.annotation.RequiresApi
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import okhttp3.*
import okio.ByteString.Companion.toByteString
import org.json.JSONObject
import java.io.ByteArrayOutputStream

// Seule la session multimédia de l'application choisie est interrogée.
class MediaAccess : NotificationListenerService()

@RequiresApi(29)
class PhoneService : Service() {
    companion object {
        val active = MutableStateFlow(false)
        val warning = MutableStateFlow<String?>(null)
    }
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var projection: MediaProjection? = null
    private var socket: WebSocket? = null
    private var source = ""
    private var name = ""
    @Volatile private var finishing = false
    private val main = Handler(Looper.getMainLooper())
    private val callback = object : MediaProjection.Callback() {
        override fun onStop() = finish()
    }
    override fun onBind(intent: Intent?) = null

    private fun finish(message: String? = null) {
        main.post {
            if (!finishing) {
                finishing = true
                if (message != null) {
                    warning.value = message
                    android.widget.Toast.makeText(this, message, android.widget.Toast.LENGTH_LONG).show()
                }
                stopSelf()
            }
        }
    }

    private fun notice(text: String): Notification {
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(this, 2, Intent(this, PhoneService::class.java).setAction("STOP"), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this,"phone_audio").setContentTitle("RustyCast · $name")
            .setContentText(text).setSmallIcon(R.drawable.ic_speaker).setContentIntent(open)
            .setOngoing(true).setOnlyAlertOnce(true)
            .addAction(Notification.Action.Builder(null, "Arrêter la diffusion", stop).build()).build()
    }

    @Suppress("DEPRECATION")
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null || intent.action == "STOP") { finish(); return START_NOT_STICKY }
        if (active.value) return START_NOT_STICKY
        try {
            source = requireNotNull(intent.getStringExtra("source"))
            val info = packageManager.getApplicationInfo(source, 0)
            require(info.uid != Process.myUid())
            name = packageManager.getApplicationLabel(info).toString().take(60)
            val manager = getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(NotificationChannel("phone_audio","Diffusion du téléphone",NotificationManager.IMPORTANCE_LOW))
            startForeground(2, notice("Connexion au récepteur…"), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
            val r = requireNotNull(Store(this).load())
            val consent = requireNotNull(intent.getParcelableExtra<Intent>("consent"))
            val p = requireNotNull(getSystemService(MediaProjectionManager::class.java).getMediaProjection(Activity.RESULT_OK, consent))
            projection = p
            p.registerCallback(callback, main)
            active.value = true
            warning.value = null
            val ready = CompletableDeferred<Unit>()
            val ws = Client().phone(r, object : WebSocketListener() {
                override fun onOpen(webSocket: WebSocket, response: Response) { webSocket.send(name) }
                override fun onMessage(webSocket: WebSocket, text: String) {
                    when (text) {
                        "ready" -> ready.complete(Unit)
                        "busy" -> finish("Le récepteur est occupé. La lecture continue.")
                        "error" -> finish("Le récepteur n’a pas pu lire le son.")
                        "end" -> finish()
                    }
                }
                override fun onClosed(webSocket: WebSocket, code: Int, reason: String) = finish()
                override fun onClosing(webSocket: WebSocket, code: Int, reason: String) = finish()
                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) =
                    finish(if (response?.code == 404) "Mets à jour le récepteur RustyCast." else "Connexion audio interrompue.")
            })
            socket = ws
            scope.launch {
                try {
                    if (withTimeoutOrNull(9000) { ready.await() } == null) {
                        finish("Le récepteur ne répond pas.")
                        return@launch
                    }
                    manager.notify(2, notice("Son de l’application en direct"))
                    launch { metadata(ws) }
                    capture(p, info.uid, ws)
                } catch (_: CancellationException) {
                } catch (_: Exception) { finish("Impossible de capturer le son de cette application.") }
            }
        } catch (_: Exception) { finish("Autorisation de diffusion indisponible. Réessaie depuis RustyCast.") }
        return START_NOT_STICKY
    }

    @SuppressLint("MissingPermission")
    private suspend fun capture(p: MediaProjection, uid: Int, ws: WebSocket) {
        val policy = AudioPlaybackCaptureConfiguration.Builder(p).addMatchingUid(uid)
            .addMatchingUsage(AudioAttributes.USAGE_MEDIA).addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
            .addMatchingUsage(AudioAttributes.USAGE_GAME).build()
        val format = AudioFormat.Builder().setSampleRate(48000).setChannelMask(AudioFormat.CHANNEL_IN_STEREO)
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT).build()
        val min = AudioRecord.getMinBufferSize(48000, AudioFormat.CHANNEL_IN_STEREO, AudioFormat.ENCODING_PCM_16BIT)
        val record = AudioRecord.Builder().setAudioPlaybackCaptureConfig(policy).setAudioFormat(format)
            .setBufferSizeInBytes(maxOf(7680, min * 2)).build()
        try {
            record.startRecording()
            check(record.recordingState == AudioRecord.RECORDSTATE_RECORDING)
            val data = ByteArray(1921)
            var silent = 0
            var have = 0
            while (currentCoroutineContext().isActive) {
                val n = record.read(data, have + 1, 1920 - have, AudioRecord.READ_BLOCKING)
                check(n > 0)
                have += n
                if (have < 1920) continue
                have = 0
                if (data.all { it == 0.toByte() }) {
                    if (++silent == 1200) {
                        val note = "Aucun son. Lance la lecture ou vérifie si l’appli autorise la capture."
                        warning.value = note
                        getSystemService(NotificationManager::class.java).notify(2, notice(note))
                    }
                } else {
                    if (silent >= 1200) {
                        warning.value = null
                        getSystemService(NotificationManager::class.java).notify(2, notice("Son de l’application en direct"))
                    }
                    silent = 0
                }
                // Ne pas accumuler d'audio lors d'un ralentissement du Wi-Fi.
                if (ws.queueSize() < 19210L && !ws.send(data.toByteString())) { finish(); break }
            }
        } finally {
            runCatching { record.stop() }
            record.release()
        }
    }

    private suspend fun metadata(ws: WebSocket) {
        val access = ComponentName(this, MediaAccess::class.java)
        val sessions = getSystemService(MediaSessionManager::class.java)
        var previous = ""
        var lastPicture = 0
        while (currentCoroutineContext().isActive) {
            runCatching {
                val controller = runCatching {
                    val candidates = sessions.getActiveSessions(access).filter { it.packageName == source }
                    candidates.firstOrNull { it.playbackState?.state == PlaybackState.STATE_PLAYING }
                        ?: candidates.firstOrNull { it.metadata != null }
                        ?: candidates.firstOrNull()
                }.getOrNull()
                val meta = controller?.metadata
                val state = controller?.playbackState
                val title = listOf(meta?.getString(MediaMetadata.METADATA_KEY_TITLE),
                    meta?.getString(MediaMetadata.METADATA_KEY_DISPLAY_TITLE), meta?.description?.title?.toString())
                    .firstOrNull { !it.isNullOrBlank() }.orEmpty().take(160)
                val artist = listOf(meta?.getString(MediaMetadata.METADATA_KEY_ARTIST),
                    meta?.getString(MediaMetadata.METADATA_KEY_ALBUM_ARTIST), meta?.description?.subtitle?.toString())
                    .firstOrNull { !it.isNullOrBlank() }.orEmpty().take(120)
                val duration = (meta?.getLong(MediaMetadata.METADATA_KEY_DURATION) ?: 0L) / 1000.0
                val key = listOf(title, artist, duration, meta?.description?.mediaId).joinToString("|")
                val changed = previous != key
                val playing = state?.state == PlaybackState.STATE_PLAYING
                val elapsed = if (playing && state != null && state.lastPositionUpdateTime > 0)
                    (SystemClock.elapsedRealtime() - state.lastPositionUpdateTime) * state.playbackSpeed else 0f
                val pos = ((state?.position ?: 0L) + elapsed).coerceAtLeast(0f) / 1000.0
                val data = JSONObject().put("title",title).put("artist",artist).put("duration",duration)
                    .put("position",pos).put("paused",state?.state == PlaybackState.STATE_PAUSED).put("changed",changed)
                if (ws.queueSize() < 19210L && ws.send(data.toString())) {
                    previous = key
                    if (changed) lastPicture = 0
                    val art = meta?.getBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART) ?: meta?.getBitmap(MediaMetadata.METADATA_KEY_ART)
                        ?: meta?.description?.iconBitmap
                    if (art != null && !art.isRecycled) {
                        val thumb = Bitmap.createScaledBitmap(art, 384, 384, true)
                        val bytes = ByteArrayOutputStream()
                        bytes.write(1)
                        if (thumb.compress(Bitmap.CompressFormat.JPEG, 78, bytes) && bytes.size() <= 131073) {
                            val jpeg = bytes.toByteArray()
                            val hash = jpeg.contentHashCode()
                            if (lastPicture != hash && ws.send(jpeg.toByteString())) lastPicture = hash
                        }
                    }
                }
            }
            delay(1000)
        }
    }

    override fun onDestroy() {
        finishing = true
        scope.cancel()
        socket?.close(1000, "Fin")
        projection?.unregisterCallback(callback)
        projection?.stop()
        active.value = false
        super.onDestroy()
    }
}
