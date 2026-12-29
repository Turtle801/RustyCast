package fr.nova.novacast

import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.content.FileProvider
import androidx.core.content.edit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.catch
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import java.io.File
import java.io.IOException

/** PC associé pour les mises à jour. `id` le reconnaît même si son adresse change. */
data class Pc(val name: String, val id: String, val host: String, val port: Int, val token: String)

data class Release(val code: Long, val name: String, val size: Long, val sha256: String)

/** Le fichier reçu ne doit pas être installé. */
class BadApk(message: String) : Exception(message)

fun parseRelease(json: String): Release {
    val o = JSONObject(json)
    return Release(o.getLong("version_code"), o.getString("version_name"), o.getLong("size"), o.getString("sha256"))
}

/** Raison de refuser un APK, ou `null` s'il remplace bien l'appli installée. */
fun refusal(installed: ApkId, received: ApkId?): String? = when {
    received == null -> "Le fichier reçu n'est pas une appli valide."
    received.packageName != installed.packageName -> "Le fichier reçu est une autre appli."
    received.version <= installed.version -> "Le fichier reçu n'est pas plus récent."
    received.signers.isEmpty() || received.signers != installed.signers -> "Le fichier reçu n'est pas signé avec ta clé."
    else -> null
}

data class ApkId(val packageName: String, val version: Long, val signers: Set<String>)

class Updater(private val context: Context, private val client: Client) {
    private val prefs = context.getSharedPreferences("pc", Context.MODE_PRIVATE)

    fun load(): Pc? {
        val token = prefs.getString("token", null) ?: return null
        return Pc(prefs.getString("name", "")!!, prefs.getString("id", "")!!, prefs.getString("host", "")!!, prefs.getInt("port", 8790), token)
    }

    fun save(pc: Pc) = prefs.edit {
        putString("name", pc.name).putString("id", pc.id).putString("host", pc.host).putInt("port", pc.port).putString("token", pc.token)
    }

    fun forget() = prefs.edit { clear() }

    /** Version plus récente proposée par le PC. Un PC éteint ou absent ne donne rien, sans erreur. */
    suspend fun check(): Release? {
        val pc = load() ?: return null
        return withTimeoutOrNull(2000) {
            val release = ask(pc) ?: find(pc.id)?.let { f ->
                val moved = pc.copy(host = f.host, port = f.port)
                ask(moved)?.also { save(moved) }
            }
            release?.takeIf { it.code > BuildConfig.VERSION_CODE }
        }
    }

    private suspend fun ask(pc: Pc): Release? = try {
        client.release(pc)
    } catch (e: Refused) {
        if (e.status == 401) forget()
        null
    } catch (_: IOException) {
        null
    }

    private suspend fun find(id: String): Found? = discover(context, PC_SERVICE).catch { }.first { f ->
        try { client.pcInfo(f.host, f.port).second == id } catch (_: IOException) { false } catch (_: Refused) { false }
    }

    /** Télécharge et contrôle l'APK. Android demandera encore confirmation avant de l'installer. */
    suspend fun download(release: Release, progress: (Float) -> Unit): File = withContext(Dispatchers.IO) {
        val pc = load() ?: throw BadApk("Associe de nouveau ce téléphone au PC.")
        val file = File(context.cacheDir, "update/RustyCast.apk").apply { parentFile!!.mkdirs() }
        try {
            if (client.apk(pc, release.size, file, progress) != release.sha256) throw BadApk("Le téléchargement est abîmé. Réessaie.")
            refusal(installed(), received(file))?.let { throw BadApk(it) }
            file
        } catch (e: Exception) {
            file.delete()
            throw e
        }
    }

    fun installIntent(file: File): Intent = Intent(Intent.ACTION_VIEW)
        .setDataAndType(FileProvider.getUriForFile(context, "${context.packageName}.update", file), "application/vnd.android.package-archive")
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)

    @Suppress("DEPRECATION")
    // Selon la version, Android ne remplit que l'un des deux champs pour un fichier APK.
    private val flags = PackageManager.GET_SIGNATURES or if (Build.VERSION.SDK_INT >= 28) PackageManager.GET_SIGNING_CERTIFICATES else 0

    private fun installed() = identity(context.packageManager.getPackageInfo(context.packageName, flags))
    private fun received(file: File) = context.packageManager.getPackageArchiveInfo(file.path, flags)?.let(::identity)

    @Suppress("DEPRECATION")
    private fun identity(p: PackageInfo): ApkId {
        val signers = (if (Build.VERSION.SDK_INT >= 28) p.signingInfo?.apkContentsSigners else null) ?: p.signatures
        val version = if (Build.VERSION.SDK_INT >= 28) p.longVersionCode else p.versionCode.toLong()
        return ApkId(p.packageName, version, signers.orEmpty().map { it.toCharsString() }.toSet())
    }
}
