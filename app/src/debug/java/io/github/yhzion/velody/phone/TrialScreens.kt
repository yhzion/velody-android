package io.github.yhzion.velody.phone

import android.app.KeyguardManager
import android.content.ComponentName
import android.content.Context
import android.os.Build
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.widget.Button
import android.widget.CheckBox
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import io.github.yhzion.velody.R
import io.github.yhzion.velody.VelodyRuntime
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import java.lang.ref.WeakReference

private object TrialResult {
    val text = MutableStateFlow("")
}

private fun ComponentActivity.showTrialResult(status: TextView) {
    lifecycleScope.launch { TrialResult.text.collect { status.text = it } }
}

/** Explicit debug-only command source. No arguments from intents or the screen. */
class TaskLab : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val panel = column()
        panel.addView(TextView(this).apply { setText(R.string.trial_explanation) })
        val status = TextView(this)
        panel.addView(status)
        showTrialResult(status)
        for (layout in listOf(LibraryActivity::class.java, GalleryActivity::class.java)) {
            panel.addView(Button(this).apply {
                text = if (layout == LibraryActivity::class.java) "Library" else "Gallery"
                setOnClickListener {
                    TrialResult.text.value = "" // the outcome of an earlier request says nothing about this one
                    if (!hasWindowFocus() || VelodyRuntime.instance?.ui?.value?.phoneAccess != true) {
                        TrialResult.text.value = getString(R.string.trial_result_refused)
                        return@setOnClickListener
                    }
                    val target = TrialTarget(context, layout)
                    lifecycleScope.launch {
                        TrialResult.text.value = getString(when (PhoneTasks.run(target, target.steps)) {
                            Result.NEEDS_USER -> R.string.trial_result_needs_user
                            Result.UNKNOWN -> R.string.trial_result_unknown
                            Result.CANCELLED -> R.string.trial_result_cancelled
                            Result.REFUSED -> R.string.trial_result_refused
                            Result.APPLIED -> R.string.trial_result_applied
                        })
                    }
                }
            })
        }
        setContentView(ScrollView(this).apply { addView(panel) })
    }
}

internal class TrialTarget(context: Context, layout: Class<out TrialScreen>) : TrustedTarget {
    override val app = context.packageName
    override val component = ComponentName(context, layout)
    private val controls = mapOf(
        "$app:id/trial_title" to (Operation.READ to "Collection"),
        "$app:id/trial_filter" to (Operation.INPUT to "Filter"),
        "$app:id/trial_panel" to (Operation.SCROLL to "Styles"),
        "$app:id/trial_grid" to (Operation.SELECT to "Grid"),
    )
    val steps = listOf(
        Step(Operation.OPEN), Step(Operation.READ, "$app:id/trial_title"),
        Step(Operation.INPUT, "$app:id/trial_filter", "Blue"),
        Step(Operation.SCROLL, "$app:id/trial_panel", expected = "$app:id/trial_grid"),
        Step(Operation.SELECT, "$app:id/trial_grid"),
    )
    override fun role(id: String) = controls[id]?.first
    override fun expectedLabel(id: String) = controls[id]?.second
    override fun safeWindow(window: Int) = TrialScreen.owns(component, window)
}

class LibraryActivity : TrialScreen()
class GalleryActivity : TrialScreen()

private fun Context.column() = LinearLayout(this).apply {
    orientation = LinearLayout.VERTICAL
    gravity = Gravity.CENTER_HORIZONTAL
    val gap = (resources.displayMetrics.density * 24).toInt()
    setPadding(gap, gap * 2, gap, gap * 2)
}

abstract class TrialScreen : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val panel = column()
        val title = TextView(this).apply { id = R.id.trial_title; setText(R.string.trial_collection); textSize = 22f }
        val field = EditText(this).apply {
            id = R.id.trial_filter
            hint = "Filter"
            showSoftInputOnFocus = false
            isSingleLine = true
            isSaveEnabled = false
        }
        val reordered = this is GalleryActivity
        panel.addView(if (reordered) field else title)
        panel.addView(if (reordered) title else field)
        val scroll = ScrollView(this).apply { id = R.id.trial_panel; contentDescription = "Styles" }
        val items = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val spacer = View(this)
        val grid = CheckBox(this).apply {
            id = R.id.trial_grid
            setText(R.string.trial_grid_label)
            isSaveEnabled = false
        }
        items.addView(spacer)
        items.addView(grid)
        items.gravity = if (reordered) Gravity.END else Gravity.START
        scroll.addView(items)
        scroll.addOnLayoutChangeListener { _, _, top, _, bottom, _, _, _, _ ->
            val height = bottom - top
            if (height > 0 && spacer.layoutParams.height != height) {
                spacer.layoutParams = LinearLayout.LayoutParams(1, height)
            }
        }
        panel.addView(scroll, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, 0, 1f))
        // Reserve the same space before and after an outcome, independently of the text.
        val status = TextView(this).apply { setLines(4) }
        panel.addView(status, LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT))
        showTrialResult(status)
        setContentView(panel)
    }

    /** Called for his touches and keys before the screen gets them. Accessibility actions do not come through here. */
    override fun onUserInteraction() {
        PhoneTasks.cancel()
        super.onUserInteraction()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) current = WeakReference(this)
        else if (current.get() === this) {
            current.clear()
            PhoneTasks.cancel()
        }
    }

    companion object {
        private var current = WeakReference<TrialScreen>(null)

        fun owns(expected: ComponentName, windowId: Int): Boolean {
            val screen = current.get() ?: return false
            if (screen.isFinishing || screen.isDestroyed || !screen.hasWindowFocus() || screen.componentName != expected ||
                screen.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0 ||
                screen.getSystemService(KeyguardManager::class.java).isKeyguardLocked) return false
            val node = screen.window.decorView.createAccessibilityNodeInfo()
            return try { windowId >= 0 && node.windowId == windowId }
            finally { if (Build.VERSION.SDK_INT < 33) node.recycle() }
        }
    }
}
