package io.github.yhzion.velody

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Bundle

/**
 * Where the browser comes back to when he has signed in to a service. It passes on what the page has sent and shows the app again as he left it:
 * the browser's tab above it goes away. The code in the address goes no further than to the gateway; no other activity gets this intent.
 */
class SignedInActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) intent?.data?.let(::signInAnswer)?.let(VelodyRuntime.controller(applicationContext)::signedIn)
        startActivity(
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP),
        )
        finish()
    }
}

private val ANSWER = listOf("state", "code", "error", "error_description")

/** What the gateway needs of the address a sign-in page leads back to; null when it is no answer to a sign-in. */
internal fun signInAnswer(uri: Uri): Map<String, String>? {
    if (!uri.isHierarchical || uri.getQueryParameter("state").isNullOrEmpty()) return null
    return ANSWER.mapNotNull { key -> uri.getQueryParameter(key)?.let { key to it } }.toMap()
}
