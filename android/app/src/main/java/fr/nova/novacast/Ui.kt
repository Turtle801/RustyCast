package fr.nova.novacast

import android.Manifest
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt

private val Ink = Color(0xFF12141A)
private val Panel = Color(0xFF1C1F27)
private val Raised = Color(0xFF2A2E39)
private val Paper = Color(0xFFF7F6F2)
private val Mist = Color(0xFFA9B0BD)
private val Amber = Color(0xFFFFC85C)

private val Colors = darkColorScheme(
    primary = Amber, onPrimary = Ink, background = Ink, onBackground = Paper, surface = Ink, onSurface = Paper,
    surfaceVariant = Raised, onSurfaceVariant = Mist, surfaceContainerLow = Panel, surfaceContainerHigh = Panel,
    surfaceContainerHighest = Raised, outline = Color(0xFF565D6C), secondaryContainer = Raised, onSecondaryContainer = Paper,
)

/** Actions de l'interface, séparées du modèle pour pouvoir dessiner les écrans dans les tests. */
interface Actions {
    fun send(name: String, value: Any? = null)
    fun volume(value: Int)
    fun cast(url: String, queue: Boolean)
    fun wake()
    fun forget()
    fun openPcs()
    fun install()
    fun openWifi()
    fun soundHere(on: Boolean)
    fun soundDelay(ms: Int)
    fun chooseMedia() {}
}

@Composable
fun RustyCastTheme(content: @Composable () -> Unit) = MaterialTheme(colorScheme = Colors, content = content)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RustyCastApp(ui: UiState, vm: CastViewModel) = RustyCastTheme {
    val snack = remember { SnackbarHostState() }
    LaunchedEffect(ui.message) {
        ui.message?.let {
            snack.showSnackbar(it)
            vm.messageShown()
        }
    }
    // Refusée, le son marche quand même, sans bouton dans les notifications.
    val notify = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri?.let(vm::upload)
    }
    val actions = remember(vm) {
        object : Actions {
            override fun send(name: String, value: Any?) = vm.send(name, value)
            override fun volume(value: Int) = vm.volume(value)
            override fun cast(url: String, queue: Boolean) = vm.cast(url, queue)
            override fun chooseMedia() = picker.launch(arrayOf("audio/*", "video/*", "image/*"))
            override fun wake() = vm.wake()
            override fun forget() = vm.forget()
            override fun openPcs() = vm.openPcs()
            override fun install() = vm.install()
            override fun openWifi() = vm.openWifi()
            override fun soundHere(on: Boolean) {
                vm.soundHere(on)
                if (on && Build.VERSION.SDK_INT >= 33) notify.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
            override fun soundDelay(ms: Int) = vm.soundDelay(ms)
        }
    }
    Scaffold(snackbarHost = { SnackbarHost(snack) }, containerColor = Ink) { pad ->
        Box(Modifier.padding(pad).consumeWindowInsets(pad).imePadding()) {
            when {
                ui.pcPairing != null -> CodeScreen(ui.pcPairing.name, ui.busy, vm::finishPc, vm::closePcs, "Il apparaît dans la fenêtre RustyCast du PC ${ui.pcPairing.name}, pendant 2 minutes.")
                ui.receiver != null -> RemoteScreen(ui, actions)
                ui.pairing != null -> CodeScreen(ui.pairing.name, ui.busy, vm::finishPairing, vm::cancelPairing)
                else -> FindScreen(ui.found, ui.busy, { vm.choose(it.host, it.port, it.name) }, { vm.choose(it) })
            }
        }
    }
    if (ui.wifiEdit != null) WifiDialog(ui.wifiEdit, ui.cast.wifi != null, vm::closeWifi, vm::saveWifi)
    if (ui.pcs != null) ModalBottomSheet(onDismissRequest = vm::closePcs) { PcList(ui.pcs, ui.busy, vm::choosePc) }
    if (ui.shared != null && ui.receiver != null) {
        ModalBottomSheet(onDismissRequest = vm::dismissShare) {
            Column(Modifier.padding(horizontal = 24.dp).padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Envoyer vers ${ui.receiver.name}", style = MaterialTheme.typography.titleLarge)
                Text(ui.shared, color = Mist, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Spacer(Modifier.height(4.dp))
                BigButton("Lire maintenant") { vm.cast(ui.shared, queue = false) }
                QuietButton("Ajouter à la file") { vm.cast(ui.shared, queue = true) }
            }
        }
    }
}

@Composable
private fun BigButton(text: String, enabled: Boolean = true, onClick: () -> Unit) =
    Button(onClick, Modifier.fillMaxWidth().height(56.dp), enabled, shape = RoundedCornerShape(16.dp)) {
        Text(text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
    }

@Composable
private fun QuietButton(text: String, onClick: () -> Unit) =
    FilledTonalButton(onClick, Modifier.fillMaxWidth().height(56.dp), shape = RoundedCornerShape(16.dp)) { Text(text, fontSize = 17.sp) }

// --- Association ---

@Composable
fun FindScreen(found: List<Found>, busy: Boolean, onPick: (Found) -> Unit, onAddress: (String) -> Unit) {
    var address by rememberSaveable { mutableStateOf("") }
    Column(Modifier.fillMaxSize().padding(24.dp)) {
        Text("Choisis ton récepteur", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
        Text("Le téléphone doit être sur le même Wi-Fi que lui.", color = Mist, modifier = Modifier.padding(top = 8.dp, bottom = 24.dp))
        LazyColumn(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            items(found, key = { it.host }) { f ->
                Column(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Panel).clickable(!busy) { onPick(f) }.padding(20.dp)
                ) {
                    Text(f.name, fontSize = 18.sp, fontWeight = FontWeight.Medium)
                    Text(f.host, color = Mist)
                }
            }
            if (found.isEmpty()) item {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                    CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                    Text("Recherche en cours…", color = Mist)
                }
            }
        }
        OutlinedTextField(
            address, { address = it.trim() }, Modifier.fillMaxWidth(), label = { Text("Ou saisis son adresse IP") }, singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go),
            keyboardActions = KeyboardActions(onGo = { if (address.isNotEmpty()) onAddress(address) }),
        )
        Spacer(Modifier.height(12.dp))
        BigButton("Se connecter", enabled = address.isNotEmpty() && !busy) { onAddress(address) }
    }
}

