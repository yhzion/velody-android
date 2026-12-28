package io.github.yhzion.velody.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.Crossfade
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.github.yhzion.velody.voice.ModelCatalog
import io.github.yhzion.velody.voice.ModelItem
import io.github.yhzion.velody.voice.ModelRole
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

private val Sheet = Color(0xFF0E121C)
private val Ink = Color(0xFFF2F4FF)
private val Quiet = Color(0xFFB7BED3)
private val Good = Color(0xFF7BE3A1)
private val Bad = Color(0xFFFF9B9B)

internal fun ModelCatalog.chosen(role: ModelRole): String = current[role.id].orEmpty()

// ---- A choice on its way to the gateway ----

/** The gateway tries the model before it accepts it, so a choice is answered a moment after the touch. */
internal data class ModelChoice(
    val role: ModelRole,
    val item: ModelItem,
    /** The catalogue at the moment of the touch: the answer is there once everything asked since then is answered. */
    val before: ModelCatalog,
    val accepted: Boolean = false,
    val refusal: String? = null,
) {
    val waiting get() = !accepted && refusal == null
}

internal fun ModelChoice.settle(models: ModelCatalog, online: Boolean): ModelChoice = when {
    !waiting -> this
    models.chosen(role) == item.id -> copy(accepted = true)
    !online -> copy(refusal = "Connection lost. Couldn't switch models.")
    models.loading || models.asked == before.asked -> this
    else -> copy(refusal = models.error?.takeIf { it.isNotBlank() } ?: "Couldn't switch models.")
}

// ---- Search ----

/** How the boss says and types the Latin words of model names; a second reading follows a space. */
private val READINGS = mapOf(
    "claude" to "클로드", "opus" to "오퍼스", "sonnet" to "소넷 소네트", "haiku" to "하이쿠", "mythos" to "미토스 뮈토스",
    "fable" to "페이블", "anthropic" to "앤트로픽 엔트로픽 앤스로픽", "gpt" to "챗지피티", "openai" to "오픈에이아이",
    "astra" to "아스트라", "sol" to "솔", "terra" to "테라", "luna" to "루나", "gemini" to "제미나이 제미니",
    "argon" to "아르곤", "helium" to "헬륨", "deepseek" to "딥시크 딥씨크", "glm" to "지엘엠", "kimi" to "키미",
    "grok" to "그록", "qwen" to "큐원 큐웬 퀜", "minimax" to "미니맥스", "mimo" to "미모 마이모", "longcat" to "롱캣",
    "nemotron" to "네모트론", "muse" to "뮤즈", "ember" to "엠버", "bunker" to "벙커", "amazon" to "아마존",
    "ergo" to "에르고", "step" to "스텝", "iceman" to "아이스맨", "flash" to "플래시 플래쉬", "pro" to "프로",
    "max" to "맥스", "plus" to "플러스", "turbo" to "터보", "lite" to "라이트", "fast" to "패스트", "super" to "슈퍼",
    "glimmer" to "글리머", "free" to "무료 프리", "uncensored" to "무검열",
    "this" to "이", "workstation" to "워크스테이션", "datamaker" to "데이터메이커", "fold" to "폴드",
    "opencode" to "오픈코드", "go" to "고", "console" to "콘솔", "hydra" to "하이드라", "coral" to "코랄", "bricks" to "브릭스",
)
private val WORD = Regex("[a-z]+|[0-9]+|[가-힣]+")
private val SCRIPT_RUN = Regex("[ㄱ-ㅣ가-힣]+|[^\\sㄱ-ㅣ가-힣]+")

private const val INITIALS = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ"
private val VOWELS = "ㅏ ㅐ ㅑ ㅒ ㅓ ㅔ ㅕ ㅖ ㅗ ㅗㅏ ㅗㅐ ㅗㅣ ㅛ ㅜ ㅜㅓ ㅜㅔ ㅜㅣ ㅠ ㅡ ㅡㅣ ㅣ".split(' ')
private val FINALS =
    " ㄱ ㄲ ㄱㅅ ㄴ ㄴㅈ ㄴㅎ ㄷ ㄹ ㄹㄱ ㄹㅁ ㄹㅂ ㄹㅅ ㄹㅌ ㄹㅍ ㄹㅎ ㅁ ㅂ ㅂㅅ ㅅ ㅆ ㅇ ㅈ ㅊ ㅋ ㅌ ㅍ ㅎ".split(' ')

