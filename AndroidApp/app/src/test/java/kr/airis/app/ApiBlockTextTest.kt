package kr.airis.app

import kr.airis.app.ui.apiBlockText
import kr.airis.core.ApiSide
import kr.airis.core.ApiVerdict
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ApiBlockTextTest {
    @Test fun newerServerTellsTheUserToUpdateTheApp() {
        assertEquals(
            "The app and server API versions don't match, so this app can't be used.\n\nApp API version: 0.1\nServer API version: 0.2\n\nUpdate the app.",
            apiBlockText(ApiVerdict.Mismatch("0.2", ApiSide.APP_OLDER)),
        )
    }

    @Test fun missingFieldSaysTheServerIsUnknown() {
        val text = apiBlockText(ApiVerdict.Mismatch(null, ApiSide.UNKNOWN))
        assertTrue(text.contains("Server API version: Unknown"))
        assertTrue(text.endsWith("The server may be an old version."))
    }
}
