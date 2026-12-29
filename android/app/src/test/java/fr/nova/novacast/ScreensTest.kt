package fr.nova.novacast

import android.graphics.Bitmap
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

/** Dessine les écrans dans build/screens et vérifie que les boutons envoient la bonne commande. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w393dp-h851dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ScreensTest {
    @get:Rule val rule = createComposeRule()
    private val sent = mutableListOf<String>()
    private val actions = object : Actions {
        override fun send(name: String, value: Any?) { sent += "$name $value" }
        override fun volume(value: Int) { sent += "volume" }
        override fun cast(url: String, queue: Boolean) { sent += "cast $url $queue" }
        override fun chooseMedia() { sent += "media" }
        override fun wake() { sent += "wake" }
        override fun forget() { sent += "forget" }
        override fun openPcs() { sent += "pcs" }
        override fun soundHere(on: Boolean) { sent += "sound $on" }
        override fun soundDelay(ms: Int) { sent += "delay" }
        override fun openWifi() { sent += "wifi" }
        override fun install() { sent += "install" }
    }
    private val receiver = Receiver("RustyCast", "192.168.1.42", 8787, "t", "00:24:8c:b3:91:29")
    private val playing = CastState(
        playback = Playback.Playing, title = "Big Buck Bunny 60fps 4K - Official Blender Foundation Short Film", position = 194.0, duration = 635.0,
        queue = listOf(QueueItem(1, "Comment fonctionne un sous-marin ?"), QueueItem(2, "Recette de la tarte tatin, version longue avec un titre qui déborde vraiment")),
    )

    private fun shot(name: String, content: @Composable () -> Unit) {
        rule.mainClock.autoAdvance = false
        rule.setContent { RustyCastTheme { Surface { Box(Modifier.fillMaxSize()) { content() } } } }
        rule.mainClock.advanceTimeBy(500)
        val out = File("build/screens/$name.png").apply { parentFile!!.mkdirs() }
        out.outputStream().use { rule.onRoot().captureToImage().asAndroidBitmap().compress(Bitmap.CompressFormat.PNG, 100, it) }
        rule.mainClock.autoAdvance = true
    }

    @Test fun remote() {
        shot("remote") { RemoteScreen(UiState(receiver, Link.Connected, playing), actions) }
        rule.onNodeWithContentDescription("Pause").performClick()
        rule.onNodeWithContentDescription("Reculer de 10 secondes").performClick()
        rule.onNodeWithContentDescription("Suivant").performClick()
        rule.onNodeWithContentDescription("Retirer Comment fonctionne un sous-marin ?").performClick()
        rule.onNodeWithContentDescription("Mettre en veille").performClick()
        assertEquals(listOf("toggle null", "seek_by -10", "next null", "remove 1", "sleep null"), sent)
    }

    @Test fun phoneMenu() {
        shot("phone") { RemoteScreen(UiState(receiver, Link.Connected, CastState()), actions) }
        rule.onNodeWithText("Diffuser depuis le téléphone").performClick()
        rule.onNodeWithText("Diffuser le son d’une appli").assertIsEnabled().performClick()
        rule.onNodeWithText("Choisis une appli").assertExists()
        rule.onNodeWithText("Paramètre restreint ?").performScrollTo().performClick()
        rule.onNodeWithText("Ouvrir la fiche").assertExists()
        rule.onNodeWithText("Fermer").performClick()
    }

    @Test fun midnight() {
        val cast = playing.copy(title = "Nuit d'hiver", artist = "Nova", party = Party(null, true, NewYear(2031, false)))
        shot("midnight") { RemoteScreen(UiState(receiver, Link.Connected, cast), actions) }
        rule.onNodeWithText("Diffuser depuis le téléphone").performClick()
        rule.onNodeWithText("Diffuser le son d’une appli").assertIsNotEnabled()
        rule.onNodeWithText("Envoyer un fichier").performClick()
        rule.onNodeWithText("Toujours afficher").performScrollTo().performClick()
        rule.onNodeWithText("+").performClick()
        rule.onNodeWithText("Nouvel An").performClick()
        assertEquals(listOf("media", "new_year {\"year\":2031,\"always\":true}", "new_year {\"year\":2032,\"always\":false}", "new_year null"), sent)
    }

    @Test fun party() {
        val cast = playing.copy(queue = listOf(QueueItem(1, "Daft Punk - One More Time", "Léa"), QueueItem(2, "Stromae - Alors on danse", ""), QueueItem(3, "Ma vidéo")), party = Party("http://192.168.1.42:8787/fete/x", true))
        shot("party") { RemoteScreen(UiState(receiver, Link.Connected, cast), actions) }
        rule.onNodeWithText("QR codes sur l'écran").performClick()
        rule.onNodeWithText("Régler").performClick()
        rule.onNodeWithText("Mode fête").performClick()
        rule.onNode(hasScrollToIndexAction()).performScrollToNode(hasText("Stromae - Alors on danse"))
        rule.onNodeWithText("Stromae - Alors on danse").performScrollTo().performClick()
        rule.onNodeWithText("Monter").performClick()
        assertEquals(listOf("party_qr false", "wifi", "party false", "move {\"id\":2,\"to\":0}"), sent)
    }

    @Test fun soundOutput() {
        shot("sound") { RemoteScreen(UiState(receiver, Link.Connected, playing, soundHere = true), actions) }
        rule.onNodeWithText("Son sur ce téléphone").assertExists()
        rule.onNodeWithText("Changer").performClick()
        rule.onNodeWithText("Régler le décalage").assertExists()
        rule.onNodeWithText("Sur le projecteur").performClick()
        rule.onNodeWithText("Changer").performClick()
        rule.onNodeWithText("Sur ce téléphone").performClick()
        assertEquals(listOf("sound false", "sound true"), sent)
    }

    @Test fun wifiFields() {
        var got = ""
        shot("wifi") { WifiFields("Maison", {}, "", { got = it }) }
        rule.onNodeWithText("Mot de passe").performTextInput("secrets de fete")
        assertEquals("secrets de fete", got)
    }

    @Test fun idleWithError() = shot("idle") {
        RemoteScreen(UiState(receiver, Link.Connected, CastState(error = "Cette vidéo demande une connexion à un compte.")), actions)
    }

    @Test fun asleep() {
        shot("asleep") { RemoteScreen(UiState(receiver, Link.Offline), actions) }
        rule.onNodeWithText("Réveiller").performClick()
        assertEquals(listOf("wake"), sent)
    }

    @Test fun castingWithUpdate() {
        val release = Release(3, "0.3.0", 1_500_000, "")
        shot("casting") { RemoteScreen(UiState(receiver, Link.Connected, CastState(playback = Playback.Casting, title = "Écran de BUREAU"), release = release), actions) }
        rule.onNodeWithText("Installer").performClick()
        rule.onNodeWithContentDescription("Lecture").assertIsNotEnabled()
        rule.onNodeWithContentDescription("Arrêter").performClick()
        rule.onNodeWithText("Connecté").performClick()
        rule.onNodeWithText("Mises à jour depuis le PC").performClick()
        assertEquals(listOf("install null", "stop null", "pcs"), sent.map { if (it == "install") "install null" else it })
    }

    @Test fun pcs() {
        var got: Found? = null
        shot("pcs") { PcList(listOf(Found("BUREAU", "192.168.1.15", 8790)), false) { got = it } }
        rule.onNodeWithText("BUREAU").performClick()
        assertEquals("192.168.1.15", got?.host)
    }

    @Test fun find() = shot("find") { FindScreen(listOf(Found("RustyCast salon", "192.168.1.42", 8787)), false, {}, {}) }

    @Test fun code() {
        var got = ""
        shot("code") { CodeScreen("RustyCast salon", false, { got = it }, {}) }
        rule.onNode(hasSetTextAction()).performTextInput("123456")
        assertEquals("123456", got)
    }
}