/**
 * Text as the keys that type it, without case, spaces and punctuation. A syllable still being composed
 * ("오펏" on the way to "오퍼스") is then a plain prefix of what it becomes, and results do not flicker.
 */
internal fun keystrokes(text: String): String = buildString {
    for (char in text.lowercase()) {
        val syllable = char - '가'
        when {
            char in '가'..'힣' -> {
                append(INITIALS[syllable / 588]).append(VOWELS[syllable % 588 / 28]).append(FINALS[syllable % 28])
            }
            char.isLetterOrDigit() -> append(char)
        }
    }
}

/** Everything [item] can be found by. */
internal fun searchText(item: ModelItem): String {
    val words = WORD.findAll("${item.name} ${item.provider}".lowercase()).map { it.value }.toList()
    val readings = words.map { READINGS[it]?.split(' ') ?: listOf(it) }
    val spoken = readings.joinToString("") { it.first() }
    return (listOf(item.name, item.id, item.provider, spoken) + readings.flatMap { it.drop(1) })
        .joinToString(" ") { keystrokes(it) }
}

/** The parts of a query that must all be found: "오퍼스5.6" asks for two things, "gpt-6" for one. */
internal fun searchTokens(query: String): List<String> =
    SCRIPT_RUN.findAll(query).map { keystrokes(it.value) }.filter { it.isNotEmpty() }.toList()

// ---- In the settings sheet ----

@Composable
fun ModelSettings(
    models: ModelCatalog,
    online: Boolean,
    onRequest: () -> Unit,
    onChoose: (slot: String, id: String) -> Unit,
) {
    var open by rememberSaveable { mutableStateOf(false) }
    var picking by remember { mutableStateOf<ModelRole?>(null) }
    var choice by remember { mutableStateOf<ModelChoice?>(null) }
    val haptics = LocalHapticFeedback.current

    LaunchedEffect(online) { if (online) onRequest() }
    LaunchedEffect(models, online) { choice = choice?.settle(models, online) }
    LaunchedEffect(choice) {
        val settled = choice?.takeUnless { it.waiting } ?: return@LaunchedEffect
        haptics.performHapticFeedback(
            if (settled.accepted) HapticFeedbackType.Confirm else HapticFeedbackType.Reject
        )
        if (settled.accepted) {
            delay(4_000)
            choice = null
        }
    }

    Column {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(14.dp))
                .clickable(
                    enabled = models.roles.isNotEmpty(),
                    role = Role.Button,
                    onClickLabel = if (open) "Collapse" else "Expand",
                ) { open = !open }
                .semantics { stateDescription = if (open) "Expanded" else "Collapsed" }
                .heightIn(min = 68.dp)
                .padding(vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text("Models", fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
                Text(
                    when {
                        models.roles.isNotEmpty() -> "Choose models by role (${models.roles.size})"
                        !online -> "You can choose a model once connected"
                        models.loading -> "Loading…"
                        else -> "Couldn't load models"
                    },
                    fontSize = 16.sp,
                    color = Quiet,
                )
            }
            Spacer(Modifier.width(12.dp))
            if (models.roles.isNotEmpty()) Glyph(if (open) UP else DOWN, Quiet)
        }
        AnimatedVisibility(open) {
            Column {
                models.roles.forEach { role ->
                    ModelRow(
                        role = role,
                        models = models,
                        choice = choice?.takeIf { it.role == role },
                        // One choice at a time: the gateway's answer does not say which one it belongs to.
                        enabled = online && choice?.waiting != true,
                        onClick = { picking = role },
                    )
                }
            }
        }
    }

    picking?.let { role ->
        ModelPicker(
            role = role,
            models = models,
            onRetry = onRequest,
            onPick = { item ->
                if (item.id == models.chosen(role)) {
                    choice = null
                } else {
                    choice = ModelChoice(role, item, before = models)
                    onChoose(role.id, item.id)
                }
            },
            onClosed = { picking = null },
        )
    }
}

