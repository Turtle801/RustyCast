package fr.nova.novacast

import android.app.Application
import android.content.ActivityNotFoundException
import android.os.Build
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.catch
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import java.io.IOException

enum class Link { Connecting, Connected, Waking, Offline }

data class UiState(
    val receiver: Receiver? = null,
    val link: Link = Link.Connecting,
    val cast: CastState = CastState(),
    /** Lien reçu par le menu Partager, en attente de choix. */
    val shared: String? = null,
    val message: String? = null,
    val found: List<Found> = emptyList(),
    val pairing: Found? = null,
    val busy: Boolean = false,
    val sharing: Boolean = false,
    val upload: Int? = null,
    val cover: android.graphics.Bitmap? = null,
    /** Version plus récente servie par le PC, et avancement de son téléchargement. */
    val release: Release? = null,
    val download: Float? = null,
    /** Association au PC : `null` quand elle n'est pas ouverte. */
    val pcs: List<Found>? = null,
    val pcPairing: Found? = null,
    /** Nom proposé dans la fenêtre du Wi-Fi des invités, `null` quand elle est fermée. */
    val wifiEdit: String? = null,
    /** Le son du récepteur sort sur ce téléphone, avec ce décalage en millisecondes. */
    val soundHere: Boolean = false,
    val soundDelay: Int = 0,
)

private const val WAKE_TIMEOUT_MS = 45_000L

class CastViewModel(app: Application) : AndroidViewModel(app) {
    private val store = Store(app)
    private val client = Client()
    private val _ui = MutableStateFlow(UiState(receiver = store.load(), soundDelay = SoundService.delay(app)))
    val ui: StateFlow<UiState> = _ui
    private var session: Job? = null
    private var volumeJob: Job? = null
    private val updater = Updater(app, client)
    private var artJob: Job? = null
    private var pcJob: Job? = null

    init {
        if (Build.VERSION.SDK_INT >= 29) {
            viewModelScope.launch { PhoneService.active.collect { on -> _ui.update { it.copy(sharing = on) } } }
            viewModelScope.launch { PhoneService.warning.collect { if (it != null) say(it) } }
        }
        viewModelScope.launch { SoundService.on.collect { on -> _ui.update { it.copy(soundHere = on) } } }
    }

    fun soundHere(on: Boolean) {
        if (on) SoundService.start(getApplication()) else {
            SoundService.stop(getApplication())
            send("sound_home")
        }
    }

    fun soundDelay(ms: Int) {
        SoundService.setDelay(getApplication(), ms)
        _ui.update { it.copy(soundDelay = ms) }
    }

    /** L'appli est visible : on se connecte, ou on cherche un récepteur si aucun n'est associé. */
    fun onVisible() {
        session?.cancel()
        session = viewModelScope.launch { if (_ui.value.receiver == null) search() else stayConnected() }
        checkUpdate()
    }

    fun onHidden() {
        session?.cancel()
        pcJob?.cancel()
        _ui.update { it.copy(pcs = null) }
    }

    private suspend fun search() {
        _ui.update { it.copy(found = emptyList()) }
        discover(getApplication()).catch { }.collect { f ->
            _ui.update { s -> s.copy(found = s.found.filter { it.host != f.host } + f) }
        }
    }

    private suspend fun stayConnected() {
        var failures = 0
        _ui.update { if (it.link == Link.Waking) it else it.copy(link = Link.Connecting) }
        while (true) {
            val r = _ui.value.receiver ?: return
            try {
                client.states(r).collect { state ->
                    if (failures != 0 || _ui.value.link != Link.Connected) refreshInfo(r)
                    failures = 0
                    val id = state.coverId
                    val refresh = id != _ui.value.cast.coverId || _ui.value.link != Link.Connected
                    _ui.update { it.copy(link = Link.Connected, cast = state, cover = if (refresh) null else it.cover) }
                    if (refresh) {
                        artJob?.cancel()
                        if (id != null) artJob = viewModelScope.launch {
                            val image = try { client.cover(r, id) } catch (_: IOException) { null }
                            _ui.update { if (it.receiver == r && it.cast.coverId == id) it.copy(cover = image) else it }
                        }
                    }
                }
            } catch (e: Refused) {
                forget(e.message)
                return
            } catch (_: IOException) {
                failures++
                if (failures >= 2) _ui.update { if (it.link == Link.Waking) it else it.copy(link = Link.Offline) }
                if (failures % 3 == 0) relocate()
            }
            delay(1500)
        }
    }

