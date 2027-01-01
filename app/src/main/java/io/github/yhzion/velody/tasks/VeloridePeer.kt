package io.github.yhzion.velody.tasks

import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.PowerManager
import androidx.activity.result.ActivityResult

/** No package, address, or approval scope is taken from a voice draft. */
internal object VeloridePeer {
    private const val OWN = "io.github.yhzion.velody"
    private const val PEER = "io.github.yhzion.veloride"
    private const val ACTION = "$PEER.action.HAND_OFF_TASK"
    private const val PIN = "3174ed872b3dc1771e87e1e2d5a22f9ca5235255a9ee67b653628449d761d013"
    private val certificate = ByteArray(32) { PIN.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

    internal fun trusted(
        own: String, peer: String, signed: (ByteArray) -> Boolean, sameSigner: () -> Boolean,
    ): Boolean = when (own) {
        OWN -> peer == PEER && signed(certificate)
        "$OWN.debug" -> peer == "$PEER.debug" && sameSigner()
        else -> false
    }

    private fun action(own: String) = Intent(ACTION).addCategory(Intent.CATEGORY_DEFAULT)
        .setPackage(if (own == "$OWN.debug") "$PEER.debug" else PEER)

    /** Both the question and its result need the phone awake and unlocked. Older systems lack shared identity. */
    fun local(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < 35) return false
        return try {
            val lock = context.getSystemService(KeyguardManager::class.java)
            if (lock.isKeyguardLocked || lock.isDeviceLocked || !context.getSystemService(PowerManager::class.java).isInteractive) return false
            val pm = context.packageManager
            val own = context.packageName
            val info = pm.resolveActivity(action(own), PackageManager.MATCH_DEFAULT_ONLY)?.activityInfo ?: return false
            val peer = info.packageName
            info.enabled && info.exported && trusted(own, peer,
                signed = { pm.hasSigningCertificate(peer, it, PackageManager.CERT_INPUT_SHA256) },
                sameSigner = { pm.checkSignatures(own, peer) == PackageManager.SIGNATURE_MATCH },
            )
        } catch (_: RuntimeException) {
            false
        }
    }

    fun intent(own: String, offer: TaskOffer): Intent = action(own)
        .putExtra("v", 1).putExtra("text", offer.text).putExtra("launch", offer.launch).putExtra("spoken", offer.spoken)

    /** Read only the two expected strings. Do not carry an Intent or an exception into the panel. */
    @Suppress("DEPRECATION")
    fun result(answer: ActivityResult): TaskReturn? {
        return try {
            val data = answer.data?.extras ?: return null
            val launch = data.get("launch") as? String ?: return null
            if (data.size() != 2) return null
            when (answer.resultCode) {
                Activity.RESULT_OK -> TaskReturn(launch, data.get("invitation") as? String)
                Activity.RESULT_CANCELED -> TaskReturn(launch, null, data.get("reason") as? String)
                else -> null
            }
        } catch (_: RuntimeException) {
            null
        }
    }
}
