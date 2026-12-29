package fr.nova.novacast

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTimestamp
import android.media.AudioTrack
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager
import android.os.Process
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import org.json.JSONObject
import kotlin.concurrent.thread
import kotlin.math.abs

private fun nowMs() = System.nanoTime() / 1e6

/** Joue sur ce téléphone le son du récepteur, à l'heure de l'image, même écran éteint. */
class SoundService : Service() {
    companion object {
        private const val STOP = "fr.nova.novacast.STOP_SOUND"
        private const val CHANNEL = "son"
        private const val GIVE_UP_MS = 60_000L
        private val _on = MutableStateFlow(false)
        val on: StateFlow<Boolean> = _on

        /** Réglage à l'oreille, en millisecondes : négatif pour avancer le son. */
        @Volatile private var delayMs = 0

        private fun prefs(c: Context) = c.getSharedPreferences("sound", Context.MODE_PRIVATE)
        fun delay(c: Context): Int = prefs(c).getInt("delay", 0).also { delayMs = it }
        fun setDelay(c: Context, ms: Int) {
            delayMs = ms
            prefs(c).edit { putInt("delay", ms) }
        }
        fun start(c: Context) = ContextCompat.startForegroundService(c, Intent(c, SoundService::class.java))
        fun stop(c: Context) { c.stopService(Intent(c, SoundService::class.java)) }
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val pacer = Pacer()
    private val offset = ClockOffset()
    @Volatile private var running = false
    @Volatile private var quiet = false
    private var wake: PowerManager.WakeLock? = null
    private var wifi: WifiManager.WifiLock? = null
    private var focus: AudioFocusRequest? = null
    private val music = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build()

    /** L'enceinte vient d'être débranchée : le son retourne au projecteur plutôt qu'au haut-parleur du téléphone. */
    private val unplugged = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = stopSelf()
    }

