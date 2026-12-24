package io.github.yhzion.velody.ui

import android.app.Application
import android.content.Intent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.core.app.ApplicationProvider
import io.github.yhzion.velody.voice.Connector
import io.github.yhzion.velody.voice.ConnectorRead
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w475dp-h900dp")
class ConnectorSettingsTest {
    private val compose = createComposeRule()

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(HostActivityRule()).around(compose)

    private val company = Connector(
        "company", "회사 메일과 일정", "Microsoft 365, Claude를 통해", "읽기만 해요.", "on", "사용 중", "", "3분 전에 읽었어요",
        listOf(ConnectorRead("mail", "메일", false), ConnectorRead("calendar", "일정", true)),
    )
    private var connectors by mutableStateOf(listOf(company))
    private var online by mutableStateOf(true)
    private var requests = 0
    private var pressed = emptyList<String>()
    private val touches = mutableListOf<Triple<String, String, Boolean>>()
    private val restoration = StateRestorationTester(compose)

    private fun show() = restoration.setContent {
        VelodyTheme { ConnectorSettings(connectors, online, { requests++ }, { id, name, on -> touches.add(Triple(id, name, on)) }, { pressed += "connect $it" }, { pressed += "disconnect $it" }) }
    }

    @Test
    fun `it shows how a service stands and each switch speaks of its own thing`() {
        show()
        for (text in listOf("연결", "회사 메일과 일정", "사용 중", "3분 전에 읽었어요", "읽기만 해요.")) compose.onNodeWithText(text).assertIsDisplayed()
        compose.onNodeWithText("다시 확인").assertDoesNotExist()
        compose.onNodeWithContentDescription("회사 메일과 일정, 일정 읽기").assertIsOn()
        compose.onNodeWithContentDescription("회사 메일과 일정, 메일 읽기").assertIsOff().performClick()
        assertEquals(listOf(Triple("company", "mail", true)), touches)
    }

    @Test
    fun `what does not work says so and can be looked at again`() {
        connectors = listOf(company.copy(state = "off", status = "로그인 풀림", note = "컴퓨터에서 다시 로그인하면 돼요.", again = "다시 확인"))
        show()
        compose.onNodeWithText("컴퓨터에서 다시 로그인하면 돼요.").assertIsDisplayed()
        compose.onNodeWithText("다시 확인").performClick()
        compose.runOnIdle { assertEquals("once when it opened and once for the touch", 2, requests) }
    }

    @Test
    fun `he signs in and out and passes the link on with the buttons the gateway names`() {
        connectors = listOf(company.copy(id = "microsoft", account = "boss@company.example", trouble = "로그인을 마치지 못했어요.", connect = "승인 요청하기", disconnect = "연결 끊기", share = "승인해 주세요. https://login.example/adminconsent"))
        show()
        for (text in listOf("boss@company.example", "로그인을 마치지 못했어요.")) compose.onNodeWithText(text).assertIsDisplayed()
        compose.onNodeWithText("승인 요청하기").performClick()
        compose.onNodeWithText("연결 끊기").performClick()
        compose.onNodeWithText("승인 링크 보내기").performClick()
        assertEquals(listOf("connect microsoft", "disconnect microsoft"), pressed)
        val chooser = shadowOf(ApplicationProvider.getApplicationContext<Application>()).nextStartedActivity
        val sent = chooser.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
        assertEquals(Intent.ACTION_CHOOSER to "승인해 주세요. https://login.example/adminconsent", chooser.action to sent?.getStringExtra(Intent.EXTRA_TEXT))
    }

    @Test
    fun `it asks when the link is there and after the app was made anew`() {
        online = false
        show()
        compose.onNodeWithContentDescription("회사 메일과 일정, 메일 읽기").assertIsNotEnabled()
        compose.runOnIdle { assertEquals(0, requests) }
        online = true
        compose.runOnIdle { assertEquals(1, requests) }
        restoration.emulateSavedInstanceStateRestore()
        compose.onNodeWithText("사용 중").assertIsDisplayed()
        compose.runOnIdle { assertEquals(2, requests) }
    }

    @Test
    fun `a gateway that knows no services leaves no empty section`() {
        connectors = emptyList()
        show()
        compose.onNodeWithText("연결").assertDoesNotExist()
        connectors = listOf(company)
        compose.onNodeWithText("연결").assertIsDisplayed()
    }
}