@Composable
fun CodeScreen(
    name: String, busy: Boolean, onCode: (String) -> Unit, onCancel: () -> Unit,
    where: String = "Il apparaît sur l'écran relié à $name, pendant 2 minutes.",
) {
    var code by rememberSaveable { mutableStateOf("") }
    Column(Modifier.fillMaxSize().padding(24.dp)) {
        Text("Saisis le code affiché", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
        Text(where, color = Mist, modifier = Modifier.padding(top = 8.dp, bottom = 24.dp))
        OutlinedTextField(
            code, { new -> code = new.filter(Char::isDigit).take(6); if (code.length == 6) onCode(code) },
            Modifier.fillMaxWidth(), singleLine = true, enabled = !busy, label = { Text("Code à 6 chiffres") },
            textStyle = TextStyle(fontSize = 32.sp, letterSpacing = 8.sp, textAlign = TextAlign.Center, color = Paper),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
        )
        Spacer(Modifier.weight(1f))
        BigButton("Associer", enabled = code.length == 6 && !busy) { onCode(code) }
        TextButton(onCancel, Modifier.fillMaxWidth().height(56.dp)) { Text("Annuler") }
    }
}

@Composable
fun PcList(pcs: List<Found>, busy: Boolean, onPick: (Found) -> Unit) {
    Column(Modifier.padding(horizontal = 24.dp).padding(bottom = 24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Mises à jour depuis le PC", style = MaterialTheme.typography.titleLarge)
        Text("Ouvre RustyCast sur ton PC, puis choisis-le ici. Une seule association suffit.", color = Mist)
        pcs.forEach { f ->
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Raised).clickable(!busy) { onPick(f) }.padding(20.dp)) {
                Text(f.name, fontSize = 18.sp, fontWeight = FontWeight.Medium)
                Text(f.host, color = Mist)
            }
        }
        if (pcs.isEmpty()) Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
            Text("Recherche en cours…", color = Mist)
        }
    }
}

