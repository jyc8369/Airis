package kr.airis.core

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PushClientTest {
    @Test fun registerAndUnregisterSendTheSameBody() = FakeRelay().use { relay ->
        val api = RelayClient(ServerConfig(relay.url))
        runBlocking {
            api.registerPush("tok-1")
            api.unregisterPush("tok-1")
        }
        assertEquals(
            listOf("POST {\"platform\":\"fcm\",\"token\":\"tok-1\"}", "DELETE {\"platform\":\"fcm\",\"token\":\"tok-1\"}"),
            relay.pushDevices,
        )
        assertTrue(relay.requests.contains("POST /v1/push/devices"))
        assertTrue(relay.requests.contains("DELETE /v1/push/devices"))
    }

    @Test fun capabilitiesComeFromGetPush() = FakeRelay().use { relay ->
        val api = RelayClient(ServerConfig(relay.url))
        assertEquals(PushCapabilities(fcm = true, apns = false), runBlocking { api.pushCapabilities() })
        relay.pushFcm = false
        assertFalse(runBlocking { api.pushCapabilities() }.fcm)
    }

    @Test(expected = ApiException::class)
    fun failedRegistrationIsThrown() = FakeRelay().use { relay ->
        relay.pushStatus = 500
        runBlocking { RelayClient(ServerConfig(relay.url)).registerPush("tok-1") }
    }
}