@Composable
private fun ModelRow(
    role: ModelRole,
    models: ModelCatalog,
    choice: ModelChoice?,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val id = models.chosen(role)
    val present = models.items.firstOrNull { it.id == id }?.let { "${it.name} · ${it.provider}" }
        ?: id.substringAfterLast('/').replace('-', ' ')
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .clickable(enabled = enabled, role = Role.Button, onClickLabel = "Choose a model", onClick = onClick)
            .heightIn(min = 68.dp)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(role.title, fontSize = 20.sp, fontWeight = FontWeight.Medium)
            Text(if (choice?.waiting == true) choice.item.name else present, fontSize = 16.sp, color = Quiet)
            val (note, color) = when {
                choice == null -> null to Quiet
                choice.waiting -> "Checking if the model responds" to Quiet
                choice.accepted -> "Now using this model" to Good
                else -> choice.refusal to Bad
            }
            if (note != null) {
                Text(
                    note,
                    fontSize = 16.sp,
                    color = color,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
        Spacer(Modifier.width(12.dp))
        when {
            choice?.waiting == true -> CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.5.dp)
            choice?.accepted == true -> Glyph(CHECK, Good)
            else -> Glyph(CHEVRON, Quiet.copy(alpha = if (enabled) 1f else 0.4f))
        }
    }
}

// ---- The picker ----

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ModelPicker(
    role: ModelRole,
    models: ModelCatalog,
    onRetry: () -> Unit,
    onPick: (ModelItem) -> Unit,
    onClosed: () -> Unit,
) {
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    val close: () -> Unit = { scope.launch { sheet.hide() }.invokeOnCompletion { onClosed() } }

    ModalBottomSheet(
        onDismissRequest = onClosed,
        sheetState = sheet,
        containerColor = Sheet,
        contentColor = Ink,
        dragHandle = null, // its height is worth a row of models while the keyboard is up
        contentWindowInsets = { WindowInsets.statusBars }, // the list runs on under the navigation bar
    ) {
        ModelPickerContent(
            role = role,
            models = models,
            onRetry = onRetry,
            onPick = {
                onPick(it)
                close()
            },
            onClose = close,
        )
    }
}

@Composable
internal fun ModelPickerContent(
    role: ModelRole,
    models: ModelCatalog,
    onRetry: () -> Unit,
    onPick: (ModelItem) -> Unit,
    onClose: () -> Unit,
) {
    var query by remember { mutableStateOf("") }
    Column(
        Modifier
            .fillMaxWidth()
            .fillMaxHeight()
            .imePadding(),
    ) {
        Row(
            Modifier.padding(start = 22.dp, end = 10.dp, top = 12.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                role.title,
                fontSize = 24.sp,
                fontWeight = FontWeight.Bold,
                modifier = Modifier.weight(1f).semantics { heading() },
            )
            IconButton(onClick = onClose, modifier = Modifier.size(52.dp).semantics { contentDescription = "Close" }) {
                Glyph(CROSS, Quiet)
            }
        }
        Text(role.about, fontSize = 16.sp, color = Quiet, modifier = Modifier.padding(start = 22.dp, end = 22.dp, bottom = 12.dp))
        Crossfade(
            targetState = when {
                models.items.isNotEmpty() -> Contents.LIST
                models.loading -> Contents.WAITING
                else -> Contents.FAILED
            },
            modifier = Modifier.weight(1f),
            label = "models",
        ) { contents ->
            when (contents) {
                Contents.LIST -> Column(Modifier.fillMaxSize()) {
                    SearchField(query, onQuery = { query = it })
                    ModelList(models.items, models.chosen(role), query, onPick)
                }
                Contents.WAITING -> Notice("Checking for available models") {
                    CircularProgressIndicator(Modifier.size(34.dp), strokeWidth = 3.dp)
                }
                Contents.FAILED -> Notice(models.error?.takeIf { it.isNotBlank() } ?: "Couldn't load the model list") {
                    OutlinedButton(onClick = onRetry, modifier = Modifier.heightIn(min = 52.dp)) {
                        Text("Reload", fontSize = 18.sp)
                    }
                }
            }
        }
    }
}

private enum class Contents { LIST, WAITING, FAILED }