    private fun refreshInfo(r: Receiver) = viewModelScope.launch {
        val info = runCatching { client.info(r.host, r.port) }.getOrNull() ?: return@launch
        remember(r.copy(name = info.name, mac = info.mac ?: r.mac))
    }

    /** La box a pu changer l'adresse du récepteur. Le jeton n'est envoyé qu'à une machine de même MAC. */
    private suspend fun relocate() {
        val r = _ui.value.receiver ?: return
        withTimeoutOrNull(4000) {
            discover(getApplication()).catch { }.first { f ->
                val same = f.host != r.host && r.mac != null &&
                    runCatching { client.info(f.host, f.port).mac }.getOrNull() == r.mac
                if (same) remember(r.copy(host = f.host, port = f.port))
                same
            }
        }
    }

    private fun remember(r: Receiver) {
        if (_ui.value.receiver == null) return
        store.save(r)
        _ui.update { it.copy(receiver = r) }
    }

    fun forget(message: String? = null) {
        SoundService.stop(getApplication())
        if (Build.VERSION.SDK_INT >= 29) getApplication<Application>().stopService(android.content.Intent(getApplication(), PhoneService::class.java))
        store.clear()
        _ui.update { UiState(shared = it.shared, message = message, release = it.release, soundDelay = it.soundDelay) }
        onVisible()
    }

    // --- Association ---

    fun choose(host: String, port: Int = 8787, name: String = host) = pairing {
        client.pairStart(host, port)
        _ui.update { it.copy(pairing = Found(name, host, port)) }
    }

    fun finishPairing(code: String) = pairing {
        val f = _ui.value.pairing ?: return@pairing
        val token = client.pairFinish(f.host, f.port, code, "${Build.MANUFACTURER} ${Build.MODEL}")
        val info = client.info(f.host, f.port)
        val r = Receiver(info.name, f.host, f.port, token, info.mac)
        store.save(r)
        _ui.update { it.copy(receiver = r, pairing = null, message = null) }
        onVisible()
    }

    fun cancelPairing() = _ui.update { it.copy(pairing = null) }

    private fun pairing(block: suspend () -> Unit) {
        viewModelScope.launch {
            _ui.update { it.copy(busy = true, message = null) }
            try {
                block()
            } catch (e: Refused) {
                say(e.message)
            } catch (_: IOException) {
                say("Appareil injoignable. Vérifie que le téléphone est sur le même Wi-Fi.")
            } catch (_: IllegalArgumentException) {
                say("Cette adresse n'est pas valide.")
            } finally {
                _ui.update { it.copy(busy = false) }
            }
        }
    }

    // --- Mises à jour depuis le PC ---

    private fun checkUpdate() = viewModelScope.launch {
        if (_ui.value.download != null) return@launch
        val release = updater.check()
        _ui.update { it.copy(release = release) }
    }

    fun openPcs() {
        pcJob?.cancel()
        _ui.update { it.copy(pcs = emptyList()) }
        pcJob = viewModelScope.launch {
            discover(getApplication(), PC_SERVICE).catch { }.collect { f ->
                val name = runCatching { client.pcInfo(f.host, f.port).first }.getOrNull() ?: return@collect
                _ui.update { s -> s.copy(pcs = s.pcs?.filter { it.host != f.host }?.plus(f.copy(name = name))) }
            }
        }
    }

    fun closePcs() {
        pcJob?.cancel()
        _ui.update { it.copy(pcs = null, pcPairing = null) }
    }

    fun choosePc(f: Found) = pairing {
        client.pairStart(f.host, f.port)
        pcJob?.cancel()
        _ui.update { it.copy(pcs = null, pcPairing = f) }
    }

    fun finishPc(code: String) = pairing {
        val f = _ui.value.pcPairing ?: return@pairing
        val token = client.pairFinish(f.host, f.port, code, "${Build.MANUFACTURER} ${Build.MODEL}")
        val (name, id) = client.pcInfo(f.host, f.port)
        updater.save(Pc(name, id, f.host, f.port, token))
        val release = updater.check()
        _ui.update { it.copy(pcPairing = null, release = release) }
        say(if (release == null) "PC associé. RustyCast est à jour." else "PC associé.")
    }

