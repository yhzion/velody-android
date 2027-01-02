package io.github.yhzion.velody.ui

import android.content.Intent
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Text
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.SaveableStateRegistry
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertHasNoClickAction
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.click
import androidx.compose.ui.test.isRoot
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import io.github.yhzion.velody.PhoneSession
import io.github.yhzion.velody.tasks.PhoneFact
import io.github.yhzion.velody.tasks.PhoneQuery
import io.github.yhzion.velody.tasks.TaskFixture
import io.github.yhzion.velody.voice.Canceller
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.EffectSwitch
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@OptIn(androidx.compose.ui.test.ExperimentalTestApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h900dp")
class LookupAnswerTest {
    private val compose = createAndroidComposeRule<ComponentActivity>()
    @get:Rule val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)
    private val owner get() = compose.activity.taskId
    private val alarm = "내일 첫 알람이 몇 시인지 알려 줘"
    private val tomorrow = "Android의 다음 예약 알람은 내일 오전 7시 3분이에요."
    private val next = "Android의 다음 예약 알람은 오늘 오후 5시 17분이에요."
    private val battery = "배터리가 74% 남았어요."
    private val reads = mutableListOf<PhoneQuery>()
    private val f = TaskFixture(readFact = { query ->
        reads.add(query)
        PhoneFact(when (query) {
            PhoneQuery.NEXT_ALARM -> next
            PhoneQuery.TOMORROW_ALARM -> tomorrow
            PhoneQuery.BATTERY -> battery
            else -> error("Unexpected phone query")
        }, true)
    })

    private fun front() {
        f.front()
        f.control.foreground(owner, true)
    }

    private fun secure() = compose.activity.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0
    private fun click(label: String) = compose.onNodeWithText(label).performScrollTo().performClick()

    @After
    fun close() = f.scope.cancel()

    @Test
    @Config(shadows = [Canceller::class, EffectSwitch::class])
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun lockingBetweenPrivacyChecksRevokesCaptureAndRemovesOnlyTheSecureLocalLine() {
        PhoneSession().use { phone ->
            val controller = phone.controller
            controller.tasks.foreground(owner, true)
            controller.setLookupSurfaceReady(owner, true)
            lateinit var registry: SaveableStateRegistry
            compose.setContent {
                registry = checkNotNull(LocalSaveableStateRegistry.current)
                VelodyTheme { TaskDialog(controller.tasks) }
            }
            fun lock() {
                phone.app.sendBroadcast(Intent(Intent.ACTION_SCREEN_OFF))
                shadowOf(android.os.Looper.getMainLooper()).idle()
            }
            phone.capture()
            lock()
            phone.offer("while-locked")
            phone.capture()
            phone.offer("fresh", accepted = true)
            phone.endTurn()
            val line = compose.onNodeWithText(phone.secret).assertIsDisplayed().assertHasNoClickAction()
            compose.runOnIdle {
                assertTrue(secure())
                assertFalse(registry.performSave().toString().contains(phone.secret))
                assertFalse(controller.tasks.speaking.value)
                assertNull(controller.tasks.panel.value)
                assertFalse(controller.tasks.casting(this, true))
            }
            lock()
            line.assertDoesNotExist()
            compose.runOnIdle {
                assertNull(controller.tasks.lookupAnswer.value)
                assertFalse(secure())
                assertFalse(controller.tasks.blocksCast)
            }
        }
    }

    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    @Test
    @Config(qualifiers = "w320dp-h580dp")
    fun aTapOnTheAnswerReachesTheOriginalSceneOnceAndDoesNotDismissIt() {
        front()
        var taps = 0
        compose.setContent {
            VelodyTheme {
                Box(Modifier.fillMaxSize()) {
                    Box(Modifier.fillMaxSize().clickable { taps++ })
                    Box(Modifier.size(24.dp).testTag("focus").focusable())
                    TaskDialog(f.control)
                }
            }
        }
        val focus = compose.onNodeWithTag("focus")
        focus.performSemanticsAction(SemanticsActions.RequestFocus)
        focus.assertIsFocused()
        compose.runOnIdle {
            assertFalse(secure())
            f.lookup(alarm, "spoken")
        }
        val answer = compose.onNodeWithText(tomorrow).assertIsDisplayed().assertHasNoClickAction()
        val layouts = mutableListOf<TextLayoutResult>()
        answer.performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        assertFalse(layouts.single().hasVisualOverflow)
        compose.onAllNodes(isRoot()).assertCountEquals(1)
        compose.onNodeWithText("Close").assertDoesNotExist()
        focus.assertIsFocused()
        compose.runOnIdle {
            assertTrue(secure())
            assertNull(f.control.panel.value)
            assertEquals(listOf(PhoneQuery.TOMORROW_ALARM), reads)
        }
        // Send a real pointer event at the text, not a semantics click on the scene behind it.
        answer.performTouchInput { click() }
        compose.runOnIdle {
            assertEquals(1, taps)
            f.advanceLookup(7_999)
        }
        answer.assertIsDisplayed()
        compose.runOnIdle {
            f.advanceLookup(1)
            assertNull(f.control.lookupAnswer.value)
            // The clock retired the data but Compose hasn't removed the secure node yet.
            assertTrue(f.control.blocksCast)
            assertTrue(secure())
        }
        answer.assertDoesNotExist()
        compose.runOnIdle {
            assertFalse(secure())
            assertFalse(f.control.blocksCast)
            assertTrue(f.calls.isEmpty())
        }
    }

    @Test
    fun restoringTheSceneCannotReplayAnAnswerOrBorrowAnotherOwnersLine() {
        front()
        val restoration = StateRestorationTester(compose)
        var count = 0
        lateinit var registry: SaveableStateRegistry
        restoration.setContent {
            registry = checkNotNull(LocalSaveableStateRegistry.current)
            val scene = rememberSaveable { "scene-${++count}" }
            Text(scene)
            VelodyTheme { TaskDialog(f.control) }
        }
        compose.runOnIdle { f.lookup("첫 알람을 확인해 줘", "check") }
        compose.onNodeWithText(next).assertIsDisplayed()
        compose.runOnIdle {
            assertEquals(listOf(PhoneQuery.NEXT_ALARM), reads)
            val control = registry.registerProvider("public") { "public-scene-marker" }
            val saved = registry.performSave()
            control.unregister()
            assertEquals(listOf("public-scene-marker"), saved["public"])
            assertFalse(next in saved.toString())
        }
        restoration.emulateSavedInstanceStateRestore()
        compose.onNodeWithText("scene-1").assertExists()
        compose.onNodeWithText(next).assertDoesNotExist()
        compose.runOnIdle {
            assertNull(f.control.lookupAnswer.value)
            assertFalse(secure())
            f.control.foreground(owner + 1, true)
            f.lookup("배터리 몇 퍼센트야?", "other")
            assertEquals(battery, f.control.lookupAnswer.value)
        }
        compose.onNodeWithText(battery).assertDoesNotExist()
        compose.runOnIdle {
            f.control.foreground(owner, true)
            assertNull(f.control.lookupAnswer.value)
            f.lookup("배터리 몇 퍼센트야?", "mine")
        }
        compose.onNodeWithText(battery).assertIsDisplayed()
        compose.runOnIdle { f.control.foreground(owner, false) }
        compose.onNodeWithText(battery).assertDoesNotExist()
        compose.runOnIdle { f.control.foreground(owner, true) }
        compose.onNodeWithText(battery).assertDoesNotExist()
    }

    @Test
    fun plainTypedAlarmReturnsToThisWindowAndExpiresSilentlyWithOrWithoutVeloride() {
        front()
        f.readAloud = true
        f.welcome()
        compose.setContent { VelodyTheme { TaskDialog(f.control) } }
        for (installed in listOf(false, true)) {
            compose.runOnIdle {
                f.local = installed
                assertTrue(f.control.open())
                f.control.foreground(owner, false) // the task sheet has focus
            }
            compose.onNodeWithTag("Goal").performTextInput(alarm)
            compose.onNodeWithText("Invitation").assertDoesNotExist()
            click("Do it on this phone")
            compose.onNodeWithTag("Goal").assertDoesNotExist()
            compose.onNodeWithText(tomorrow).assertDoesNotExist()
            compose.runOnIdle {
                assertNull(f.control.panel.value)
                assertNull(f.control.takeOffer(owner))
                f.control.foreground(owner, true)
            }
            compose.onNodeWithText(tomorrow).assertIsDisplayed()
            compose.onAllNodes(isRoot()).assertCountEquals(1)
            compose.runOnIdle {
                assertTrue(secure())
                f.advanceLookup(8_000)
            }
            compose.onNodeWithText(tomorrow).assertDoesNotExist()
            compose.runOnIdle { assertFalse(secure()) }
        }
        assertEquals(listOf(PhoneQuery.TOMORROW_ALARM, PhoneQuery.TOMORROW_ALARM), reads)
        assertTrue(f.gateway.isEmpty())
        assertTrue(f.audio.isEmpty())
        assertTrue(f.calls.isEmpty())
    }

    @Test
    fun aTypedActionWithoutAPeerKeepsTheOriginalInvitationReview() {
        front()
        f.local = false
        f.control.open()
        compose.setContent { VelodyTheme { TaskDialog(f.control) } }
        val action = "시계 앱을 열어 줘"
        compose.onNodeWithTag("Goal").performTextInput(action)
        compose.onNodeWithText("Do it on this phone").assertDoesNotExist()
        click("This phone")
        compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.Password)).performTextInput(f.invitation)
        click("Review task")
        compose.onNodeWithText(action).assertExists()
        compose.onNodeWithText("Send task").assertIsEnabled()
        assertTrue(reads.isEmpty() && f.gateway.isEmpty() && f.calls.isEmpty())
    }

    @Test
    fun voiceDuringTypingAndVpnSelectionKeepsTheSamePrivateDraftAndReview() {
        front()
        f.local = false
        f.control.open()
        compose.setContent { VelodyTheme { TaskDialog(f.control) } }
        val draft = f.view
        val goal = compose.onNodeWithTag("Goal")
        val password = compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.Password))
        goal.performTextInput(alarm)
        goal.assertIsFocused()
        compose.runOnIdle { f.lookup("배터리 몇 퍼센트야?", "typing") }
        assertEquals(alarm, goal.assertIsFocused().fetchSemanticsNode().config[SemanticsProperties.EditableText].text)
        click("Another phone or invitation")
        compose.onNodeWithText("Do it on this phone").assertDoesNotExist()
        click("Remote (VPN)")
        password.performTextInput(f.remoteInvitation)
        password.assertIsFocused()
        val masked = password.fetchSemanticsNode().config[SemanticsProperties.EditableText]
        compose.runOnIdle {
            f.lookup("배터리 몇 퍼센트야?", "vpn")
            assertSame(draft, f.view)
        }
        assertEquals(masked, password.assertIsFocused().fetchSemanticsNode().config[SemanticsProperties.EditableText])
        compose.onNodeWithText("Remote (VPN)").assertIsSelected()
        click("Review task")
        compose.onNodeWithText(f.remoteTarget).assertExists()
        compose.onNodeWithText(alarm).assertExists()
        val review = f.view
        compose.runOnIdle {
            f.lookup("배터리 몇 퍼센트야?", "review")
            assertSame(review, f.view)
            assertNull(f.control.lookupAnswer.value)
            assertEquals(listOf("typing", "vpn", "review"), f.gateway.map { it.second.getString("id") })
            assertTrue(f.calls.isEmpty())
            assertTrue(reads.isEmpty())
        }
        compose.onNodeWithText("Send task").assertIsEnabled()
        click("Send task")
        compose.runOnIdle {
            assertEquals(listOf("start:$alarm"), f.calls)
            assertTrue(reads.isEmpty())
        }
    }

    @Test
    fun speakingPhoneAnswersRequiresAnInformedOptIn() {
        val controller = PreviewVoiceController(UiState(connection = Connection.ONLINE))
        val before = controller.ui.value.settings
        compose.setContent {
            val ui by controller.ui.collectAsState()
            VelodyTheme { SettingsSheet(ui, controller, Broadcast(false, false), {}, {}, {}) }
        }
        val toggle = compose.onNodeWithContentDescription("Read phone answers aloud")
        toggle.performScrollTo().assertIsOff()
        compose.onNodeWithText("sends the answer to your PC", substring = true).assertIsDisplayed()
        compose.onNodeWithText("People nearby may hear it", substring = true).assertIsDisplayed()
        toggle.performClick().assertIsOn()
        assertEquals(before.copy(readPhoneAnswers = true), controller.ui.value.settings)
        toggle.performClick().assertIsOff()
        assertEquals(before, controller.ui.value.settings)
    }
}
