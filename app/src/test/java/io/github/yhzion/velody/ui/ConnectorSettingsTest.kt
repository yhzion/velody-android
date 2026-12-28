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
        "company", "Work email and calendar", "Microsoft 365 via Claude", "Read only.", "on", "Active", "", "Last read 3 min ago",
        listOf(ConnectorRead("mail", "email", false), ConnectorRead("calendar", "calendar", true)),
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
        for (text in listOf("Connections", "Work email and calendar", "Active", "Last read 3 min ago", "Read only.")) compose.onNodeWithText(text).assertIsDisplayed()
        compose.onNodeWithText("Check again").assertDoesNotExist()
        compose.onNodeWithContentDescription("Work email and calendar, Read calendar").assertIsOn()
        compose.onNodeWithContentDescription("Work email and calendar, Read email").assertIsOff().performClick()
        assertEquals(listOf(Triple("company", "mail", true)), touches)
    }

    @Test
    fun `what does not work says so and can be looked at again`() {
        connectors = listOf(company.copy(state = "off", status = "Signed out", note = "Sign in again on your computer.", again = "Check again"))
        show()
        compose.onNodeWithText("Sign in again on your computer.").assertIsDisplayed()
        compose.onNodeWithText("Check again").performClick()
        compose.runOnIdle { assertEquals("once when it opened and once for the touch", 2, requests) }
    }

    @Test
    fun `he signs in and out and passes the link on with the buttons the gateway names`() {
        connectors = listOf(company.copy(id = "microsoft", account = "boss@company.example", trouble = "로그인을 마치지 못했어요.", connect = "Request approval", disconnect = "Disconnect", share = "승인해 주세요. https://login.example/adminconsent"))
        show()
        for (text in listOf("boss@company.example", "로그인을 마치지 못했어요.")) compose.onNodeWithText(text).assertIsDisplayed()
        compose.onNodeWithText("Request approval").performClick()
        compose.onNodeWithText("Disconnect").performClick()
        compose.onNodeWithText("Send approval link").performClick()
        assertEquals(listOf("connect microsoft", "disconnect microsoft"), pressed)
        val chooser = shadowOf(ApplicationProvider.getApplicationContext<Application>()).nextStartedActivity
        val sent = chooser.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java)
        assertEquals(Intent.ACTION_CHOOSER to "승인해 주세요. https://login.example/adminconsent", chooser.action to sent?.getStringExtra(Intent.EXTRA_TEXT))
    }

    @Test
    fun `it asks when the link is there and after the app was made anew`() {
        online = false
        show()
        compose.onNodeWithContentDescription("Work email and calendar, Read email").assertIsNotEnabled()
        compose.runOnIdle { assertEquals(0, requests) }
        online = true
        compose.runOnIdle { assertEquals(1, requests) }
        restoration.emulateSavedInstanceStateRestore()
        compose.onNodeWithText("Active").assertIsDisplayed()
        compose.runOnIdle { assertEquals(2, requests) }
    }

    @Test
    fun `a gateway that knows no services leaves no empty section`() {
        connectors = emptyList()
        show()
        compose.onNodeWithText("Connections").assertDoesNotExist()
        connectors = listOf(company)
        compose.onNodeWithText("Connections").assertIsDisplayed()
    }
}
