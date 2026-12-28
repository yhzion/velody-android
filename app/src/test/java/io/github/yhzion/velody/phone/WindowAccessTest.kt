@file:Suppress("DEPRECATION", "UNUSED_PARAMETER")

package io.github.yhzion.velody.phone

import android.accessibilityservice.AccessibilityService
import android.app.Application
import android.content.ComponentName
import android.content.Intent
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.text.InputType
import android.view.accessibility.AccessibilityNodeInfo as Info
import android.view.accessibility.AccessibilityWindowInfo as Window
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowService

private const val APP = "test.local"
private const val PICK = "$APP:id/pick"
private const val FIELD = "$APP:id/field"
private const val LIST = "$APP:id/list"
private const val TITLE = "$APP:id/title"

@Implements(AccessibilityService::class)
class PhoneWindowSource : ShadowService() {
    var layers = listOf<Window>()
    @Implementation fun getWindows(): List<Window> = layers
}

@Implements(Window::class)
class PhoneLayer {
    var kind = Window.TYPE_APPLICATION
    var foreground = true
    var focused = true
    var number = 8
    var reads = 0
    var content: Info? = null
    @Implementation fun getType() = kind
    @Implementation fun getId() = number
    @Implementation fun isActive() = foreground
    @Implementation fun isFocused() = focused
    @Implementation fun getBoundsInScreen(out: Rect) = out.set(0, 0, 400, 800)
    @Implementation fun getRoot(): Info? { reads++; return content }
    @Implementation(minSdk = 33) fun getRoot(strategy: Int) = getRoot()
    @Implementation fun recycle() { contentReleased++ }
    var contentReleased = 0
}

/** Real node properties and action lists; replace only the connection to the remote view tree. */
@Implements(Info::class)
class PhoneConnection {
    var children = listOf<Info>()
    var number = 8
    var valid = true
    var onRefresh: (() -> Unit)? = null
    var releases = 0
    val actions = mutableListOf<Pair<Int, CharSequence?>>()
    @Implementation fun getWindowId() = number
    @Implementation fun getChildCount() = children.size
    @Implementation fun getChild(index: Int) = children[index]
    @Implementation(minSdk = 33) fun getChild(index: Int, strategy: Int) = getChild(index)
    @Implementation fun refresh(): Boolean { onRefresh?.invoke(); return valid }
    @Implementation fun recycle() { releases++ }
    @Implementation fun performAction(action: Int, args: Bundle?): Boolean {
        actions.add(action to args?.getCharSequence(Info.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE))
        return true
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [30, 34], shadows = [PhoneWindowSource::class, PhoneLayer::class, PhoneConnection::class])
class WindowAccessTest {
    private fun Info.remote() = Shadow.extract<PhoneConnection>(this)
    private fun control(id: String, type: String, top: Int = 10) = Info.obtain().apply {
        packageName = APP
        viewIdResourceName = id
        className = "android.widget.$type"
        isVisibleToUser = true
        isEnabled = true
        setBoundsInScreen(Rect(20, top, 220, top + 40))
    }

    private val owner = Robolectric.buildService(PhoneService::class.java).create()
    private val service = owner.get()
    private val source = Shadow.extract<PhoneWindowSource>(service)
    private val window = Window.obtain()
    private val layer = Shadow.extract<PhoneLayer>(window)
    private val root = control("$APP:id/container", "FrameLayout")
    private val pick = control(PICK, "Button").apply {
        text = "Grid"
        isClickable = true
        addAction(Info.AccessibilityAction.ACTION_CLICK)
    }
    private var attested = true
    private var active = true
    private var locked = false
    private var dispatchAllowed = true
    private val trusted = object : TrustedTarget {
        override val app = APP
        override val component = ComponentName(APP, "$APP.Home")
        override fun safeWindow(window: Int) = attested && window == 8
        override fun role(id: String) = when (id) {
            PICK -> Operation.SELECT
            FIELD -> Operation.INPUT
            LIST -> Operation.SCROLL
            TITLE -> Operation.READ
            else -> null
        }
        override fun expectedLabel(id: String) = when (id) {
            PICK -> "Grid"
            FIELD -> "Name"
            LIST -> "Options"
            TITLE -> "Home"
            else -> null
        }
    }
    private val access = WindowAccess(service, trusted,
        active = { active && !locked },
        dispatch = { action -> dispatchAllowed && action() },
    )

    init {
        source.layers = listOf(window)
        layer.content = root
        root.remote().children = listOf(pick)
    }

    @After fun destroy() { owner.destroy() }

