package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Test

class ApiContractTest {
    @Test fun matchingVersionPasses() {
        assertEquals(ApiVerdict.Match, judgeApi("0.1"))
        assertEquals(ApiVerdict.Match, judgeApi(" 0.1 "))
    }

    @Test fun olderServerMeansUpdateTheServer() {
        assertEquals(ApiVerdict.Mismatch("0.0", ApiSide.SERVER_OLDER), judgeApi("0.0"))
        assertEquals(ApiVerdict.Mismatch("0.0.9", ApiSide.SERVER_OLDER), judgeApi("0.0.9"))
    }

    @Test fun newerServerMeansUpdateTheApp() {
        assertEquals(ApiVerdict.Mismatch("0.2", ApiSide.APP_OLDER), judgeApi("0.2"))
        assertEquals(ApiVerdict.Mismatch("1.0", ApiSide.APP_OLDER), judgeApi("1.0"))
    }

    @Test fun missingFieldIsAMismatchWithoutDirection() {
        assertEquals(ApiVerdict.Mismatch(null, ApiSide.UNKNOWN), judgeApi(null))
        assertEquals(ApiVerdict.Mismatch(null, ApiSide.UNKNOWN), judgeApi("  "))
    }

    @Test fun unreadableVersionIsAMismatchWithoutDirection() {
        assertEquals(ApiVerdict.Mismatch("beta", ApiSide.UNKNOWN), judgeApi("beta"))
        // Equal numbers but different text are still a difference, with no direction.
        assertEquals(ApiVerdict.Mismatch("0.1.0", ApiSide.UNKNOWN), judgeApi("0.1.0"))
    }

    @Test fun partsAreComparedAsNumbers() {
        assertEquals(ApiVerdict.Mismatch("0.10", ApiSide.APP_OLDER), judgeApi("0.10"))
        assertEquals(-1, compareApiVersions("0.9", "0.10"))
        assertEquals(1, compareApiVersions("1.0", "0.99"))
        assertEquals(0, compareApiVersions("0.1", "0.1.0"))
        assertEquals(null, compareApiVersions("x", "0.1"))
    }
}
