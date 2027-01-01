package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PushTest {
    private val a = PushRegistration("http://100.64.0.1:8788", "tok-1")

    @Test fun deviceBodyIsFcmTokenPair() {
        assertEquals("""{"platform":"fcm","token":"tok-1"}""", pushDeviceBody("tok-1"))
    }

    @Test fun capabilitiesReadFlagsAndIgnoreMissingOnes() {
        assertEquals(PushCapabilities(fcm = true, apns = false), parsePushCapabilities("""{"fcm":true,"apns":false}"""))
        assertEquals(PushCapabilities(fcm = false, apns = false), parsePushCapabilities("""{"apns":false}"""))
        assertEquals(PushCapabilities(fcm = true, apns = true), parsePushCapabilities("""{"fcm":true,"apns":true,"new":1}"""))
    }

    @Test fun stateFollowsTheOrderOfChecks() {
        assertEquals(PushState.NO_APP_CONFIG, pushState(false, true, true, true))
        assertEquals(PushState.NO_SERVER, pushState(true, false, true, true))
        assertEquals(PushState.NO_SERVER, pushState(true, true, false, true))
        assertEquals(PushState.NO_PERMISSION, pushState(true, true, true, false))
        assertEquals(PushState.AVAILABLE, pushState(true, true, true, true))
    }

    @Test fun labelsAreTheEnglishLines() {
        assertEquals("Available", PushState.AVAILABLE.label)
        assertEquals("No server set", PushState.NO_SERVER.label)
        assertEquals("App config file missing", PushState.NO_APP_CONFIG.label)
        assertEquals("Permission denied", PushState.NO_PERMISSION.label)
    }

    @Test fun nothingToDoWhenTheRegistrationIsCurrent() {
        assertEquals(PushPlan(null, null), pushPlan(a, a.server, a.token))
        assertEquals(PushPlan(null, null), pushPlan(null, null, null))
        assertEquals(PushPlan(null, null), pushPlan(null, null, "tok-1"))
    }

    @Test fun firstRegistrationSendsTheToken() {
        assertEquals(PushPlan(null, a), pushPlan(null, a.server, a.token))
    }

    @Test fun addressChangeRemovesTheOldRegistrationFirst() {
        val plan = pushPlan(a, "https://relay.example", "tok-1")
        assertEquals(a, plan.unregister)
        assertEquals(PushRegistration("https://relay.example", "tok-1"), plan.register)
    }

    @Test fun clearingTheAddressOnlyUnregisters() {
        assertEquals(PushPlan(a, null), pushPlan(a, null, "tok-1"))
    }

    @Test fun tokenRefreshReplacesTheOldToken() {
        assertEquals(PushPlan(a, PushRegistration(a.server, "tok-2")), pushPlan(a, a.server, "tok-2"))
    }

    @Test fun conversationComesFromTheDataPayload() {
        assertEquals(42L, pushConversation(mapOf("conversation" to "42")))
        assertNull(pushConversation(mapOf("conversation" to "x")))
        assertNull(pushConversation(emptyMap()))
    }
}
