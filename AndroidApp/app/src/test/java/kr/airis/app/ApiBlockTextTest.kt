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
            "앱과 서버의 API 버전이 맞지 않아 이 앱을 사용할 수 없습니다.\n\n앱 API 버전: 0.1\n서버 API 버전: 0.2\n\n앱을 업데이트하세요.",
            apiBlockText(ApiVerdict.Mismatch("0.2", ApiSide.APP_OLDER)),
        )
    }

    @Test fun missingFieldSaysTheServerIsUnknown() {
        val text = apiBlockText(ApiVerdict.Mismatch(null, ApiSide.UNKNOWN))
        assertTrue(text.contains("서버 API 버전: 알 수 없음"))
        assertTrue(text.endsWith("구버전 서버일 수 있습니다."))
    }
}