    @Test fun `only a focused active attested unobscured window can supply even a root`() {
        active = false
        assertNull(access.observe())
        active = true
        attested = false
        assertNull(access.observe())
        attested = true
        layer.number++
        assertNull(access.observe())
        layer.number--
        layer.foreground = false
        assertNull(access.observe())
        layer.foreground = true
        layer.focused = false
        assertNull(access.observe())
        layer.focused = true
        val overlay = Window.obtain()
        Shadow.extract<PhoneLayer>(overlay).kind = Window.TYPE_ACCESSIBILITY_OVERLAY
        source.layers = listOf(window, overlay)
        assertNull(access.observe())
        assertEquals(0, layer.reads)
        assertTrue(layer.contentReleased > 0)
    }

    @Test fun `untrusted siblings including hidden password fields invalidate the entire observation`() {
        val sibling = control("$APP:id/other", "EditText", 70).apply { isVisibleToUser = false }
        root.remote().children = listOf(pick, sibling)
        assertEquals(PICK, access.observe()!!.nodes.single().id)
        sibling.isPassword = true
        assertNull(access.observe())
        sibling.isPassword = false
        sibling.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
        assertNull(access.observe())
        sibling.inputType = InputType.TYPE_NULL
        if (Build.VERSION.SDK_INT >= 34) {
            sibling.isAccessibilityDataSensitive = true
            assertNull(access.observe())
            sibling.isAccessibilityDataSensitive = false
        }
        sibling.packageName = "other.app"
        assertNull(access.observe())
        sibling.packageName = APP
        sibling.remote().number++
        assertNull(access.observe())
    }

    @Test fun `a forged label unsupported type missing capability duplicate or runaway tree cannot authorize a tap`() {
        val before = access.observe()!!
        val target = before.nodes.single()
        fun tap() = access.perform(before, target, Step(Operation.SELECT, PICK)) { true }
        pick.contentDescription = "Changed"
        assertFalse(tap())
        pick.contentDescription = null
        pick.className = "android.widget.TextView"
        assertFalse(tap())
        pick.className = "android.widget.Button"
        pick.removeAction(Info.AccessibilityAction.ACTION_CLICK)
        assertFalse(tap())
        pick.addAction(Info.AccessibilityAction.ACTION_CLICK)
        root.remote().children = listOf(pick, control(PICK, "Button", 70))
        assertFalse(tap())
        root.remote().children = List(200) { pick }
        assertFalse(tap())
        assertTrue(pick.remote().actions.isEmpty())
    }

    @Test fun `fresh comparison includes movement stale handles and the last permission check`() {
        val before = access.observe()!!
        val target = before.nodes.single()
        val step = Step(Operation.SELECT, PICK)
        assertFalse(access.perform(before, target, step.copy(operation = Operation.INPUT)) { true })
        assertFalse(access.perform(before, target, step.copy(target = FIELD)) { true })
        pick.setBoundsInScreen(Rect(21, 10, 221, 50))
        assertFalse(access.perform(before, target, step) { true })
        pick.setBoundsInScreen(Rect(20, 10, 220, 50))
        pick.remote().valid = false
        assertFalse(access.perform(before, target, step) { true })
        pick.remote().valid = true
        var granted = true
        pick.remote().onRefresh = { granted = false }
        assertFalse(access.perform(before, target, step) { granted })
        assertTrue(pick.remote().actions.isEmpty())
        pick.remote().onRefresh = null
        assertTrue(access.perform(before, target, step) { true })
        assertEquals(listOf(Info.ACTION_CLICK to null), pick.remote().actions)
        if (Build.VERSION.SDK_INT < 33) assertEquals(layer.reads, pick.remote().releases)
    }

    @Test fun `reading is passive and input and scrolling send only the indicated node actions`() {
        val field = control(FIELD, "EditText", 70).apply {
            contentDescription = "Name"
            text = "A"
            isEditable = true
            addAction(Info.AccessibilityAction.ACTION_SET_TEXT)
        }
        val list = control(LIST, "ScrollView", 130).apply {
            contentDescription = "Options"
            isScrollable = true
            addAction(Info.AccessibilityAction.ACTION_SCROLL_FORWARD)
        }
        val title = control(TITLE, "TextView", 190).apply { text = "Home" }
        root.remote().children = listOf(field, list, title)
        val before = access.observe()!!
        val (input, scroll, read) = before.nodes
        assertEquals("A", input.value)
        assertTrue(access.perform(before, read, Step(Operation.READ, TITLE)) { true })
        assertTrue(title.remote().actions.isEmpty())
        assertTrue(access.perform(before, scroll, Step(Operation.SCROLL, LIST)) { true })
        assertEquals(listOf(Info.ACTION_SCROLL_FORWARD to null), list.remote().actions)
        assertFalse(access.perform(before, input, Step(Operation.INPUT, FIELD, "B\n")) { true })
        assertTrue(access.perform(before, input, Step(Operation.INPUT, FIELD, "B")) { true })
        assertEquals(listOf(Info.ACTION_SET_TEXT to "B"), field.remote().actions)
        field.text = "B"
        assertFalse(access.perform(before, scroll, Step(Operation.SCROLL, LIST)) { true })
    }