@Composable
private fun UpdateBanner(release: Release, download: Float?, onInstall: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(top = 16.dp).clip(RoundedCornerShape(16.dp)).background(Panel).padding(start = 20.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text("Mise à jour disponible", fontWeight = FontWeight.Medium)
            Text(if (download == null) "Version ${release.name}" else "Téléchargement : ${(download * 100).toInt()} %", color = Mist, fontSize = 14.sp)
        }
        TextButton(onInstall, enabled = download == null) { Text("Installer") }
    }
}

// --- Télécommande ---

@Composable
fun RemoteScreen(ui: UiState, actions: Actions) {
    val cast = ui.cast
    var choose by rememberSaveable { mutableStateOf(false) }
    if (Build.VERSION.SDK_INT >= 29 && choose) {
        PhonePicker { choose = false }
        return
    }
    val online = ui.link == Link.Connected
    val awake = online && cast.power == PowerMode.Active
    var adding by rememberSaveable { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }

    Column(Modifier.fillMaxSize().padding(horizontal = 24.dp, vertical = 16.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).clickable { menu = true }) {
                Text(ui.receiver?.name ?: "RustyCast", fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
                Text(status(ui), color = if (awake) Mist else Amber, fontSize = 14.sp)
                DropdownMenu(menu, { menu = false }) {
                    DropdownMenuItem({ Text("Mises à jour depuis le PC") }, { menu = false; actions.openPcs() })
                    DropdownMenuItem({ Text("Oublier ce récepteur") }, { menu = false; actions.forget() })
                }
            }
            IconButton({ adding = true }, Modifier.size(48.dp)) { Icon(painterResource(R.drawable.ic_add), "Ajouter un lien") }
            IconButton({ if (awake) actions.send("sleep") else actions.wake() }, Modifier.size(48.dp), enabled = ui.link != Link.Waking) {
                Icon(painterResource(R.drawable.ic_power), if (awake) "Mettre en veille" else "Réveiller", tint = if (awake) Mist else Amber)
            }
        }

        if (ui.release != null) UpdateBanner(ui.release, ui.download, actions::install)
        if (awake) Queue(cast, actions, Modifier.weight(1f), ui.upload, ui.sharing) { choose = true } else Spacer(Modifier.weight(1f))

        if (awake) Player(ui, actions) else Asleep(ui, actions)
    }
    if (adding) AddDialog({ adding = false }) { url, queue -> adding = false; actions.cast(url, queue) }
}

private fun status(ui: UiState) = when (ui.link) {
    Link.Connecting -> "Connexion…"
    Link.Waking -> "Réveil en cours…"
    Link.Offline -> "Injoignable"
    Link.Connected -> when (ui.cast.power) {
        PowerMode.Active -> "Connecté"
        PowerMode.Light -> "En veille"
        PowerMode.Deep -> "S'endort"
    }
}

@Composable
private fun Queue(cast: CastState, actions: Actions, modifier: Modifier, upload: Int?, sharing: Boolean, pick: () -> Unit) {
    var menu by rememberSaveable { mutableStateOf(false) }
    val context = androidx.compose.ui.platform.LocalContext.current
    if (menu) PhoneMenu(cast, { menu = false }, { menu = false; pick() }, { menu = false; actions.chooseMedia() })
    LazyColumn(modifier.padding(top = 16.dp, bottom = 12.dp)) {
        item(key = "media") {
            OutlinedButton({
                if (sharing && Build.VERSION.SDK_INT >= 29) context.stopService(android.content.Intent(context,PhoneService::class.java))
                else menu = true
            }, Modifier.fillMaxWidth().padding(bottom = 10.dp), enabled = sharing || (upload == null && cast.playback != Playback.Casting)) {
                Text(when {
                    sharing -> "Arrêter la diffusion audio"
                    upload == null -> "Diffuser depuis le téléphone"
                    upload < 0 -> "Envoi en cours…"
                    else -> "Envoi · $upload %"
                })
            }
        }
        item(key = "fete") { PartyCard(cast, actions) }
        if (cast.queue.isNotEmpty()) item(key = "titre") {
            Text("À suivre (${cast.queue.size})", color = Mist, fontSize = 14.sp, modifier = Modifier.padding(top = 20.dp, bottom = 4.dp))
        }
        itemsIndexed(cast.queue, key = { _, q -> q.id }) { i, q -> QueueRow(i, cast.queue.lastIndex, q, actions) }
    }
}

