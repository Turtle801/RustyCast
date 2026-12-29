package fr.nova.novacast

import android.content.Intent
import android.os.Bundle
import android.view.KeyEvent
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle

internal fun UiState.controlsReceiverVolume() =
    link == Link.Connected && cast.power == PowerMode.Active && !soundHere && !sharing

class MainActivity : ComponentActivity() {
    private val vm: CastViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        volumeControlStream = android.media.AudioManager.STREAM_MUSIC
        enableEdgeToEdge(SystemBarStyle.dark(0), SystemBarStyle.dark(0))
        if (savedInstanceState == null) receive(intent)
        setContent {
            val ui by vm.ui.collectAsStateWithLifecycle()
            RustyCastApp(ui, vm)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        receive(intent)
    }

    private fun receive(intent: Intent) {
        if (intent.action == Intent.ACTION_SEND) vm.share(extractUrl(intent.getStringExtra(Intent.EXTRA_TEXT)))
    }

    override fun onStart() {
        super.onStart()
        vm.onVisible()
    }

    override fun onStop() {
        vm.onHidden()
        super.onStop()
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        val step = when (keyCode) {
            KeyEvent.KEYCODE_VOLUME_UP -> 5
            KeyEvent.KEYCODE_VOLUME_DOWN -> -5
            else -> 0
        }
        val ui = vm.ui.value
        // Pendant l'envoi ou l'écoute du son, Android gère les touches multimédias.
        if (step == 0 || !ui.controlsReceiverVolume()) return super.onKeyDown(keyCode, event)
        vm.volume(ui.cast.volume + step)
        return true
    }
}
