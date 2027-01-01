package io.github.yhzion.velody

import android.Manifest
import android.annotation.SuppressLint
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.KeyEvent
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.app.ActivityOptionsCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import io.github.yhzion.velody.cast.Caster
import io.github.yhzion.velody.tasks.Handoff
import io.github.yhzion.velody.tasks.TaskReturn
import io.github.yhzion.velody.tasks.VeloridePeer
import io.github.yhzion.velody.voice.VoiceController
import io.github.yhzion.velody.ui.VelodyRoot
import io.github.yhzion.velody.ui.Standby
import io.github.yhzion.velody.ui.VelodyTheme
import io.github.yhzion.velody.ui.mergeProvisioning
import io.github.yhzion.velody.voice.VoiceControllerApi
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    internal var caster: Caster? = null
        private set
    private lateinit var controller: VoiceControllerApi
    private val standby = Standby()

    private val shareLauncher = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        if (Build.VERSION.SDK_INT >= 37) caster?.granted(this, it)
    }

    internal fun requestShare(intent: Intent) = shareLauncher.launch(intent)

    private val permissionLauncher = registerForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { granted ->
        controller.onPermissionsChanged()
        val mic = Manifest.permission.RECORD_AUDIO
        // Refused twice, the system no longer asks; only its own settings can still allow it.
        if (granted[mic] == false && !mayAskAgain && !shouldShowRequestPermissionRationale(mic)) {
            startActivity(
                Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
        }
    }
    private var mayAskAgain = false

    private val tasks get() = (controller as? VoiceController)?.tasks
    private var top = false
    private var resumed = false
    private var pending: TaskReturn? = null
    private var returning = false
    private val taskLauncher = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        val result = VeloridePeer.result(it)
        pending = result
        returning = true
        resumeTasks()
    }

    private fun resumeTasks() {
        if (!resumed || !top) return
        tasks?.foreground(taskId, hasWindowFocus())
        if (returning) {
            returning = false
            tasks?.returned(taskId, pending)
            pending = null
        }
    }

    private fun followOffers() {
        val control = tasks ?: return
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                control.panel.collect { panel ->
                    if (panel?.handoff != Handoff.Offered || !top || !resumed) return@collect
                    val offer = control.takeOffer(taskId) ?: return@collect
                    try {
                        val options = ActivityOptionsCompat.makeCustomAnimation(this@MainActivity, 0, 0)
                            .setShareIdentityEnabled(true)
                        taskLauncher.launch(VeloridePeer.intent(packageName, offer), options)
                    } catch (_: RuntimeException) {
                        control.returned(taskId, null)
                    }
                }
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        controller = VelodyRuntime.controller(applicationContext)
        if (Build.VERSION.SDK_INT >= 37) {
            (controller as? VoiceController)?.let { caster = Caster.attach(this, it) }
        }
        applyIntentExtras(intent)
        followOffers()
        enterImmersive()
        val prefs = getSharedPreferences(PREFS_NAME, MODE_PRIVATE)
        val introSeen = prefs.getBoolean(KEY_PERMISSION_INTRO, false)
        val startWithIntro = !introSeen && !hasAllRequiredPermissions()
        setContent {
            VelodyTheme {
                VelodyRoot(
                    controller = controller,
                    startWithPermissionIntro = startWithIntro,
                    onPermissionIntroDismissed = {
                        prefs.edit().putBoolean(KEY_PERMISSION_INTRO, true).apply()
                    },
                    onRequestPermissions = { requestPermissions() },
                    standbyState = standby,
                )
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        if (::controller.isInitialized) applyIntentExtras(intent)
    }

    override fun onResume() {
        super.onResume()
        if (Build.VERSION.SDK_INT >= 37) caster?.front(this, true)
        if (::controller.isInitialized) controller.onPermissionsChanged()
        resumed = true
        returning = true
        resumeTasks()
    }

    override fun onPause() {
        resumed = false
        tasks?.pause(taskId)
        if (Build.VERSION.SDK_INT >= 37) caster?.front(this, false)
        super.onPause()
    }

    override fun onTopResumedActivityChanged(isTopResumedActivity: Boolean) {
        super.onTopResumedActivityChanged(isTopResumedActivity)
        top = isTopResumedActivity
        if (top) resumeTasks() else tasks?.pause(taskId)
    }

    override fun onDestroy() {
        if (isFinishing) tasks?.returned(taskId, null)
        if (Build.VERSION.SDK_INT >= 37) caster?.detach(this)
        super.onDestroy()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) enterImmersive()
        if (resumed && top) tasks?.foreground(taskId, hasFocus)
        if (Build.VERSION.SDK_INT >= 37) caster?.focusChanged()
    }

    /** A key wakes the hidden controls, and goes on to whatever it was meant for. */
    @SuppressLint("RestrictedApi") // androidx marks ComponentActivity's override for itself; Activity's is public
    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (event.action == KeyEvent.ACTION_DOWN) standby.wake()
        return super.dispatchKeyEvent(event)
    }

    private fun applyIntentExtras(intent: Intent?) {
        val host = intent?.getStringExtra(EXTRA_HOST)
        val token = intent?.getStringExtra(EXTRA_TOKEN)
        if (host == null && token == null) return
        val current = controller.ui.value.settings
        val updated = mergeProvisioning(current, host, token)
        if (updated != current) controller.updateSettings(updated)
    }

    private fun enterImmersive() {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.attributes = window.attributes.apply {
            layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
        val insetsController = WindowInsetsControllerCompat(window, window.decorView)
        insetsController.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        insetsController.hide(WindowInsetsCompat.Type.systemBars())
    }

    private fun hasAllRequiredPermissions(): Boolean =
        requiredPermissions().all { checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }

    private fun requestPermissions() {
        mayAskAgain = shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)
        permissionLauncher.launch(requiredPermissions())
    }

    private fun requiredPermissions(): Array<String> {
        val permissions = mutableListOf(
            Manifest.permission.RECORD_AUDIO,
            Manifest.permission.ACCESS_FINE_LOCATION,
            Manifest.permission.ACCESS_COARSE_LOCATION,
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            permissions.add(Manifest.permission.POST_NOTIFICATIONS)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            permissions.add(Manifest.permission.BLUETOOTH_CONNECT)
        }
        if (Build.VERSION.SDK_INT >= 37) {
            // Android 17 asks before an app may reach devices on the local network.
            permissions.add(Manifest.permission.ACCESS_LOCAL_NETWORK)
        }
        return permissions.toTypedArray()
    }

    companion object {
        private const val PREFS_NAME = "velody_ui"
        private const val KEY_PERMISSION_INTRO = "permission_intro_seen"
        private const val EXTRA_HOST = "host"
        private const val EXTRA_TOKEN = "token"
    }
}