@Composable
private fun QueueRow(index: Int, last: Int, q: QueueItem, actions: Actions) {
    var menu by remember { mutableStateOf(false) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f).clickable(onClickLabel = "Gérer") { menu = true }.heightIn(min = 56.dp).padding(vertical = 8.dp), Arrangement.Center) {
            Text(q.title, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (q.by != null) Text(if (q.by.isEmpty()) "Un invité" else q.by, color = Mist, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            DropdownMenu(menu, { menu = false }) {
                DropdownMenuItem({ Text("Lire maintenant") }, { menu = false; actions.send("play_now", q.id) })
                if (index > 1) DropdownMenuItem({ Text("Passer en premier") }, { menu = false; actions.send("move", move(q.id, 0)) })
                if (index > 0) DropdownMenuItem({ Text("Monter") }, { menu = false; actions.send("move", move(q.id, index - 1)) })
                if (index < last) DropdownMenuItem({ Text("Descendre") }, { menu = false; actions.send("move", move(q.id, index + 1)) })
            }
        }
        IconButton({ actions.send("remove", q.id) }, Modifier.size(48.dp)) {
            Icon(painterResource(R.drawable.ic_close), "Retirer ${q.title}", Modifier.size(18.dp), tint = Mist)
        }
    }
    HorizontalDivider(color = Raised)
}

// --- Mode fête ---

@Composable
private fun PartyCard(cast: CastState, actions: Actions) {
    val party = cast.party
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(Panel).padding(vertical = 4.dp)) {
        SwitchRow("Mode fête", if (party == null) "Tes invités ajoutent leur musique" else null, party != null) { actions.send("party", it) }
        if (party != null) {
            val event = party.newYear
            val next = java.time.Year.now().value + 1
            fun updateYear(year: Int, always: Boolean) {
                actions.send("new_year", org.json.JSONObject().put("year", year).put("always", always))
            }
            SwitchRow("Nouvel An", "Décompte et animation à minuit", event != null) {
                if (it) updateYear(next, false) else actions.send("new_year", org.json.JSONObject.NULL)
            }
            if (event != null) {
                Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), Arrangement.SpaceBetween, Alignment.CenterVertically) {
                    TextButton({ updateYear(event.year - 1, event.always) }, enabled = event.year > next) { Text("−") }
                    Text("1ᵉʳ janvier ${event.year}", color = Amber, fontWeight = FontWeight.Bold)
                    TextButton({ updateYear(event.year + 1, event.always) }, enabled = event.year < 9999) { Text("+") }
                }
                SwitchRow("Toujours afficher", if (event.always) "Dès maintenant" else "Automatique · 2 h avant minuit", event.always) {
                    updateYear(event.year, it)
                }
                Text("Heure du récepteur · écran maintenu allumé", color = Mist, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 20.dp))
            }
            SwitchRow("QR codes sur l'écran", null, party.qr) { actions.send("party_qr", it) }
            Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 20.dp, end = 8.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("QR code du Wi-Fi")
                    Text(cast.wifi ?: "Pas encore réglé", color = if (cast.wifi == null) Amber else Mist, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                TextButton(actions::openWifi) { Text(if (cast.wifi == null) "Régler" else "Modifier") }
            }
        }
    }
}

@Composable
private fun SwitchRow(title: String, note: String?, on: Boolean, onChange: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().toggleable(on, role = Role.Switch, onValueChange = onChange).heightIn(min = 56.dp).padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(title)
            if (note != null) Text(note, color = Mist, fontSize = 14.sp)
        }
        Switch(on, null)
    }
}

@Composable
fun WifiFields(ssid: String, onSsid: (String) -> Unit, password: String, onPassword: (String) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Toute personne qui scanne le QR code pourra lire ce mot de passe.", color = Mist)
        OutlinedTextField(ssid, onSsid, label = { Text("Nom du Wi-Fi") }, singleLine = true)
        OutlinedTextField(
            password, onPassword, label = { Text("Mot de passe") }, singleLine = true,
            supportingText = { Text("Laisse vide si le Wi-Fi est ouvert.") },
            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
        )
    }
}

