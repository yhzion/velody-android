package io.github.yhzion.velody.phone

import android.accessibilityservice.AccessibilityService
import android.content.ActivityNotFoundException
import android.content.Intent
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.text.InputType
import android.view.WindowInsets
import android.view.WindowManager
import android.view.accessibility.AccessibilityNodeInfo as Info
import android.view.accessibility.AccessibilityWindowInfo as Window
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.ListView
import android.widget.RadioButton
import android.widget.ScrollView
import android.widget.TextView

internal class WindowAccess(
    private val service: AccessibilityService,
    private val trusted: TrustedTarget,
    private val active: () -> Boolean,
    private val dispatch: (action: () -> Boolean) -> Boolean,
) : PhonePort {
    private val prefix = "${trusted.app}:id/"

    override fun open(allowed: () -> Boolean): Boolean {
        val component = trusted.component
        if (component.packageName != trusted.app || trusted.app.isBlank() || component.className.isBlank()) return false
        val intent = Intent.makeMainActivity(component)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT)
        // OPEN creates the window; its ID can only be attested by a later observation.
        if (!active()) return false
        return dispatch {
            allowed() && try {
                service.startActivity(intent)
                true
            } catch (_: ActivityNotFoundException) {
                false
            } catch (_: SecurityException) {
                false
            }
        }
    }

    override fun observe(): Screen? = inspect(null) { screen, _ -> screen }

    override fun perform(before: Screen, target: Node, step: Step, allowed: () -> Boolean): Boolean {
        if (before.app != trusted.app || step.target != target.id || step.operation != target.operation ||
            step.operation == Operation.OPEN
        ) return false
        val action = step.operation.action()
        val args = if (step.operation == Operation.INPUT) {
            if (step.value.length !in 1..MAX_TEXT || step.value.any { it.isISOControl() }) return false
            Bundle().apply { putCharSequence(Info.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, step.value) }
        } else null
        return inspect(target) { now, live ->
            now == before && live != null && trusted.safeWindow(now.window) && active() && dispatch {
                allowed() && (action == null || live.performAction(action, args))
            }
        } == true
    }

    private data class Frame(val id: Int, val bounds: Rect)

    // Accessibility cannot attest FLAG_SECURE. Never ask even for a root without the owner's exact ID.
    private fun foreground(tree: MutableList<Info>? = null): Frame? {
        if (!active()) return null
        val windows = service.windows
        try {
            if (windows.size !in 1..16) return null
            val app = windows.singleOrNull { it.type == Window.TYPE_APPLICATION } ?: return null
            if (app.id < 0 || !app.isActive || !app.isFocused || app.isInPictureInPictureMode) return null
            val bounds = Rect().also(app::getBoundsInScreen)
            if (bounds.isEmpty || (windows.size > 1 && !barsOnly(windows, app))) return null
            if (!active() || !trusted.safeWindow(app.id)) return null
            if (tree != null) {
                val root = if (Build.VERSION.SDK_INT >= 33) app.getRoot(0) else app.root
                tree.add(root ?: return null)
            }
            return Frame(app.id, bounds)
        } finally {
            windows.forEach { it.recycle() }
        }
    }

    // System bars can overlap an edge-to-edge application. No other layer is admitted.
    private fun barsOnly(windows: List<Window>, app: Window): Boolean {
        fun ownPointer(other: Window) = other.type == Window.TYPE_ACCESSIBILITY_OVERLAY &&
            io.github.yhzion.velody.CursorService.ownsWindow(other.id) && !other.isActive && !other.isFocused
        if (windows.any { it !== app && !ownPointer(it) && (it.type != Window.TYPE_SYSTEM || it.isActive || it.isFocused) }) return false
        val metrics = service.getSystemService(WindowManager::class.java).currentWindowMetrics
        val content = Rect(metrics.bounds)
        val bars = metrics.windowInsets.getInsets(WindowInsets.Type.systemBars())
        content.set(content.left + bars.left, content.top + bars.top, content.right - bars.right, content.bottom - bars.bottom)
        val other = Rect()
        for (window in windows) {
            if (window === app || ownPointer(window)) continue
            window.getBoundsInScreen(other)
            if (other.isEmpty || Rect.intersects(content, other)) return false
        }
        return !content.isEmpty
    }

    /** Keep the bounded tree only for this call. Check every sibling before reading any label or value. */
    @Suppress("DEPRECATION")
    private inline fun <T> inspect(wanted: Node?, use: (Screen, Info?) -> T): T? {
        val tree = ArrayList<Info>()
        val deadline = SystemClock.uptimeMillis() + 2_000
        try {
            val frame = foreground(tree) ?: return null
            var index = 0
            while (index < tree.size) {
                val info = tree[index++]
                if (SystemClock.uptimeMillis() >= deadline || !fresh(info, frame.id)) return null
                val count = info.childCount
                if (count !in 0..(128 - tree.size)) return null
                repeat(count) { i ->
                    if (!active() || !trusted.safeWindow(frame.id)) return null
                    val child = if (Build.VERSION.SDK_INT >= 33) info.getChild(i, 0) else info.getChild(i)
                    tree.add(child ?: return null)
                }
            }

            val seen = HashSet<String>()
            val nodes = ArrayList<Node>()
            var live: Info? = null
            for (info in tree) {
                if (!active() || !trusted.safeWindow(frame.id)) return null
                val id = info.viewIdResourceName ?: continue
                if (!id.startsWith(prefix) || id.length == prefix.length) continue
                val role = trusted.role(id) ?: continue
                if (!seen.add(id)) return null
                val node = describe(info, id, role, frame.bounds) ?: continue
                nodes.add(node)
                if (node == wanted) live = info
            }
            if (nodes.isEmpty()) return null
            if (wanted != null) {
                val info = live ?: return null
                if (!fresh(info, frame.id) || info.viewIdResourceName != wanted.id ||
                    trusted.role(wanted.id) != wanted.operation ||
                    describe(info, wanted.id, wanted.operation, frame.bounds) != wanted
                ) return null
            }
            if (foreground() != frame || SystemClock.uptimeMillis() >= deadline) return null
            return use(Screen(trusted.app, frame.id, nodes), live)
        } catch (_: SecurityException) {
            return null
        } catch (_: IllegalStateException) {
            return null // A window or connection was lost during the walk.
        } finally {
            if (Build.VERSION.SDK_INT < 33) tree.forEach { it.recycle() }
        }
    }

    private fun fresh(info: Info, window: Int): Boolean {
        if (!active() || !trusted.safeWindow(window) || info.windowId != window || info.packageName != trusted.app ||
            !info.refresh() || info.windowId != window || info.packageName != trusted.app || info.isPassword ||
            (Build.VERSION.SDK_INT >= 34 && info.isAccessibilityDataSensitive) || info.className == "android.webkit.WebView"
        ) return false
        val variation = info.inputType and InputType.TYPE_MASK_VARIATION
        return when (info.inputType and InputType.TYPE_MASK_CLASS) {
            InputType.TYPE_CLASS_TEXT -> variation != InputType.TYPE_TEXT_VARIATION_PASSWORD &&
                variation != InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD && variation != InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
            InputType.TYPE_CLASS_NUMBER -> variation != InputType.TYPE_NUMBER_VARIATION_PASSWORD
            else -> true
        }
    }

    @Suppress("DEPRECATION")
    private fun describe(info: Info, id: String, role: Operation, area: Rect): Node? {
        if (!info.isEnabled || !info.isVisibleToUser) return null
        val name = info.className
        val native = when (role) {
            Operation.OPEN -> false
            Operation.READ -> name == TextView::class.java.name && !info.isEditable
            Operation.INPUT -> name == EditText::class.java.name && info.isEditable
            Operation.SCROLL -> info.isScrollable && (name == ScrollView::class.java.name ||
                name == HorizontalScrollView::class.java.name || name == ListView::class.java.name)
            Operation.SELECT -> info.isClickable && (name == Button::class.java.name ||
                name == RadioButton::class.java.name || name == CheckBox::class.java.name)
        }
        if (!native) return null
        val action = role.action()
        if (action != null && info.actionList.none { it.id == action }) return null
        val rect = Rect().also(info::getBoundsInScreen)
        if (rect.isEmpty || !area.contains(rect)) return null
        val label = trusted.expectedLabel(id) ?: return null
        if (label.length !in 1..MAX_TEXT || label.isBlank()) return null
        val description = info.contentDescription
        val text = info.text
        val actual = if (!description.isNullOrEmpty()) description else if (role == Operation.INPUT) info.hintText else text
        if (actual == null || !label.contentEquals(actual)) return null
        if (role != Operation.INPUT && !text.isNullOrEmpty() && !label.contentEquals(text)) return null
        val value = if (role == Operation.INPUT && !info.isShowingHintText && text != null) {
            if (text.length > MAX_TEXT) return null
            text.toString()
        } else ""
        val box = Box(rect.left, rect.top, rect.right, rect.bottom)
        val selected = if (info.isCheckable) info.isChecked else info.isSelected
        return Node(id, label, box, role, selected, value)
    }

    private fun Operation.action(): Int? = when (this) {
        Operation.SELECT -> Info.ACTION_CLICK
        Operation.SCROLL -> Info.ACTION_SCROLL_FORWARD
        Operation.INPUT -> Info.ACTION_SET_TEXT
        Operation.OPEN, Operation.READ -> null
    }

    private companion object {
        const val MAX_TEXT = 256
    }
}
