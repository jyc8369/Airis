package kr.airis.app

import android.graphics.Bitmap
import android.graphics.Canvas
import androidx.activity.ComponentActivity
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.longClick
import java.io.File
import kr.airis.app.ui.AirisTheme
import kr.airis.app.ui.ChatScreen
import kr.airis.app.ui.ContextReportSheet
import kr.airis.app.ui.AgentsScreen
import kr.airis.app.ui.ConversationMenu
import kr.airis.app.ui.EnginePicker
import kr.airis.app.ui.SessionListScreen
import kr.airis.app.ui.SettingsScreen
import kr.airis.app.ui.UpdateBand
import kr.airis.app.ui.UsageScreen
import kr.airis.core.Agent
import kr.airis.core.AgentState
import kr.airis.core.Attachment
import kr.airis.core.ContextUsage
import kr.airis.core.OutgoingFile
import kr.airis.core.UsageBar
import kr.airis.core.AppState
import kr.airis.core.ChatState
import kr.airis.core.Conversation
import kr.airis.core.Engine
import kr.airis.core.Entry
import kr.airis.core.Link
import kr.airis.core.ModelOption
import kr.airis.core.Role
import kr.airis.core.RunState
import kr.airis.core.UsageCard
import kr.airis.core.UsageLevel
import kr.airis.core.UsageRow
import kr.airis.core.UsageState
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** Renders the real screens on the JVM; screenshots land in app/build/screens. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [36], qualifiers = "ko-rKR-w400dp-h860dp-xhdpi", application = android.app.Application::class)
class ScreensTest {
    @get:Rule val rule = createAndroidComposeRule<ComponentActivity>()

    private fun show(content: @Composable () -> Unit) =
        rule.setContent { AirisTheme { Surface(color = Color.Black) { content() } } }