@Composable
fun WifiDialog(suggested: String, saved: Boolean, onClose: () -> Unit, onSave: (String, String) -> Unit) {
    var ssid by rememberSaveable { mutableStateOf(suggested) }
    var password by rememberSaveable { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Wi-Fi des invités") },
        text = {
            WifiFields(ssid, { ssid = it }, password, { password = it })
        },
        confirmButton = { TextButton({ onSave(ssid, password) }, enabled = wifiValid(ssid, password)) { Text("Enregistrer") } },
        dismissButton = {
            if (saved) TextButton({ onSave("", "") }) { Text("Retirer") } else TextButton(onClose) { Text("Annuler") }
        },
    )
}

@Composable
private fun Asleep(ui: UiState, actions: Actions) {
    val waking = ui.link == Link.Waking
    Text(
        when {
            waking -> "Le récepteur démarre. Ça peut prendre une trentaine de secondes."
            ui.link == Link.Connecting -> "Connexion au récepteur…"
            ui.link == Link.Offline -> "Le récepteur est éteint, endormi ou hors du réseau."
            else -> "L'écran est éteint. Partage une vidéo ou réveille-le."
        },
        color = Mist, modifier = Modifier.padding(bottom = 20.dp),
    )
    BigButton(if (waking) "Réveil en cours…" else "Réveiller", enabled = !waking && ui.link != Link.Connecting, onClick = actions::wake)
    Spacer(Modifier.height(24.dp))
}

@Composable
private fun Player(ui: UiState, actions: Actions) {
    val cast = ui.cast
    val active = cast.playback == Playback.Playing || cast.playback == Playback.Paused
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        ui.cover?.let {
            androidx.compose.foundation.Image(it.asImageBitmap(), "Pochette du morceau", Modifier.size(76.dp).clip(RoundedCornerShape(12.dp)))
        }
        Column(Modifier.weight(1f)) {
    Text(
        cast.title ?: "Rien en lecture", style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.SemiBold,
        maxLines = 3, overflow = TextOverflow.Ellipsis, color = if (cast.title == null) Mist else Paper,
    )
    cast.artist?.let { Text(it, color = Amber, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
    }
    val note = when {
        cast.error != null -> cast.error
        ui.sharing -> "Touches ± du téléphone pour le son local · curseur pour le récepteur."
        cast.playback == Playback.Casting && cast.live -> "Son du téléphone · contrôle la lecture dans l’appli source."
        cast.playback == Playback.Casting -> "Le PC envoie son image et son son. Arrête la diffusion ici ou sur le PC."
        cast.party != null && cast.playback == Playback.Idle && cast.queue.isNotEmpty() -> "Touche Suivant pour relancer la liste."
        cast.playback == Playback.Idle -> "Dans YouTube ou ton navigateur, touche Partager puis RustyCast."
        else -> null
    }
    if (note != null) Text(note, color = if (cast.error != null) Amber else Mist, modifier = Modifier.padding(top = 8.dp))
    Spacer(Modifier.height(20.dp))

    Progress(cast, active) { actions.send("seek_to", it) }
    Spacer(Modifier.height(12.dp))

    Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
        Control(R.drawable.ic_stop, "Arrêter", cast.playback != Playback.Idle) { actions.send("stop") }
        Control(R.drawable.ic_back, "Reculer de 10 secondes", active && !cast.live, "10") { actions.send("seek_by", -10) }
        FilledIconButton({ actions.send("toggle") }, Modifier.size(84.dp), enabled = active, shape = CircleShape) {
            if (cast.playback == Playback.Loading) CircularProgressIndicator(Modifier.size(34.dp), strokeWidth = 3.dp)
            else {
                val playing = cast.playback == Playback.Playing
                Icon(painterResource(if (playing) R.drawable.ic_pause else R.drawable.ic_play), if (playing) "Pause" else "Lecture", Modifier.size(42.dp))
            }
        }
        Control(R.drawable.ic_forward, "Avancer de 10 secondes", active && !cast.live, "10") { actions.send("seek_by", 10) }
        Control(R.drawable.ic_next, "Suivant", cast.queue.isNotEmpty()) { actions.send("next") }
    }
    Spacer(Modifier.height(20.dp))

    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Icon(painterResource(R.drawable.ic_volume), "Volume", tint = Mist)
        Slider(cast.volume.toFloat(), { actions.volume(it.toInt()) }, Modifier.weight(1f), valueRange = 0f..100f)
        Text("${cast.volume}", Modifier.width(32.dp), textAlign = TextAlign.End, color = Mist)
    }
    SoundRow(ui, actions)
}

