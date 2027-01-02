package io.github.yhzion.velody.ui

import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.material3.Text
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import io.github.yhzion.velody.PhoneSession
import io.github.yhzion.velody.tasks.RideStatus
import io.github.yhzion.velody.tasks.TaskFixture
import io.github.yhzion.velody.tasks.TaskReturn
import io.github.yhzion.velody.voice.Canceller
import io.github.yhzion.velody.voice.Connection
import io.github.yhzion.velody.voice.EffectSwitch
import io.github.yhzion.velody.voice.PreviewVoiceController
import io.github.yhzion.velody.voice.UiState
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog

@OptIn(androidx.compose.ui.test.ExperimentalTestApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h900dp")
class TaskDialogTest {
    private val compose = createAndroidComposeRule<ComponentActivity>()
    @get:Rule val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)
    private val f = TaskFixture()
    private val password get() = compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsProperties.Password))
    private fun click(text: String) = compose.onNodeWithText(text).performScrollTo().performClick()
    private fun show() = compose.setContent { VelodyTheme { TaskDialog(f.control) } }
    private fun secure() = compose.activity.window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0
    private fun secureSheetDecor() = compose.runOnIdle {
        assertTrue(secure())
        val dialog = checkNotNull(ShadowDialog.getLatestDialog())
        assertTrue(dialog.isShowing)
        val window = checkNotNull(dialog.window)
        assertTrue(window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
        window.decorView
    }

    @After
    fun close() = f.scope.cancel()

    @Test
    @Config(shadows = [Canceller::class, EffectSwitch::class])
    fun cancelledHoldQuestionCoverCastAndReconnectCannotSupplyTheNextOffer() {
        compose.mainClock.autoAdvance = false
        PhoneSession().use { phone ->
            val controller = phone.controller
            val tasks = controller.tasks
            tasks.foreground(compose.activity.taskId, true)
            compose.setContent { VelodyTheme { VelodyRoot(controller, false, {}, {}) } }
            compose.mainClock.advanceTimeBy(500)
            fun hold(cancelled: Boolean = false) = phone.capture(
                down = {
                    compose.onRoot().performTouchInput { down(center) }
                    compose.mainClock.advanceTimeBy(HOLD_MS + 50)
                },
                up = { compose.onRoot().performTouchInput { if (cancelled) cancel() else up() } },
                cancelled = cancelled,
            )
            hold(cancelled = true)
            phone.offer("cancelled")
            hold()
            phone.question(done = false)
            compose.mainClock.advanceTimeBy(100)
            compose.onNodeWithText("Other question").assertIsDisplayed()
            assertFalse(tasks.canCapturePhone())
            phone.question(done = true)
            compose.mainClock.advanceTimeBy(100)
            phone.offer("covered")
            hold()
            assertTrue(tasks.casting(this, true))
            assertTrue(tasks.casting(this, false))
            phone.offer("cast")
            hold()
            tasks.foreground(compose.activity.taskId, false)
            tasks.foreground(compose.activity.taskId, true)
            phone.offer("focus")
            hold()
            phone.reconnect()
            phone.offer("reconnected")
            hold()
            phone.offer("fresh", accepted = true)
            compose.mainClock.advanceTimeBy(100)
            compose.onNodeWithText(phone.secret).assertIsDisplayed()
            compose.onNodeWithContentDescription("Settings").performClick()
            compose.mainClock.advanceTimeBy(500)
            compose.onNodeWithText(phone.secret).assertDoesNotExist()
            assertNull(tasks.lookupAnswer.value)
        }
    }

    private fun noSetup() {
        password.assertDoesNotExist()
        for (words in listOf("Invitation", "Target device", "Veloride", "Remote (VPN)", f.target, "Send task", "This phone")) {
            compose.onNodeWithText(words, substring = true).assertDoesNotExist()
        }
    }

    @Test
    fun typedOptInKeepsTheGoalAfterDecline() {
        f.front()
        f.control.open()
        show()
        val goal = "내일 오전 7시 알람을 설정해 줘"
        noSetup()
        compose.onNodeWithText("Do it on this phone").assertIsNotEnabled()
        compose.onNodeWithTag("Goal").performTextInput(goal)
        compose.onNodeWithText("Do it on this phone").assertIsEnabled()
        compose.runOnIdle { assertNull(f.control.takeOffer(1)) }
        click("Do it on this phone")
        compose.onNodeWithTag("Goal").assertDoesNotExist()
        val once = compose.runOnIdle { f.take() }
        assertEquals(goal, once.text)
        compose.runOnIdle { f.control.returned(1, TaskReturn(once.launch, null, "declined")) }
        assertEquals(goal, compose.onNodeWithTag("Goal").fetchSemanticsNode().config[SemanticsProperties.EditableText].text)
        password.performTextInput(f.invitation)
        compose.onNodeWithText("Review task").assertIsNotEnabled()
        click("This phone")
        click("Review task")
        compose.onNodeWithText(goal).assertExists()
        compose.onNodeWithText(f.target).assertExists()
        assertTrue(f.gateway.isEmpty())
    }

    @Test
    fun aCompactTypedRequestCanExplicitlyChooseTheOldRemoteForm() {
        f.front()
        f.control.open()
        show()
        compose.onNodeWithTag("Goal").performTextInput("다른 폰에서 확인해 줘")
        click("Another phone or invitation")
        password.performTextInput(f.remoteInvitation)
        compose.onNodeWithText("Review task").assertIsNotEnabled()
        click("Remote (VPN)")
        click("Review task")
        compose.onNodeWithText("다른 폰에서 확인해 줘").assertExists()
        compose.onNodeWithText(f.remoteTarget).assertExists()
        compose.onNodeWithText("Send task").assertIsEnabled()
        assertTrue(f.calls.isEmpty())
        assertNull(f.control.takeOffer(1))
    }

    @Test
    fun approvedVoiceShowsOnePrivatePanelFromProgressToReply() {
        f.front()
        show()
        val goal = "내일 오전 7시 알람을 설정해 줘"
        compose.runOnIdle { f.draft(text = goal) }
        noSetup()
        compose.onNodeWithText(goal).assertDoesNotExist()
        val launch = compose.runOnIdle { f.take() }
        noSetup()
        compose.onNodeWithText(goal).assertDoesNotExist()
        compose.runOnIdle {
            f.answer = { RideStatus(0, 1, 1, "running") }
            f.approve(launch)
        }
        noSetup()
        compose.onNodeWithText(goal).assertExists()
        compose.onNodeWithText("작업 중이에요").assertExists()
        compose.onNodeWithText("Cancel task").assertIsEnabled()
        val progressDecor = secureSheetDecor()
        compose.runOnIdle {
            assertTrue(secure())
            f.draft("guide", text = "  평일만\n확인  ")
            f.answer = { RideStatus(1, 2, 2, "running") }
        }
        compose.onNodeWithText("  평일만\n확인  ").assertExists()
        assertEquals(listOf("start:$goal"), f.calls)
        click("Send clarification")
        compose.runOnIdle {
            assertEquals("guide:0:  평일만\n확인  ", f.calls.last())
            f.draft("guide", text = "제목도 알려 줘")
        }
        noSetup()
        compose.onNodeWithText(goal).assertExists()
        compose.onNodeWithText("  평일만\n확인  ").assertExists()
        compose.onNodeWithText("제목도 알려 줘").assertExists()
        click("Dismiss")
        compose.runOnIdle {
            f.answer = { RideStatus(1, 3, 4, "reply", "첫 알람은 오전 7시예요.") }
            f.tick()
        }
        noSetup()
        compose.onNodeWithText("첫 알람은 오전 7시예요.").assertExists()
        compose.onNodeWithText("Cancel task").assertDoesNotExist()
        assertSame(progressDecor, secureSheetDecor())
        click("Close")
        compose.runOnIdle { assertFalse(secure()) }
    }

    @Test
    fun localReplyInterruptsAnAnimatedDismissalWithAVisibleSecureResult() {
        f.front()
        f.draft(text = "알람 앱을 열어 줘")
        f.answer = { RideStatus(0, 1, 1, "running") }
        f.approve(f.take())
        show()
        val progress = compose.onNodeWithText("작업 중이에요").assertIsDisplayed()
        val expandedTop = progress.fetchSemanticsNode().boundsInRoot.top
        val progressDecor = secureSheetDecor()
        val reply = "첫 알람은 오전 7시예요."
        compose.mainClock.autoAdvance = false
        try {
            // Use the drag handle's dismissal, not the app's immediate Hide button.
            compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsActions.Dismiss), useUnmergedTree = true)
                .performSemanticsAction(SemanticsActions.Dismiss)
            for (frame in 1..10) {
                compose.mainClock.advanceTimeByFrame()
                if (progress.fetchSemanticsNode().boundsInRoot.top > expandedTop) break
            }
            val movingTop = progress.assertIsDisplayed().fetchSemanticsNode().boundsInRoot.top
            assertTrue("The sheet must be sliding down", movingTop > expandedTop)
            compose.runOnIdle {
                assertTrue(f.view.localRun && f.view.active && f.view.visible)
                f.answer = { RideStatus(0, 2, 2, "reply", reply) }
                f.tick()
            }
            compose.mainClock.advanceTimeBy(1_000)
        } finally {
            compose.mainClock.autoAdvance = true
        }

        // A hidden sheet can still contribute both nodes to the semantics tree.
        compose.onNodeWithText(reply).assertIsDisplayed()
        val close = compose.onNodeWithText("Close").assertIsDisplayed()
        assertNotSame(progressDecor, secureSheetDecor())
        close.performClick()
        compose.runOnIdle {
            assertNull(f.control.panel.value)
            assertFalse(secure())
        }
    }

    @Test
    fun missingOrMalformedResultRefusedConsentAndSetupRestoreTheVoiceForm() {
        f.front()
        show()
        for (reason in listOf("missing", "malformed", "share", "setup")) {
            compose.runOnIdle {
                f.draft(id = reason)
                val launch = f.take().launch
                val result = when (reason) {
                    "missing" -> null
                    "malformed" -> TaskReturn(launch, "invalid")
                    else -> TaskReturn(launch, null, reason)
                }
                f.control.returned(1, result)
            }
            compose.onNodeWithText(f.goal).assertExists()
            password.assertExists()
            if (reason == "setup") compose.onNodeWithText("설정을 마친 뒤", substring = true).assertExists()
            assertTrue(f.calls.isEmpty())
            assertFalse(f.states.contains("active"))
            click("Decline")
        }
    }

    @Test
    fun castSwitchStaysLockedAfterClosingUntilMatchingSpeechEnd() {
        f.front()
        f.welcome()
        f.draft()
        f.answer = { RideStatus(0, 1, 1, "reply", "비공개 답변") }
        f.approve(f.take())
        val controller = PreviewVoiceController(UiState(connection = Connection.ONLINE))
        compose.setContent {
            val panel by f.control.panel.collectAsState()
            val reading by f.control.speaking.collectAsState()
            val ui by controller.ui.collectAsState()
            VelodyTheme {
                if (panel != null) TaskDialog(f.control)
                else SettingsSheet(ui, controller, Broadcast(false, false), {}, {}, {}, reading = reading)
            }
        }
        click("Close")
        compose.onNodeWithContentDescription("Cast screen").assertIsNotEnabled()
        compose.runOnIdle { f.end(origin = f.link - 1) }
        compose.onNodeWithContentDescription("Cast screen").assertIsNotEnabled()
        compose.runOnIdle { f.end() }
        compose.onNodeWithContentDescription("Cast screen").assertIsEnabled()
    }

    @Test
    fun voiceNeedsExplicitTargetThenExactReviewAndProofStaysOnThisPhone() {
        show()
        compose.runOnIdle { f.draft() }
        compose.onNodeWithText(f.goal).assertExists()
        compose.onNodeWithTag("Goal").assertDoesNotExist()
        compose.runOnIdle { assertTrue(secure()) }
        password.performTextInput(f.invitation)
        val masked = password.fetchSemanticsNode().config[SemanticsProperties.EditableText].text
        assertEquals(f.invitation.length, masked.length)
        assertEquals(1, masked.toSet().size)
        compose.onNodeWithText("Review task").assertIsNotEnabled()
        click("This phone")
        click("Review task")
        password.assertDoesNotExist()
        compose.onNodeWithText(f.target).assertExists()
        compose.onNodeWithText(f.goal).assertExists()
        compose.onNodeWithText("key-for-test", substring = true).assertDoesNotExist()
        compose.runOnIdle {
            assertTrue(f.calls.isEmpty())
            assertTrue(f.gateway.isEmpty())
        }
        click("Send task")
        compose.onNodeWithText("Open Veloride").assertExists()
        compose.onNodeWithText("Steps: 0").assertExists()
        compose.onNodeWithTag("Clarification").assertDoesNotExist()
        compose.runOnIdle {
            assertEquals(listOf("start:${f.goal}"), f.calls)
            f.answer = { RideStatus(0, 2, 5, "running") }
            f.tick()
            f.draft("guide", id = "wrong", text = "다른 세션")
        }
        compose.onNodeWithText("Steps: 5").assertExists()
        compose.onNodeWithText("다른 세션").assertDoesNotExist()
        compose.runOnIdle { f.draft("guide", text = "신청 전까지만 확인해 줘") }
        compose.onNodeWithText("신청 전까지만 확인해 줘").assertExists()
        compose.onNodeWithText(f.target).assertExists()
        compose.runOnIdle {
            assertEquals(listOf("start:${f.goal}", "status"), f.calls)
            f.answer = { RideStatus(1, 3, 5, "guidance") }
        }
        click("Send clarification")
        compose.onNodeWithTag("Clarification").assertDoesNotExist()
        compose.runOnIdle {
            assertEquals("guide:0:신청 전까지만 확인해 줘", f.calls.last())
            f.answer = { RideStatus(1, 4, 6, "sharing") }
            f.tick()
        }
        compose.onNodeWithText("답변 원문", substring = true).assertExists()
        compose.onNodeWithTag("Clarification").assertDoesNotExist()
        compose.runOnIdle {
            assertEquals(listOf("active"), f.states)
            f.answer = { RideStatus(1, 5, 6, "reply", "비공개 내용") }
            f.tick()
        }
        compose.onNodeWithText("비공개 내용").assertExists()
        compose.onNodeWithText("Cancel task").assertDoesNotExist()
        compose.runOnIdle {
            assertEquals(listOf("active", "reply"), f.states)
            val frames = f.gateway.toString()
            for (secret in listOf("비공개 내용", f.goal, f.target, "key-for-test", "pin-for-test")) assertFalse(secret in frames)
            // The line is lost while he reads elsewhere, and comes back: the answer still waits for him.
            f.link = 0L
            f.control.linkLost()
        }
        compose.onNodeWithText("비공개 내용").assertExists()
        compose.runOnIdle {
            assertTrue(secure())
            f.link = 9L
            f.control.bind(f.link)
        }
        compose.onNodeWithText("비공개 내용").assertExists()
        click("Close")
        compose.onNodeWithText("비공개 내용").assertDoesNotExist()
        compose.runOnIdle {
            assertFalse(secure())
            assertEquals(listOf("active", "reply"), f.states)
        }
    }

    @Test
    fun aButtonThatIsLeftToHimIsToldApartFromATaskThatCannotGoOn() {
        show()
        for ((press, words) in listOf(true to "직접 눌러 주세요", false to "작업을 진행할 수 없어요.")) {
            compose.runOnIdle {
                f.answer = { RideStatus(0, 2, 5, "blocked", press = press) }
                f.control.open()
                f.control.reviewStart(f.view, f.invitation, false, "알람을 만들어 줘")
                f.control.confirm(f.view)
            }
            compose.onNodeWithText(words, substring = true).assertExists()
            click("Close")
        }
    }

    @Test
    fun manualGoalAndGuideAreSeparateFromApprovalAndCancellation() {
        f.control.open()
        show()
        click("This phone")
        password.performTextInput(f.invitation)
        compose.onNodeWithText("Review task").assertIsNotEnabled()
        compose.onNodeWithTag("Goal").performTextInput("Établir la liste")
        click("Review task")
        compose.onNodeWithText("Établir la liste").assertExists()
        compose.runOnIdle {
            assertTrue(f.calls.isEmpty())
            f.answer = { RideStatus(0, 1, 3, "running") }
        }
        click("Send task")
        compose.onNodeWithText("Review clarification").assertIsNotEnabled()
        compose.onNodeWithTag("Clarification").performTextInput("정렬만 해 줘")
        click("Review clarification")
        compose.onNodeWithText("정렬만 해 줘").assertExists()
        click("Dismiss")
        click("Cancel task")
        compose.onNodeWithText("Confirm cancellation").assertIsEnabled()
        compose.runOnIdle {
            assertEquals(listOf("start:Établir la liste"), f.calls)
            f.answer = { RideStatus(0, 2, 3, "cancelled") }
        }
        click("Confirm cancellation")
        compose.onNodeWithText("작업이 취소됐어요.").assertExists()
        click("Close")
        compose.runOnIdle {
            assertEquals(listOf("start:Établir la liste", "cancel", "close"), f.calls)
            assertNull(f.control.panel.value)
        }
    }

    @Test
    fun restoringTheSameDraftDoesNotRestoreThePassword() {
        f.draft()
        val restoration = StateRestorationTester(compose)
        var marker = 0
        restoration.setContent {
            val kept by rememberSaveable { mutableStateOf(++marker) }
            Text("Marker $kept")
            VelodyTheme { TaskDialog(f.control) }
        }
        click("This phone")
        password.performTextInput(f.invitation)
        compose.onNodeWithText("Review task").assertIsEnabled()
        restoration.emulateSavedInstanceStateRestore()
        compose.onNodeWithText("Marker 1").assertExists()
        compose.onNodeWithText(f.goal).assertExists()
        assertEquals("", password.fetchSemanticsNode().config[SemanticsProperties.EditableText].text)
        compose.onNodeWithText("Review task").assertIsNotEnabled()
    }

    @Test
    fun anOldSheetClosingCannotHideTheNextDraftOrTheCompletedResult() {
        f.control.open()
        show()
        val manual = f.view
        compose.runOnIdle { f.draft() }
        compose.onNodeWithText(f.goal).assertExists()
        compose.runOnIdle { f.control.sheetClosed(manual) }
        click("This phone")
        password.performTextInput(f.invitation)
        click("Review task")
        click("Send task")
        val working = f.view
        compose.runOnIdle {
            f.answer = { RideStatus(0, 2, 1, "reply", "확인된 결과") }
            f.tick()
        }
        compose.onNodeWithText("확인된 결과").assertExists()
        compose.runOnIdle { f.control.sheetClosed(working) }
        click("Close")
        compose.runOnIdle { assertNull(f.control.panel.value) }
    }

    @Test
    fun declineAndDisconnectDiscardTheInvitationEvenWhenIdReturns() {
        f.draft()
        show()
        password.performTextInput(f.invitation)
        click("Decline")
        compose.runOnIdle {
            assertTrue(f.calls.isEmpty())
            assertEquals(listOf("declined"), f.states)
            f.link++
            f.control.bind(f.link)
            f.draft()
        }
        assertEquals("", password.fetchSemanticsNode().config[SemanticsProperties.EditableText].text)
        password.performTextInput(f.invitation)
        click("This phone")
        click("Review task")
        compose.onNodeWithText("Send task").assertIsEnabled()
        compose.runOnIdle {
            f.link = 0L
            f.control.linkLost()
        }
        compose.onNodeWithText("Send task").assertDoesNotExist()
        compose.runOnIdle { assertEquals(listOf("close"), f.calls) }
    }

    @Test
    fun settingsEntryNeedsVoiceAndCastingIsDisabledForTheEntireTask() {
        val controller = PreviewVoiceController()
        compose.setContent {
            val ui by controller.ui.collectAsState()
            val panel by f.control.panel.collectAsState()
            VelodyTheme {
                SettingsSheet(ui, controller, Broadcast(false, false), {}, {}, {},
                    openTasks = { f.control.open() }, taskOpen = panel != null)
            }
        }
        compose.onNodeWithText("Android task").assertIsNotEnabled()
        compose.runOnIdle { controller.set(UiState(connection = Connection.ONLINE)) }
        compose.onNodeWithContentDescription("Cast screen").assertIsEnabled()
        click("Android task")
        compose.onNodeWithContentDescription("Cast screen").assertIsNotEnabled()
        compose.onNodeWithText("View Android task").assertIsEnabled()
    }
}
