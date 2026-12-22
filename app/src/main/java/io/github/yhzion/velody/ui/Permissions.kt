package io.github.yhzion.velody.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** One-screen friendly explanation shown before the first-launch permission request. */
@Composable
fun PermissionIntroScreen(
    onAllow: () -> Unit,
    onSkip: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Box(
        modifier = modifier
            .fillMaxSize()
            .pointerInput(Unit) {} // what lies beneath is not to be touched
            .background(Brush.verticalGradient(listOf(Color(0xF205060A), Color(0xF20B1020))))
            .padding(28.dp),
        contentAlignment = Alignment.Center,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Text(
                text = "슬라임를 시작해 볼까요?",
                fontSize = 30.sp,
                lineHeight = 38.sp,
                fontWeight = FontWeight.Bold,
                color = Color(0xFFF2F4FF),
            )
            Text(
                text = "보스 곁에서 대화를 듣고 알려 드리려면 몇 가지 권한이 필요해요.",
                fontSize = 20.sp,
                lineHeight = 28.sp,
                color = Color(0xFFB7BED3),
            )
            PermissionRow("마이크", "보스 목소리를 듣기 위해 필요해요")
            PermissionRow("알림", "다른 앱을 쓰는 동안에도 대화를 이어 가요")
            PermissionRow("위치", "날씨와 지역 정보를 알려 드려요")
            PermissionRow("블루투스", "이어폰 마이크로도 대화할 수 있어요")
            Spacer(Modifier.height(4.dp))
            Button(onClick = onAllow, modifier = Modifier.fillMaxWidth()) {
                Text("권한 허용하기", fontSize = 20.sp)
            }
            TextButton(onClick = onSkip, modifier = Modifier.align(Alignment.CenterHorizontally)) {
                Text("나중에 할게요", fontSize = 18.sp, color = Color(0xFFB7BED3))
            }
        }
    }
}

@Composable
private fun PermissionRow(title: String, reason: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.Top,
    ) {
        Box(
            Modifier
                .padding(top = 8.dp)
                .size(8.dp)
                .clip(CircleShape)
                .background(Color(0xFF7CD6F4)),
        )
        Spacer(Modifier.width(12.dp))
        Column {
            Text(
                text = title,
                fontSize = 20.sp,
                fontWeight = FontWeight.SemiBold,
                color = Color(0xFFF2F4FF),
            )
            Text(
                text = reason,
                fontSize = 18.sp,
                lineHeight = 24.sp,
                color = Color(0xFFB7BED3),
            )
        }
    }
}