    private fun shot(name: String) {
        rule.runOnUiThread {
            val view = rule.activity.window.decorView
            val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
            view.draw(Canvas(bitmap))
            File("build/screens").mkdirs()
            File("build/screens/$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
        }
    }

    private val now = System.currentTimeMillis()
    private fun conversation(id: Long, title: String, engine: Engine, state: RunState) =
        Conversation(id, title, engine, state = state, updated = now - id * 3_600_000)

    @Test fun usageCards() {
        val cards = listOf(
            UsageCard(
                Engine.CLAUDE, "Claude", null, null,
                listOf(
                    UsageRow("5시간", 94.0, "94% 사용", UsageLevel.WARN, "3시간 12분 뒤 초기화"),
                    UsageRow("주간", 23.0, "23% 사용", UsageLevel.NORMAL, "12월 30일 14:00 초기화"),
                ),
            ),
            UsageCard(Engine.CODEX, "Codex", null, "로그인이 필요합니다.", emptyList()),
            UsageCard(Engine.GROK, "Grok", "Premium", null, listOf(UsageRow("주간", 97.0, "97% 사용", UsageLevel.DANGER, null))),
        )
        show { UsageScreen(UsageState.Ready(cards), {}, {}) }
        rule.onNodeWithText("94% 사용").assertIsDisplayed()
        rule.onNodeWithText("3시간 12분 뒤 초기화").assertIsDisplayed()
        rule.onNodeWithText("로그인이 필요합니다.").assertIsDisplayed()
        rule.onNodeWithText("Premium").assertIsDisplayed()
        shot("usage")
    }

    @Test fun usageOldServer() {
        show { UsageScreen(UsageState.Old, {}, {}) }
        rule.onNodeWithText("이 서버는 사용량 기능이 없습니다. 서버를 업데이트해 주세요.").assertIsDisplayed()
    }

    @Test fun sessionList() {
        show {
            SessionListScreen(
                AppState(
                    conversations = listOf(
                        conversation(1, "백업 상태 점검", Engine.CLAUDE, RunState.RUNNING),
                        conversation(2, "안드로이드 빌드 오류", Engine.CODEX, RunState.IDLE),
                        conversation(3, "", Engine.GROK, RunState.INTERRUPTED),
                    ),
                    listLoaded = true,
                    link = Link.ONLINE,
                ),
                {}, { _, _, _ -> }, {}, {}, {},
            )
        }
        rule.onNodeWithText("진행 중").assertIsDisplayed()
        rule.onNodeWithText("최근").assertIsDisplayed()
        shot("list")
    }

    @Test fun chatSendAndStop() {
        var draft by mutableStateOf("")
        val sent = mutableListOf<String>()
        var stopped = 0
        val answer = "## 점검 결과\n백업은 **정상**입니다. `backup` 로그를 확인했습니다.\n\n- 마지막 백업: 오늘 03:00\n- 실패: 없음\n\n" +
            "| 대상 | 상태 | 크기 |\n|---|---|---|\n| server-a | 성공 | 29 GB |\n| server-b | 성공 | 4 GB |\n\n```bash\nbackup-client list --repository backup@storage\n```"
        val chat = ChatState(
            1,
            info = conversation(1, "백업 상태 점검", Engine.CLAUDE, RunState.RUNNING),
            entries = listOf(
                Entry(1, Role.USER, Engine.CLAUDE, "백업 상태 점검해 줘"),
                Entry(2, Role.ASSISTANT, Engine.CLAUDE, answer),
                Entry(3, Role.USER, Engine.CLAUDE, "복원 시험도 해 줘"),
            ),
            statuses = listOf("명령 실행 중", "파일 읽는 중"),
            loaded = true,
            runningSince = now - 12_000,
            model = "claude-opus",
            effort = "high",
            context = 23_456,
        )
        // The "working" timer never lets the clock go idle, so it is advanced by hand.
        rule.mainClock.autoAdvance = false
        show { ChatScreen(chat, Link.ONLINE, draft, { draft = it }, {}, { text, _, _ -> sent += text }, { stopped++ }, { _, _, _ -> }) }
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("claude-opus · high · 컨텍스트 23.5k").assertIsDisplayed()
        shot("chat")
        rule.onNodeWithContentDescription("멈춤").performClick()
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithContentDescription("메시지 입력").performTextInput("로그도 ")
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithContentDescription("보내기").performClick()
        rule.mainClock.advanceTimeBy(500)
        assertEquals(1, stopped)
        assertEquals(listOf("로그도"), sent)
    }

    @Test fun modelAndEffortAreChosenFromLists() {
        val models = mapOf(
            Engine.CLAUDE to listOf(ModelOption("opus", "Opus", listOf("low", "high")), ModelOption("haiku", "Haiku")),
            Engine.CODEX to listOf(ModelOption("c1", "Codex One", listOf("medium"))),
        )
        val picked = mutableListOf<Triple<Engine, String?, String?>>()
        show { EnginePicker("새 대화", "시작", Engine.CLAUDE, models, null, null) { e, m, f -> picked += Triple(e, m, f) } }
        // Nothing to type into, so no keyboard can open.
        rule.onAllNodes(hasSetTextAction()).assertCountEquals(0)
        fun choose(row: String, item: String) {
            rule.onNodeWithText(row).performClick()
            rule.onNodeWithText(item).performClick()
        }
        // With the default model there is no effort to choose.
        rule.onNodeWithText("추론 강도").performClick()
        rule.onNodeWithText("high").assertDoesNotExist()
        rule.onAllNodesWithText("기본값")[2].performClick()

        choose("모델", "Opus")
        choose("추론 강도", "high")
        shot("picker")
        rule.onNodeWithText("시작").performClick()
        // A model without that effort drops it.
        choose("모델", "Haiku")
        rule.onNodeWithText("시작").performClick()
        choose("모델", "Opus")
        choose("추론 강도", "low")
        rule.onNodeWithText("Codex").performClick()
        rule.onNodeWithText("시작").performClick()
        assertEquals(
            listOf(
                Triple(Engine.CLAUDE, "opus", "high"),
                Triple(Engine.CLAUDE, "haiku", null),
                Triple(Engine.CODEX, null, null),
            ),
            picked,
        )
    }

    @Test fun newConversationSheetHasNoTextFields() {
        show { SessionListScreen(AppState(listLoaded = true, link = Link.ONLINE), {}, { _, _, _ -> }, {}, {}, {}) }
        rule.onNodeWithText("새 대화").performClick()
        rule.onNodeWithText("시작").assertExists()
        rule.onNodeWithText("모델").assertExists()
        rule.onAllNodes(hasSetTextAction()).assertCountEquals(0)
    }

    @Test fun settingsRejectsPublicHttp() {
        val saved = mutableListOf<String>()
        show { SettingsScreen("http://10.0.0.5:8788", Link.NOT_CONFIGURED, true, false, {}, {}, { saved += it }) }
        rule.onNodeWithText("저장하고 연결").performClick()
        rule.onNodeWithText("암호화되지 않은 http", substring = true).assertIsDisplayed()
        rule.onNodeWithText("배터리 최적화 설정 열기").assertExists()
        assertEquals(0, saved.size)
        shot("settings")
    }

    @Test fun updateBandOverTheList() {
        var tapped = 0
        show {
            Box(Modifier.fillMaxSize()) {
                SessionListScreen(AppState(listLoaded = true, link = Link.ONLINE), {}, { _, _, _ -> }, {}, {}, {})
                UpdateBand("0.1.2") { tapped++ }
            }
        }
        rule.onNodeWithText("새 버전 0.1.2 설치").performClick()
        assertEquals(1, tapped)
        shot("update_band")
    }

    @Test fun settingsShowsVersionAndUpdateCheck() {
        var checked = 0
        show {
            SettingsScreen(
                "http://100.64.0.1:8788", Link.ONLINE, false, true, {}, {}, {},
                appVersion = "0.1.2 (6)", updateNotice = "최신 버전입니다. (현재 0.1.2)", onCheckUpdate = { checked++ },
            )
        }
        rule.onNodeWithText("현재 버전 0.1.2 (6)").assertIsDisplayed()
        rule.onNodeWithText("업데이트 확인").performClick()
        assertEquals(1, checked)
        shot("settings_update")
    }

    @Test fun connectionOnlyWhenNeededAndQuietWhenIdle() {
        fun plan(front: Boolean, service: Boolean, running: Boolean, always: Boolean = false) =
            connectionPlan(front, service, running, always)
        assertEquals(true to 60, plan(front = true, service = false, running = false, always = true))
        assertEquals(true to 60, plan(front = false, service = true, running = true))
        // The grace period before the service stops must not reconnect.
        assertEquals(true to 60, plan(front = false, service = true, running = false))
        assertEquals(true to 300, plan(front = false, service = true, running = false, always = true))
        assertEquals(false, plan(front = false, service = false, running = true).first)
        assertEquals(false, serviceNeeded(Link.ONLINE, always = false, anyRunning = false))
        assertEquals(true, serviceNeeded(Link.OFFLINE, always = false, anyRunning = true))
        assertEquals(false, serviceNeeded(Link.AUTH_FAILED, always = true, anyRunning = true))
    }

    private val withContext = Conversation(
        1, "디자인 리뷰", Engine.CLAUDE, model = "opus", effort = "high", state = RunState.RUNNING, updated = now,
        context = ContextUsage(used = 84_000, window = 200_000, model = "opus", compactions = 1, updated = now),
        agents = listOf(
            Agent("a", "자료 조사", AgentState.RUNNING, started = now - 288_000, status = "문서 3개 읽는 중"),
            Agent("b", "테스트 작성", AgentState.RUNNING, started = now - 233_000, status = "관련 문서 찾는 중"),
            Agent("c", "용어 정리", AgentState.DONE, started = now - 100_000, ended = now - 2_000),
            Agent("d", "빌드 확인", AgentState.FAILED, started = now - 30_000, ended = now, status = "컴파일 오류 2건"),
        ),
    )

    @Test fun chatWithRingAgentsAndAttachments() {
        val chat = ChatState(
            1,
            info = withContext,
            entries = listOf(
                Entry(
                    1, Role.USER, Engine.CLAUDE, "이 캡처와 회의록도 같이 봐 줘",
                    attachments = listOf(Attachment("0a", "회의록.pdf", 587), Attachment("0b", "notes.txt", 2048)),
                ),
                Entry(2, Role.ASSISTANT, Engine.CLAUDE, "## 정리\n- 화면 구성은 그대로 둡니다."),
            ),
            loaded = true,
            runningSince = now - 12_000,
            model = "opus",
            effort = "high",
        )
        rule.mainClock.autoAdvance = false
        show {
            ChatScreen(
                chat, Link.ONLINE, "", {}, {}, { _, _, _ -> }, {}, { _, _, _ -> },
                usage = UsageState.Ready(emptyList()),
            )
        }
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("42").assertIsDisplayed()
        rule.onNodeWithText("하위 에이전트 2개 작업 중").assertIsDisplayed()
        rule.onNodeWithText("회의록.pdf").assertIsDisplayed()
        shot("chat-02")
    }

    @Test fun contextReportShowsOnlyWhatTheServerSent() {
        show { ContextReportSheet(withContext, withContext.context!!, running = false, onCompact = {}, onDismiss = {}) }
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("남은 토큰 116,000").assertIsDisplayed()
        rule.onNodeWithText("컨텍스트 압축").assertIsDisplayed()
        rule.onNodeWithText("항목별 토큰").assertDoesNotExist()
        shot("context-report")
    }

    /** The nested example of the design: a failed child under a running branch, and a waiting-free finish. */
    private val nestedAgents = listOf(
        Agent("a", "서버 기능 만들기", AgentState.RUNNING, started = now - 160_000, status = "파일 고치는 중"),
        Agent("b", "시험 실행", AgentState.RUNNING, started = now - 51_000, status = "cargo test", parent = "a", model = "haiku"),
        Agent("c", "문서 조사", AgentState.DONE, started = now - 38_000, ended = now - 1_000),
        Agent("d", "앱 화면 만들기", AgentState.RUNNING, started = now - 115_000, status = "빌드 중"),
        Agent("e", "API 읽기", AgentState.DONE, started = now - 14_000, ended = now - 2_000, parent = "d"),
        Agent("f", "빌드 확인", AgentState.FAILED, started = now - 30_000, ended = now - 1_000, status = "컴파일 오류 2건", parent = "d"),
    )

    @Test fun agentsTreeShowsNestedAgentsWithAFailedChild() {
        show { AgentsScreen(nestedAgents, "Claude (주 대화)", "디자인 리뷰") {} }
        rule.mainClock.autoAdvance = false
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("하위 에이전트").assertIsDisplayed()
        rule.onNodeWithText("모두 6개").assertIsDisplayed()
        rule.onNodeWithText("작업 중 3").assertIsDisplayed()
        rule.onNodeWithText("완료 2").assertIsDisplayed()
        rule.onNodeWithText("실패 1").assertIsDisplayed()
        rule.onNodeWithText("Claude (주 대화)").assertIsDisplayed()
        rule.onNodeWithText("컴파일 오류 2건", substring = true).assertIsDisplayed()
        rule.onNodeWithText("API 읽기", substring = true).assertIsDisplayed()
        shot("agents-tree")
    }

    @Test fun agentDetailShowsOnlyWhatTheAgentHas() {
        show { AgentsScreen(nestedAgents, "Claude (주 대화)", "디자인 리뷰") {} }
        rule.mainClock.autoAdvance = false
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("시험 실행", substring = true).performClick()
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("맡긴 쪽").assertIsDisplayed()
        rule.onNodeWithText("모델").assertIsDisplayed()
        rule.onNodeWithText("haiku").assertIsDisplayed()
        rule.onNodeWithText("걸린 시간").assertIsDisplayed()
        rule.onNodeWithText("아래에 맡긴 것").assertDoesNotExist()
        shot("agents-detail")
    }

    @Test fun agentDetailListsWhatItHandedOn() {
        show { AgentsScreen(nestedAgents, "Claude (주 대화)", "디자인 리뷰") {} }
        rule.mainClock.autoAdvance = false
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("앱 화면 만들기", substring = true).performClick()
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("아래에 맡긴 것").assertIsDisplayed()
        rule.onNodeWithText("2개 (API 읽기, 빌드 확인)").assertIsDisplayed()
        rule.onNodeWithText("모델").assertDoesNotExist()
        rule.onNodeWithText("지금 하는 일").assertIsDisplayed()
        rule.onNodeWithText("빌드 중").assertIsDisplayed()
    }

    @Test fun emptyAgentListSaysSo() {
        show { AgentsScreen(emptyList(), "Claude (주 대화)", "") {} }
        rule.mainClock.autoAdvance = false
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("하위 에이전트가 없습니다.").assertIsDisplayed()
        rule.onNodeWithText("실패", substring = true).assertDoesNotExist()
    }

    @Test fun listMenuAndArchiveSection() {
        val archived = Conversation(4, "지난 주 정리", Engine.GROK, updated = now - 7_200_000, archived = true)
        show {
            SessionListScreen(
                AppState(conversations = listOf(withContext, conversation(2, "안드로이드 빌드 오류", Engine.CODEX, RunState.IDLE), archived), listLoaded = true, link = Link.ONLINE),
                {}, { _, _, _ -> }, {}, {}, {},
            )
        }
        rule.onNodeWithText("아카이브 · 1").performClick()
        rule.onNodeWithText("지난 주 정리").assertIsDisplayed()
        shot("list-archive")
        rule.onNodeWithText("디자인 리뷰").performTouchInput { longClick() }
        rule.onNodeWithText("이름 바꾸기").assertIsDisplayed()
        rule.onNodeWithText("아카이브").assertIsDisplayed()
        rule.onNodeWithText("삭제").assertIsDisplayed()
        shot("list-menu")
    }

    @Test fun chatMenuOffersCompactOnlyWhereSupported() {
        show { ConversationMenu(true, {}, archived = false, onRename = {}, onArchive = {}, onDelete = {}, onCompact = {}) }
        rule.onNodeWithText("컨텍스트 압축").assertIsDisplayed()
        rule.onNodeWithText("아카이브").assertIsDisplayed()
        shot("chat-menu")
    }
}