    override fun onBind(intent: Intent?) = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        ServiceCompat.startForeground(this, 1, notification(), if (Build.VERSION.SDK_INT >= 29) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else 0)
        val receiver = Store(this).load()
        if (intent?.action == STOP || receiver == null) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (running) return START_NOT_STICKY
        running = true
        _on.value = true
        delay(this)
        hold()
        scope.launch { follow(receiver) }
        thread(name = "son") { play() }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        if (running) {
            running = false
            unregisterReceiver(unplugged)
            focus?.let { getSystemService(AudioManager::class.java).abandonAudioFocusRequest(it) }
            wifi?.release()
            wake?.release()
        }
        scope.cancel()
        _on.value = false
        super.onDestroy()
    }

    private fun hold() {
        wake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "novacast:son").apply { acquire(12 * 3600_000L) }
        @Suppress("DEPRECATION") // Le mode « faible latence » ne vaut qu'écran allumé.
        wifi = applicationContext.getSystemService(WifiManager::class.java).createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "novacast:son").apply { acquire() }
        ContextCompat.registerReceiver(this, unplugged, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY), ContextCompat.RECEIVER_NOT_EXPORTED)
        focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN).setAudioAttributes(music).setOnAudioFocusChangeListener { change ->
            when (change) {
                AudioManager.AUDIOFOCUS_LOSS -> stopSelf()
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> quiet = true
                AudioManager.AUDIOFOCUS_GAIN -> quiet = false
            }
        }.build().also { getSystemService(AudioManager::class.java).requestAudioFocus(it) }
    }

    private fun notification(): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Son sur ce téléphone", NotificationManager.IMPORTANCE_LOW))
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(this, 1, Intent(this, SoundService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_speaker).setContentTitle("Son du projecteur sur ce téléphone")
            .setContentIntent(open).setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Remettre sur le projecteur", stop).build()).build()
    }

    // --- Réseau ---

    private suspend fun follow(r: Receiver) {
        val client = Client()
        var lost = nowMs()
        while (running) {
            // `true` : fin voulue, `false` : liaison tombée.
            val ended = Channel<Boolean>(Channel.CONFLATED)
            val socket = client.sound(r, object : WebSocketListener() {
                override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
                    val data = bytes.toByteArray()
                    if (data.size <= 8) return
                    val at = soundTime(data)
                    if (at == 0L) return pacer.push(null, data, 8)
                    val o = offset.get() ?: return
                    pacer.push(at / 1000.0 - o + delayMs, data, 8)
                }
                override fun onMessage(webSocket: WebSocket, text: String) {
                    val received = nowMs()
                    val o = JSONObject(text)
                    when {
                        o.optBoolean("leave") -> ended.trySend(true)
                        o.optBoolean("flush") -> pacer.flush()
                        o.has("now") -> offset.add(o.getLong("time") / 1000.0, received, o.getLong("now") / 1000.0)
                    }
                }
                override fun onClosing(webSocket: WebSocket, code: Int, reason: String) { ended.trySend(false) }
                override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) {
                    ended.trySend(response?.code == 401 || response?.code == 404)
                }
            })
            // Mis en attente avant même la connexion : le récepteur exige ce message en premier.
            socket.send(JSONObject().put("device", "${Build.MANUFACTURER} ${Build.MODEL}").toString())
            try {
                var asked = 0
                while (true) {
                    // Quelques mesures rapprochées au début, puis une par seconde.
                    val over = withTimeoutOrNull(if (asked++ < 10) 80 else 1000) { ended.receive() }
                    if (over == true) return stopSelf()
                    if (over == false) break
                    if (socket.send(JSONObject().put("time", System.nanoTime() / 1000).toString()) && offset.get() != null) lost = nowMs()
                }
            } finally {
                socket.cancel()
                pacer.flush()
                offset.clear()
            }
            if (nowMs() - lost > GIVE_UP_MS) return stopSelf()
            delay(1500)
        }
    }

    // --- Sortie ---

    private fun play() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        val format = AudioFormat.Builder().setSampleRate(48_000).setEncoding(AudioFormat.ENCODING_PCM_16BIT).setChannelMask(AudioFormat.CHANNEL_OUT_STEREO).build()
        val size = maxOf(AudioTrack.getMinBufferSize(48_000, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT), 100 * 48 * FRAME)
        val track = AudioTrack.Builder().setAudioAttributes(music).setAudioFormat(format).setBufferSizeInBytes(size).build()
        val block = ByteArray(5 * 48 * FRAME)
        val stamp = AudioTimestamp()
        // Heure à laquelle s'est entendu, ou s'entendra, le tout premier échantillon.
        var origin: Double? = null
        var written = 0L
        var turns = 0
        try {
            track.play()
            while (running) {
                if (turns++ % 20 == 0) {
                    val seen = when {
                        track.getTimestamp(stamp) && stamp.framePosition > 0 -> stamp.nanoTime / 1e6 - stamp.framePosition / RATE
                        turns > 400 -> nowMs() - (track.playbackHeadPosition.toLong() and 0xFFFFFFFFL) / RATE
                        else -> null
                    }
                    val known = origin
                    if (seen != null) origin = if (known == null || abs(seen - known) > 30) seen else known + (seen - known) / 8
                }
                if (turns % 400 == 0) Log.i("RustyCast", "son : écart ${"%.1f".format(pacer.error)} ms, sauts ${pacer.jumps}, attente de la sortie ${"%.0f".format((origin ?: nowMs()) + written / FRAME / RATE - nowMs())} ms")
                val from = origin
                if (from == null) block.fill(0) else pacer.pull(from + written / FRAME / RATE, block)
                if (quiet) block.fill(0)
                val n = track.write(block, 0, block.size)
                if (n < 0) break
                written += n
            }
        } finally {
            track.release()
        }
        if (running) stopSelf()
    }
}

/** Les huit premiers octets d'un bloc : l'heure de lecture, en microsecondes du récepteur. */
fun soundTime(block: ByteArray): Long = java.nio.ByteBuffer.wrap(block).order(java.nio.ByteOrder.LITTLE_ENDIAN).getLong()
