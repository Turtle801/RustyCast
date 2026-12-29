package fr.nova.novacast

import android.Manifest
import android.app.Activity
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.provider.Settings
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.RequiresApi
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.ContextCompat
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
fun PhoneMenu(cast: CastState, close: () -> Unit, stream: () -> Unit, file: () -> Unit) {
    val idle = cast.playback == Playback.Idle && cast.queue.isEmpty()
    AlertDialog(onDismissRequest = close, title = { Text("Depuis le téléphone") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Button(stream, Modifier.fillMaxWidth().heightIn(min = 52.dp), enabled = idle && Build.VERSION.SDK_INT >= 29) {
                    Text("Diffuser le son d’une appli")
                }
                Text(when {
                    Build.VERSION.SDK_INT < 29 -> "Android 10 ou plus récent est nécessaire."
                    !idle -> "Disponible quand le récepteur et la file sont libres."
                    else -> "En direct, avec le titre et la pochette si disponibles."
                }, fontSize = 14.sp)
                HorizontalDivider()
                OutlinedButton(file, Modifier.fillMaxWidth().heightIn(min = 52.dp)) { Text("Envoyer un fichier") }
                Text(if (idle) "Musique, vidéo ou photo · 512 Mio maximum." else "Ajoute une musique, une vidéo ou une photo à la file.", fontSize = 14.sp)
            }
        }, confirmButton = { TextButton(close) { Text("Fermer") } })
}

@RequiresApi(29)
@Composable
fun PhonePicker(close: () -> Unit) {
    val context = LocalContext.current
    var source by rememberSaveable { mutableStateOf("") }
    fun note(s: String) = Toast.makeText(context,s,Toast.LENGTH_LONG).show()
    val projection = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        if (result.resultCode == Activity.RESULT_OK && result.data != null && source.isNotBlank()) {
            SoundService.stop(context)
            val request = Intent(context,PhoneService::class.java).putExtra("source",source).putExtra("consent",result.data)
            runCatching { ContextCompat.startForegroundService(context,request) }.onFailure { note("Diffusion indisponible sur ce téléphone.") }
            close()
        } else note("Diffusion annulée.")
    }
    val permissions = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        if (ContextCompat.checkSelfPermission(context,Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            runCatching { projection.launch(context.getSystemService(MediaProjectionManager::class.java).createScreenCaptureIntent()) }
                .onFailure { note("Le partage audio est indisponible.") }
        } else note("Android demande l’autorisation audio pour diffuser le son interne.")
    }
    androidx.activity.compose.BackHandler(onBack = close)
    val component = ComponentName(context,MediaAccess::class.java)
    fun allowed() = context.getSystemService(NotificationManager::class.java).isNotificationListenerAccessGranted(component)
    var access by remember { mutableStateOf(allowed()) }
    var help by rememberSaveable { mutableStateOf(false) }
    if (help && !access) {
        AlertDialog(
            onDismissRequest = { help = false },
            title = { Text("Paramètre restreint") },
            text = { Text("Android protège l’accès aux notifications. Si tu fais confiance à cette version de RustyCast, ouvre sa fiche, touche ⋮ puis « Autoriser les paramètres restreints ». Reviens ici et touche « Activer les titres et pochettes ». Tu peux aussi diffuser sans cet accès.") },
            confirmButton = {
                TextButton({
                    help = false
                    runCatching {
                        context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                            android.net.Uri.fromParts("package", context.packageName, null)))
                    }.onFailure { note("Ouvre Paramètres → Applications → RustyCast.") }
                }) { Text("Ouvrir la fiche") }
            },
            dismissButton = { TextButton({ help = false }) { Text("Fermer") } }
        )
    }
    val settings = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        access = allowed()
        if (!access && Build.VERSION.SDK_INT >= 33) help = true
    }
    var query by remember { mutableStateOf("") }
    val apps by produceState<List<Pair<String,String>>?>(null) {
        value = withContext(Dispatchers.IO) {
            val pm = context.packageManager
            val intent = Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
            pm.queryIntentActivities(intent,0).map { it.activityInfo.packageName to it.loadLabel(pm).toString() }
                .filter { it.first != context.packageName }.distinctBy { it.first }.sortedBy { it.second.lowercase() }
        }
    }
    Column(Modifier.fillMaxSize().padding(20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
            Text("Choisis une appli", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
            TextButton(close) { Text("Annuler") }
        }
        OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth(), label = { Text("Rechercher") }, singleLine = true)
        val matches = apps?.filter { it.second.contains(query,true) }.orEmpty()
        LazyColumn(Modifier.weight(1f)) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(vertical = 10.dp)) {
                Text("Seul le son interne de l’appli choisie est transmis. Certaines applis bloquent la capture. Lance ensuite ta musique dans cette appli.", fontSize = 14.sp)
                if (!access) {
                    Text("Facultatif · Android demande l’accès aux notifications pour lire le titre et la pochette du lecteur.", fontSize = 13.sp)
                    TextButton({
                        runCatching { settings.launch(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)) }
                            .onFailure { note("Ouvre l’accès aux notifications dans les réglages Android.") }
                    }) { Text("Activer les titres et pochettes") }
                    if (Build.VERSION.SDK_INT >= 33) {
                        TextButton({ help = true }) { Text("Paramètre restreint ?") }
                    }
                } else Text("Titres et pochettes activés", color = MaterialTheme.colorScheme.primary)
                }
                if (apps == null) Text("Recherche des applis…") else if (matches.isEmpty()) Text("Aucune appli trouvée.")
            }
                    items(matches, key = { it.first }) { (pkg,label) ->
                        TextButton({
                            source = pkg
                            val grants = mutableListOf(Manifest.permission.RECORD_AUDIO)
                            if (Build.VERSION.SDK_INT >= 33) grants.add(Manifest.permission.POST_NOTIFICATIONS)
                            permissions.launch(grants.toTypedArray())
                        },Modifier.fillMaxWidth()) { Text(label,Modifier.weight(1f)) }
                    }
        }
    }
}