@Composable
private fun SearchField(query: String, onQuery: (String) -> Unit) {
    val focus = LocalFocusManager.current
    TextField(
        value = query,
        onValueChange = onQuery,
        // One height for the Korean hint and for Latin letters.
        modifier = Modifier.fillMaxWidth().padding(horizontal = 22.dp).height(60.dp),
        textStyle = TextStyle(fontSize = 20.sp),
        placeholder = { Text("Search by name or company", fontSize = 20.sp) },
        leadingIcon = { Glyph(LENS, Quiet) },
        trailingIcon = if (query.isEmpty()) null else {
            {
                IconButton(onClick = { onQuery("") }, modifier = Modifier.semantics { contentDescription = "Clear search" }) {
                    Glyph(CROSS, Quiet)
                }
            }
        },
        singleLine = true,
        keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, imeAction = ImeAction.Search),
        keyboardActions = KeyboardActions(onSearch = { focus.clearFocus() }),
        shape = RoundedCornerShape(18.dp),
        colors = TextFieldDefaults.colors(
            focusedContainerColor = MaterialTheme.colorScheme.surfaceVariant,
            unfocusedContainerColor = MaterialTheme.colorScheme.surfaceVariant,
            focusedIndicatorColor = Color.Transparent,
            unfocusedIndicatorColor = Color.Transparent,
        ),
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun ModelList(items: List<ModelItem>, chosen: String, query: String, onPick: (ModelItem) -> Unit) {
    val searchable = remember(items) { items.map { it to searchText(it) } }
    val sections = remember(searchable, query) {
        val tokens = searchTokens(query)
        searchable.filter { (_, text) -> tokens.all { it in text } }.map { it.first }.groupBy { it.provider }
    }
    // Open with the present choice in view, right under the header of its provider.
    val list = rememberLazyListState(
        remember { sections.flatMap { (_, models) -> listOf(null) + models }.indexOfFirst { it?.id == chosen } - 1 }
            .coerceAtLeast(0)
    )
    LaunchedEffect(query) { if (query.isNotEmpty()) list.scrollToItem(0) }

    if (sections.isEmpty()) {
        Notice("No matching models")
        return
    }
    val underBar = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    LazyColumn(
        state = list,
        modifier = Modifier.fillMaxSize().padding(top = 8.dp).selectableGroup(),
        contentPadding = PaddingValues(start = 10.dp, end = 10.dp, bottom = underBar + 16.dp),
    ) {
        sections.forEach { (provider, models) ->
            stickyHeader(key = "provider $provider") {
                Text(
                    provider,
                    fontSize = 16.sp,
                    fontWeight = FontWeight.Medium,
                    color = Quiet,
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(Sheet)
                        .padding(start = 12.dp, top = 14.dp, bottom = 6.dp)
                        .semantics { heading() },
                )
            }
            items(models, key = { it.id }) { item ->
                val selected = item.id == chosen
                val accent = MaterialTheme.colorScheme.primary
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(14.dp))
                        .background(if (selected) accent.copy(alpha = 0.12f) else Color.Transparent)
                        .selectable(selected, role = Role.RadioButton) { onPick(item) }
                        .heightIn(min = 60.dp)
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        item.name,
                        fontSize = 20.sp,
                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                        color = if (selected) accent else Ink,
                        modifier = Modifier.weight(1f),
                    )
                    if (selected) Glyph(CHECK, accent)
                }
            }
        }
    }
}

@Composable
private fun Notice(text: String, extra: @Composable () -> Unit = {}) {
    Column(
        Modifier.fillMaxSize().padding(32.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            text,
            fontSize = 20.sp,
            color = Quiet,
            textAlign = TextAlign.Center,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
        extra()
    }
}

// ---- Signs, as strokes on a 24 dp field ----

private val CHECK = listOf(5f to 12.5f, 10f to 17.5f, 19.5f to 7f)
private val CHEVRON = listOf(9.5f to 5.5f, 16f to 12f, 9.5f to 18.5f)
private val DOWN = listOf(5.5f to 9.5f, 12f to 16f, 18.5f to 9.5f)
private val UP = listOf(5.5f to 14.5f, 12f to 8f, 18.5f to 14.5f)
private val CROSS = listOf(6.5f to 6.5f, 17.5f to 17.5f, 12f to 12f, 17.5f to 6.5f, 6.5f to 17.5f)
private val LENS = listOf(15.5f to 15.5f, 20f to 20f)

@Composable
private fun Glyph(strokes: List<Pair<Float, Float>>, color: Color) {
    Canvas(Modifier.size(24.dp)) {
        val unit = size.width / 24f
        val width = 2.2f * unit
        strokes.zipWithNext { a, b ->
            drawLine(color, Offset(a.first, a.second) * unit, Offset(b.first, b.second) * unit, width, StrokeCap.Round)
        }
        if (strokes === LENS) {
            drawCircle(color, 6.5f * unit, Offset(10.5f, 10.5f) * unit, style = Stroke(width))
        }
    }
}