@Composable
private fun SoundRow(ui: UiState, actions: Actions) {
    var menu by remember { mutableStateOf(false) }
    var tuning by rememberSaveable { mutableStateOf(false) }
    val where = when {
        ui.soundHere -> "Son sur ce téléphone"
        ui.cast.sound.isNotEmpty() -> "Son sur ${ui.cast.sound.joinToString()}"
        else -> "Son sur le projecteur"
    }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Icon(painterResource(R.drawable.ic_speaker), null, tint = Mist)
        Text(where, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
        Box {
            TextButton({ menu = true }) { Text("Changer") }
            DropdownMenu(menu, { menu = false }) {
                DropdownMenuItem({ Text("Sur le projecteur") }, { menu = false; actions.soundHere(false) })
                if (!ui.sharing) DropdownMenuItem({ Text("Sur ce téléphone") }, { menu = false; actions.soundHere(true) })
                if (ui.soundHere) DropdownMenuItem({ Text("Régler le décalage") }, { menu = false; tuning = true })
            }
        }
    }
    if (tuning) DelayDialog(ui.soundDelay, { tuning = false }, actions::soundDelay)
}

@Composable
private fun DelayDialog(delay: Int, onClose: () -> Unit, onChange: (Int) -> Unit) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Décalage du son") },
        text = {
            Column {
                Text("Si le son est en retard sur l'image, glisse vers la gauche.", color = Mist)
                Slider(delay.toFloat(), { onChange((it / 10).roundToInt() * 10) }, valueRange = -500f..500f)
                Text("$delay ms", Modifier.fillMaxWidth(), textAlign = TextAlign.Center)
            }
        },
        confirmButton = { TextButton(onClose) { Text("Terminé") } },
        dismissButton = { TextButton({ onChange(0) }) { Text("Remettre à zéro") } },
    )
}

@Composable
private fun Progress(cast: CastState, active: Boolean, onSeek: (Double) -> Unit) {
    val duration = cast.duration?.takeIf { it > 0 && (!cast.live || cast.playback == Playback.Casting) }
    if (duration == null) {
        if (cast.live) Text("En direct", color = Amber)
        return
    }
    // Pendant le glissement, le doigt fait foi et non la position reçue.
    var drag by remember { mutableStateOf<Float?>(null) }
    val shown = drag ?: cast.position.toFloat().coerceAtMost(duration.toFloat())
    Slider(
        shown, { drag = it }, enabled = active, valueRange = 0f..duration.toFloat(),
        onValueChangeFinished = { drag?.let { onSeek(it.toDouble()) }; drag = null },
    )
    Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween) {
        Text(formatTime(shown.toDouble()), color = Mist, fontSize = 14.sp)
        Text(formatTime(duration), color = Mist, fontSize = 14.sp)
    }
}

@Composable
private fun Control(icon: Int, label: String, enabled: Boolean, caption: String? = null, onClick: () -> Unit) {
    IconButton(onClick, Modifier.size(56.dp), enabled) {
        Box(contentAlignment = Alignment.Center) {
            Icon(painterResource(icon), label, Modifier.size(34.dp))
            if (caption != null) Text(caption, fontSize = 9.sp, fontWeight = FontWeight.Bold, modifier = Modifier.padding(top = 5.dp))
        }
    }
}

@Composable
private fun AddDialog(onClose: () -> Unit, onCast: (String, Boolean) -> Unit) {
    var text by rememberSaveable { mutableStateOf("") }
    val url = extractUrl(text)
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Envoyer un lien") },
        text = {
            OutlinedTextField(
                text, { text = it }, label = { Text("Adresse de la vidéo") }, maxLines = 4,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri),
            )
        },
        confirmButton = { TextButton({ url?.let { onCast(it, false) } }, enabled = url != null) { Text("Lire") } },
        dismissButton = { TextButton({ url?.let { onCast(it, true) } }, enabled = url != null) { Text("Ajouter à la file") } },
    )
}
