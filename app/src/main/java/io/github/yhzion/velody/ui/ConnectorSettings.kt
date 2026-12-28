package io.github.yhzion.velody.ui

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Button
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.net.toUri
import androidx.lifecycle.compose.LifecycleResumeEffect
import io.github.yhzion.velody.voice.Connector

private val Quiet = Color(0xFFB7BED3)
private val Good = Color(0xFF7BE3A1)
private val Warn = Color(0xFFFFD166)
private val Bad = Color(0xFFFF9B9B)

/** The services she reads for him. What there are and every word about them comes from the gateway; an older one sends none. */
@Composable
internal fun ConnectorSettings(
    connectors: List<Connector>,
    online: Boolean,
    onRequest: () -> Unit,
    onSwitch: (id: String, name: String, on: Boolean) -> Unit,
    onConnect: (id: String) -> Unit,
    onDisconnect: (id: String) -> Unit,
) {
    LifecycleResumeEffect(online) { // also when he comes back from the browser without having signed in
        if (online) onRequest()
        onPauseOrDispose {}
    }
    if (connectors.isEmpty()) return
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text("Connections", fontSize = 22.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.semantics { heading() })
        connectors.forEach { ConnectorCard(it, online, onRequest, onSwitch, onConnect, onDisconnect) }
    }
}

@Composable
private fun ConnectorCard(
    connector: Connector,
    online: Boolean,
    onRequest: () -> Unit,
    onSwitch: (id: String, name: String, on: Boolean) -> Unit,
    onConnect: (id: String) -> Unit,
    onDisconnect: (id: String) -> Unit,
) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(connector.name, fontSize = 20.sp, fontWeight = FontWeight.Medium)
                Text(connector.by, fontSize = 16.sp, color = Quiet)
            }
            Spacer(Modifier.width(12.dp))
            Badge(connector.status, when (connector.state) { "on" -> Good; "off" -> Bad; else -> Warn })
        }
        for (line in listOf(connector.account, connector.read)) if (line.isNotEmpty()) Text(line, fontSize = 16.sp, color = Quiet)
        if (connector.trouble.isNotEmpty()) Text(connector.trouble, fontSize = 18.sp, color = Bad)
        if (connector.note.isNotEmpty()) Text(connector.note, fontSize = 18.sp, color = Warn)
        connector.reads.forEach { read ->
            SettingsToggle(
                title = "Read ${read.title}",
                subtitle = if (read.on) "Reads only when you ask" else "Reading disabled",
                checked = read.on,
                onCheckedChange = { onSwitch(connector.id, read.id, it) },
                modifier = Modifier.semantics { contentDescription = "${connector.name}, Read ${read.title}" },
                enabled = online,
            )
        }
        Text(connector.about, fontSize = 16.sp, color = Quiet)
        val context = LocalContext.current
        FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (connector.connect.isNotEmpty()) {
                Button(onClick = { onConnect(connector.id) }, enabled = online) { Text(connector.connect, fontSize = 18.sp) }
            }
            if (connector.share.isNotEmpty()) {
                OutlinedButton(onClick = { context.share(connector.share) }) { Text("Send approval link", fontSize = 18.sp) }
            }
            if (connector.again.isNotEmpty()) {
                OutlinedButton(onClick = onRequest, enabled = online) { Text(connector.again, fontSize = 18.sp) }
            }
            if (connector.disconnect.isNotEmpty()) {
                OutlinedButton(onClick = { onDisconnect(connector.id) }, enabled = online) { Text(connector.disconnect, fontSize = 18.sp) }
            }
        }
    }
}

private fun Context.share(text: String) {
    startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text), null))
}

/** In a tab of his own browser, over the app: it has his sign-ins, and shows whose page it is. */
internal fun Context.openInBrowser(page: String) {
    val tab = Bundle().apply { putBinder("android.support.customtabs.extra.SESSION", null) } // this alone makes it a tab over the app
    try {
        startActivity(Intent(Intent.ACTION_VIEW, page.toUri()).putExtras(tab))
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(this, "Couldn't open the link. No browser available.", Toast.LENGTH_LONG).show()
    }
}