    fun install() {
        val release = _ui.value.release ?: return
        if (_ui.value.download != null) return
        _ui.update { it.copy(download = 0f) }
        viewModelScope.launch {
            try {
                val file = updater.download(release) { p -> _ui.update { it.copy(download = p) } }
                getApplication<Application>().startActivity(updater.installIntent(file))
            } catch (e: BadApk) {
                say(e.message)
            } catch (e: Refused) {
                say(e.message)
            } catch (_: IOException) {
                say("Le PC ne répond plus. Réessaie quand il est allumé.")
            } catch (_: ActivityNotFoundException) {
                say("Ce téléphone ne permet pas d'installer la mise à jour.")
            } finally {
                _ui.update { it.copy(download = null) }
            }
        }
    }

    // --- Télécommande ---

    fun upload(uri: android.net.Uri) {
        val r = _ui.value.receiver ?: return
        if (_ui.value.upload != null) return
        _ui.update { it.copy(upload = -1) }
        viewModelScope.launch {
            try {
                client.upload(r, getApplication<Application>(), uri) { p -> _ui.update { it.copy(upload = p) } }
                say("Média envoyé au récepteur.")
            } catch (e: CancellationException) { throw e }
            catch (e: Refused) { say(if (e.status == 404) "Mets à jour le récepteur RustyCast." else e.message) }
            catch (_: Exception) { say("Envoi impossible. Vérifie le fichier et la connexion au récepteur.") }
            finally { _ui.update { it.copy(upload = null) } }
        }
    }

    fun share(url: String?) {
        if (url == null) say("Aucun lien trouvé dans ce partage.") else _ui.update { it.copy(shared = url) }
    }

    fun dismissShare() = _ui.update { it.copy(shared = null) }

    fun cast(url: String, queue: Boolean) {
        dismissShare()
        viewModelScope.launch {
            val title = if (queue && isYouTube(url)) withTimeoutOrNull(3000) { client.youTubeTitle(url) } else null
            deliver(if (queue) "queue" else "play", link(url, title), wake = true)
        }
    }

    fun send(name: String, value: Any? = null) {
        viewModelScope.launch { deliver("command", command(name, value), wake = false) }
    }

    fun volume(value: Int) {
        val v = value.coerceIn(0, 100)
        _ui.update { it.copy(cast = it.cast.copy(volume = v)) }
        volumeJob?.cancel()
        volumeJob = viewModelScope.launch {
            delay(60)
            deliver("command", command("volume", v), wake = false)
        }
    }

    fun openWifi() {
        val r = _ui.value.receiver ?: return
        viewModelScope.launch {
            val name = withTimeoutOrNull(5000) { runCatching { client.wifi(r) }.getOrNull() }.orEmpty()
            _ui.update { it.copy(wifiEdit = name) }
        }
    }

    fun closeWifi() = _ui.update { it.copy(wifiEdit = null) }

    /** Un nom vide retire le Wi-Fi enregistré. */
    fun saveWifi(ssid: String, password: String) {
        closeWifi()
        viewModelScope.launch { deliver("wifi", JSONObject().put("ssid", ssid).put("password", password).toString(), wake = false) }
    }

    fun wake() {
        viewModelScope.launch { deliver("command", command("wake"), wake = true) }
    }

    private suspend fun deliver(path: String, body: String, wake: Boolean) {
        val first = attempt(path, body)
        if (first == Attempt.Done) return
        if (!wake) return say("Récepteur injoignable.")
        val mac = _ui.value.receiver?.mac ?: return say("Récepteur injoignable, et son adresse de réveil est inconnue.")
        _ui.update { it.copy(link = Link.Waking) }
        val woke = withTimeoutOrNull(WAKE_TIMEOUT_MS) {
            while (true) {
                withContext(Dispatchers.IO) { runCatching { sendMagicPacket(mac) } }
                delay(2500)
                if (attempt(path, body) == Attempt.Done) break
            }
            true
        }
        if (woke == null) {
            _ui.update { it.copy(link = Link.Offline) }
            say("Le récepteur ne se réveille pas. Vérifie qu'il est branché, avec son câble réseau.")
        } else if (_ui.value.link == Link.Waking) {
            _ui.update { it.copy(link = Link.Connecting) }
        }
    }

    private enum class Attempt { Done, Unreachable }

    private suspend fun attempt(path: String, body: String): Attempt {
        val r = _ui.value.receiver ?: return Attempt.Done
        return try {
            client.post(r, path, body)
            Attempt.Done
        } catch (e: CancellationException) {
            throw e
        } catch (e: Refused) {
            if (e.status == 401) forget(e.message) else say(e.message)
            Attempt.Done
        } catch (_: IOException) {
            Attempt.Unreachable
        }
    }

    private fun say(text: String?) = _ui.update { it.copy(message = text) }
    fun messageShown() = say(null)
}