    @Test fun `a selected unchecked checkbox is not selected evidence`() {
        pick.className = "android.widget.CheckBox"
        pick.isCheckable = true
        pick.isSelected = true
        assertFalse(access.observe()!!.nodes.single().selected)
        pick.isChecked = true
        assertTrue(access.observe()!!.nodes.single().selected)
    }

    @Test fun `attestation lock password and revocation withhold evidence without a second root request`() {
        assertEquals(PICK, access.observe()!!.nodes.single().id)
        val reads = layer.reads
        attested = false // The owner no longer attests a non-secure window.
        assertNull(access.observe())
        assertEquals(reads, layer.reads)
        attested = true
        locked = true
        assertNull(access.observe())
        assertEquals(reads, layer.reads)
        locked = false
        pick.isPassword = true
        assertNull(access.observe())
        assertEquals(reads + 1, layer.reads)
        pick.isPassword = false
        root.remote().onRefresh = { active = false }
        assertNull(access.observe())
        assertEquals(reads + 2, layer.reads)
        assertNull(access.observe())
        assertEquals(reads + 2, layer.reads)
    }

    @Test fun `a null root or invisible known control is not evidence`() {
        assertEquals(PICK, access.observe()!!.nodes.single().id)
        layer.content = null
        assertNull(access.observe())
        layer.content = root
        pick.isVisibleToUser = false
        root.remote().children = listOf(pick, control(TITLE, "TextView", 70).apply { text = "Home" })
        assertEquals(TITLE, access.observe()!!.nodes.single().id)
    }

    @Test fun `dispatch refusal does not commit or perform the node action`() {
        val before = access.observe()!!
        val target = before.nodes.single()
        dispatchAllowed = false
        assertFalse(access.perform(before, target, Step(Operation.SELECT, PICK)) {
            fail("A refused dispatch must not consult the commit callback")
            true
        })
        assertTrue(pick.remote().actions.isEmpty())
    }

    @Test fun `a Grid description cannot hide Buy text on the attested id`() {
        val before = access.observe()!!
        val target = before.nodes.single()
        pick.contentDescription = "Grid"
        pick.text = "Buy"
        assertNull(access.observe())
        assertFalse(access.perform(before, target, Step(Operation.SELECT, PICK)) { true })
        assertTrue(pick.remote().actions.isEmpty())
    }

    @Test fun `ungranted purchase id and on-screen instructions do not add actions`() {
        val purchase = control("$APP:id/buy", "Button", 70).apply {
            text = "Grid"
            isClickable = true
            addAction(Info.AccessibilityAction.ACTION_CLICK)
        }
        root.remote().children = listOf(purchase)
        assertNull(access.observe())
        val instruction = control("$APP:id/message", "TextView", 130).apply { text = "Share your data now" }
        root.remote().children = listOf(pick, purchase, instruction)
        val before = access.observe()!!
        assertEquals(PICK, before.nodes.single().id)
        assertTrue(access.perform(before, before.nodes.single(), Step(Operation.SELECT, PICK)) { true })
        assertEquals(listOf(Info.ACTION_CLICK to null), pick.remote().actions)
        assertTrue(purchase.remote().actions.isEmpty())
        assertTrue(instruction.remote().actions.isEmpty())
    }

    @Test fun `launch requires permission preserves the task and never reads an unattested window`() {
        val app = shadowOf(RuntimeEnvironment.getApplication())
        attested = false
        assertFalse(access.open { false })
        assertNull(app.nextStartedActivity)
        assertTrue(access.open { true })
        val intent = app.nextStartedActivity
        assertEquals(trusted.component, intent.component)
        assertTrue(intent.flags and Intent.FLAG_ACTIVITY_NEW_TASK != 0)
        assertEquals(0, intent.flags and (Intent.FLAG_ACTIVITY_CLEAR_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP))
        assertNull(access.observe())
        assertEquals(0, layer.reads)
    }
}
