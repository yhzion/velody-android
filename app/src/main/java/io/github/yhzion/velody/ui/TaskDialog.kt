package io.github.yhzion.velody.ui

import android.content.ActivityNotFoundException
import android.os.Build
import android.view.WindowManager
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.SecureFlagPolicy
import io.github.yhzion.velody.tasks.TaskAction
import io.github.yhzion.velody.tasks.TaskControl
import io.github.yhzion.velody.tasks.TaskPanel
import io.github.yhzion.velody.voice.WireCodec

/** Native only. The projection and recent-apps preview must not see even a single frame of this window. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun TaskDialog(tasks: TaskControl) {
    val snapshot by tasks.panel.collectAsState()
    val view = snapshot?.takeIf { it.visible } ?: return
    val activity = LocalActivity.current
    DisposableEffect(activity) {
        val window = activity?.window
        val secure = WindowManager.LayoutParams.FLAG_SECURE
        val added = window != null && window.attributes.flags and secure == 0
        if (added) {
            window.addFlags(secure)
            if (Build.VERSION.SDK_INT >= 33) activity.setRecentsScreenshotEnabled(false)
        }
        onDispose {
            if (added) {
                window.clearFlags(secure)
                if (Build.VERSION.SDK_INT >= 33) activity.setRecentsScreenshotEnabled(true)
            }
        }
    }
    key(view.ticket, view.finished) { TaskSheet(view, tasks) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun TaskSheet(view: TaskPanel, tasks: TaskControl) {
    ModalBottomSheet(
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        onDismissRequest = { tasks.sheetClosed(view) },
        properties = ModalBottomSheetProperties(securePolicy = SecureFlagPolicy.SecureOn),
    ) {
        // Text fields may install their own savers. Opt out for the entire private subtree.
        CompositionLocalProvider(LocalSaveableStateRegistry provides null) {
            key(view.review) {
                Surface(shape = MaterialTheme.shapes.extraLarge) {
                    Column(
                        modifier = Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(20.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text("Android task", style = MaterialTheme.typography.titleLarge)
                        if (view.target == null) TaskForm(view, tasks) else TaskDetails(view, tasks)
                        view.notice?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                        TextButton(onClick = { tasks.dismiss(view) }, modifier = Modifier.fillMaxWidth()) {
                            Text(when {
                                view.finished -> "Close"
                                !view.active && view.ticket.spoken != null -> "Decline"
                                view.active && view.review == null -> "Hide"
                                else -> "Dismiss"
                            })
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TaskForm(view: TaskPanel, tasks: TaskControl) {
    var remote by remember { mutableStateOf<Boolean?>(null) }
    var invitation by remember { mutableStateOf("") }
    var goal by remember { mutableStateOf("") }
    val spoken = view.ticket.spoken
    if (spoken == null) {
        TaskField("Goal", goal) { goal = it }
    } else {
        TaskLabel("Voice draft")
        Text(spoken)
    }
    TaskLabel("Target device")
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FilterChip(selected = remote == false, onClick = { remote = false }, label = { Text("This phone") })
        FilterChip(selected = remote == true, onClick = { remote = true }, label = { Text("Remote (VPN)") })
    }
    Text("대상 기기의 Veloride에서 More options > Text task를 선택하세요. 화면 공유 전에 초대 코드를 복사하고, 공유를 허용한 뒤 여기로 돌아오세요.")
    if (remote == false) OpenVeloride()
    OutlinedTextField(
        value = invitation,
        onValueChange = { if (it.length <= 128) invitation = it },
        singleLine = true,
        modifier = Modifier.fillMaxWidth(),
        label = { Text("Invitation") },
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Password),
    )
    Button(
        onClick = {
            tasks.reviewStart(view, invitation, remote == true, goal)
            invitation = ""
        },
        enabled = remote != null && invitation.isNotBlank() && WireCodec.taskText(spoken ?: goal),
        modifier = Modifier.fillMaxWidth(),
    ) { Text("Review task") }
}

@Composable
private fun TaskDetails(view: TaskPanel, tasks: TaskControl) {
    val status = view.progress
    val request = view.review
    TaskLabel(if (view.remote) "Remote (VPN)" else "This phone")
    Text(view.target.orEmpty())
    TaskLabel("Goal")
    Text(view.goal.orEmpty())
    if (status != null) {
        TaskLabel("Steps: ${status.steps}")
        Text(when (status.state) {
            "approval" -> "대상 기기에서 Veloride로 돌아가 요청 내용을 확인하고 승인해 주세요."
            "running" -> "작업 중이에요. 답변을 공유하기 전에는 Veloride에서 다시 확인해 주세요."
            "guidance" -> "작업을 멈췄어요. Veloride에서 추가 요청을 확인하고 승인해 주세요."
            "sharing" -> "Veloride에서 답변 원문을 확인한 뒤 공유를 승인해 주세요."
            "verified" -> "대상 기기에서 작업 완료를 확인했어요."
            "reply" -> "대상 기기에서 확인한 답변이에요."
            "declined" -> "대상 기기에서 요청을 거절했어요."
            "cancelled" -> "작업이 취소됐어요."
            "blocked" -> if (status.press) "Veloride가 누르지 않는 버튼만 남았어요. 대상 기기의 화면을 확인하고, 맞으면 직접 눌러 주세요." else "작업을 진행할 수 없어요."
            else -> "결과를 확인하지 못했어요. 다시 요청하지 말고 Veloride에서 진행 중인 작업을 직접 확인하고 중지해 주세요."
        })
        if (status.state == "reply") Text(status.text.orEmpty())
        if (status.state == "uncertain" && !view.remote) OpenVeloride()
    } else if (view.active && view.busy) {
        Text("대상 기기에 연결하고 있어요.")
    }
    if (view.active) {
        if (!view.remote) OpenVeloride()
        if (view.cancelling) Text("취소 여부를 확인하고 있어요. Veloride에서도 직접 중지할 수 있어요.")
        else if (view.limited) Text("요청을 다시 보내지 않아요. 상태 확인과 취소만 가능해요.")
        else if (status != null && status.rev >= 4) Text("추가 요청은 네 번까지만 보낼 수 있어요.")
    }
    if (request != null) {
        when (request.action) {
            TaskAction.START -> Text("이 기기에 위의 요청을 보낼까요? 보낸 뒤 Veloride에서 별도로 승인해야 해요.")
            TaskAction.GUIDE -> {
                TaskLabel("Clarification")
                Text(request.text)
                Text("이 기기에 추가 요청을 그대로 보낼까요? Veloride에서 다시 승인해야 해요.")
            }
            TaskAction.CANCEL -> {
                if (request.text.isNotEmpty()) Text(request.text)
                Text("이 기기에서 진행 중인 작업을 취소할까요?")
            }
            TaskAction.STATUS -> return
        }
        Button(
            onClick = { tasks.confirm(view) },
            enabled = !view.busy && (request.action != TaskAction.GUIDE || view.canGuide),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Text(when (request.action) {
                TaskAction.START -> "Send task"
                TaskAction.GUIDE -> "Send clarification"
                else -> "Confirm cancellation"
            })
        }
    } else if (view.active) {
        if (view.canGuide) {
            var text by remember { mutableStateOf("") }
            TaskField("Clarification", text) { text = it }
            Button(
                onClick = { tasks.reviewGuide(view, text) },
                enabled = !view.busy && WireCodec.taskText(text),
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Review clarification") }
        }
        OutlinedButton(onClick = { tasks.refresh(view) }, enabled = !view.busy, modifier = Modifier.fillMaxWidth()) {
            Text("Check status")
        }
        OutlinedButton(onClick = { tasks.reviewCancel(view) }, enabled = !view.cancelling, modifier = Modifier.fillMaxWidth()) {
            Text("Cancel task")
        }
    }
}

@Composable
private fun TaskLabel(label: String) {
    Text(label, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
}

@Composable
private fun TaskField(label: String, text: String, change: (String) -> Unit) {
    OutlinedTextField(
        value = text,
        onValueChange = { if (it.length <= 1600 && !it.contains("vr1:", ignoreCase = true)) change(it) },
        isError = text.isNotEmpty() && !WireCodec.taskText(text),
        label = { Text(label) },
        supportingText = { Text("${text.length} / 1600") },
        modifier = Modifier.fillMaxWidth().testTag(label),
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
    )
}

@Composable
private fun OpenVeloride() {
    val context = LocalContext.current
    var unavailable by remember { mutableStateOf(false) }
    OutlinedButton(onClick = {
        val launcher = context.packageManager.getLaunchIntentForPackage("io.github.yhzion.veloride")
        if (launcher == null) unavailable = true else try {
            context.startActivity(launcher)
        } catch (_: ActivityNotFoundException) {
            unavailable = true
        } catch (_: SecurityException) {
            unavailable = true
        }
    }, modifier = Modifier.fillMaxWidth()) { Text("Open Veloride") }
    if (unavailable) Text("Veloride를 열 수 없어요. 대상 기기에서 직접 열어 주세요.")
}
