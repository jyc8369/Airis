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
import kr.airis.app.ui.SideChatSheet
import kr.airis.core.ConvSide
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
                    UsageRow("5-hour", 94.0, "94% used", UsageLevel.WARN, now + 3 * 3_600_000L + 12 * 60_000L),
                    UsageRow("Weekly", 23.0, "23% used", UsageLevel.NORMAL, now + 6 * 86_400_000L),
                ),
            ),
            UsageCard(Engine.CODEX, "Codex", null, "Login required.", emptyList()),
        )
        show { UsageScreen(UsageState.Ready(cards), {}, {}) }
        rule.onNodeWithText("94% used").assertIsDisplayed()
        // The clock keeps moving, so only the stable part of the reset line is checked.
        rule.onNodeWithText("in 3h 1", substring = true).assertIsDisplayed()
        rule.onAllNodesWithText("Resets", substring = true).assertCountEquals(2)
        rule.onNodeWithText("Login required.").assertIsDisplayed()
        shot("usage")
    }

    @Test fun usageOldServer() {
        show { UsageScreen(UsageState.Old, {}, {}) }
        rule.onNodeWithText("This server doesn't support usage. Please update the server.").assertIsDisplayed()
    }

    @Test fun sessionList() {
        show {
            SessionListScreen(
                AppState(
                    conversations = listOf(
                        conversation(1, "백업 상태 점검", Engine.CLAUDE, RunState.RUNNING),
                        conversation(2, "안드로이드 빌드 오류", Engine.CODEX, RunState.IDLE),
                        conversation(3, "", Engine.CLAUDE, RunState.INTERRUPTED),
                    ),
                    listLoaded = true,
                    link = Link.ONLINE,
                ),
                {}, { _, _, _ -> }, {}, {}, {},
            )
        }
        rule.onNodeWithText("In progress").assertIsDisplayed()
        rule.onNodeWithText("Recent").assertIsDisplayed()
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
        rule.onNodeWithText("claude-opus · high").assertIsDisplayed()
        rule.onNodeWithContentDescription("Context usage unknown").assertIsDisplayed()
        shot("chat")
        rule.onNodeWithContentDescription("Stop").performClick()
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithContentDescription("Message input").performTextInput("로그도 ")
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithContentDescription("Send").performClick()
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
        show { EnginePicker("New chat", "Start", Engine.CLAUDE, models, null, null) { e, m, f -> picked += Triple(e, m, f) } }
        // Nothing to type into, so no keyboard can open.
        rule.onAllNodes(hasSetTextAction()).assertCountEquals(0)
        fun choose(row: String, item: String) {
            rule.onNodeWithText(row).performClick()
            rule.onNodeWithText(item).performClick()
        }
        // With the default model there is no effort to choose.
        rule.onNodeWithText("Effort").performClick()
        rule.onNodeWithText("high").assertDoesNotExist()
        rule.onAllNodesWithText("Default")[2].performClick()

        choose("Model", "Opus")
        choose("Effort", "high")
        shot("picker")
        rule.onNodeWithText("Start").performClick()
        // A model without that effort drops it.
        choose("Model", "Haiku")
        rule.onNodeWithText("Start").performClick()
        choose("Model", "Opus")
        choose("Effort", "low")
        rule.onNodeWithText("Codex").performClick()
        rule.onNodeWithText("Start").performClick()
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
        rule.onNodeWithText("New chat").performClick()
        rule.onNodeWithText("Start").assertExists()
        rule.onNodeWithText("Model").assertExists()
        rule.onAllNodes(hasSetTextAction()).assertCountEquals(0)
    }

    @Test fun settingsRejectsPublicHttp() {
        val saved = mutableListOf<String>()
        show { SettingsScreen("http://10.0.0.5:8788", Link.NOT_CONFIGURED, true, false, {}, {}, { saved += it }) }
        rule.onNodeWithText("Save and connect").performClick()
        rule.onNodeWithText("Plain http works only", substring = true).assertIsDisplayed()
        rule.onNodeWithText("Open battery optimization settings").assertExists()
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
        rule.onNodeWithText("Install version 0.1.2").performClick()
        assertEquals(1, tapped)
        shot("update_band")
    }

    @Test fun settingsShowsVersionAndUpdateCheck() {
        var checked = 0
        show {
            SettingsScreen(
                "http://100.64.0.1:8788", Link.ONLINE, false, true, {}, {}, {},
                appVersion = "0.1.2 (6)", updateNotice = "You're up to date. (current 0.1.2)", onCheckUpdate = { checked++ },
            )
        }
        rule.onNodeWithText("Current version 0.1.2 (6)").assertIsDisplayed()
        rule.onNodeWithText("Check for updates").performClick()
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
        rule.onNodeWithContentDescription("Context usage 42%").assertIsDisplayed()
        rule.onNodeWithText("2 sub-agents running").assertIsDisplayed()
        rule.onNodeWithText("회의록.pdf").assertIsDisplayed()
        shot("chat-02")
    }

    @Test fun assistantAttachmentsWithAndWithoutText() {
        val picture = java.io.ByteArrayOutputStream().also {
            Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888)
                .compress(Bitmap.CompressFormat.PNG, 100, it)
        }.toByteArray()
        val chat = ChatState(
            1, info = conversation(1, "Files", Engine.CLAUDE, RunState.IDLE),
            entries = listOf(
                Entry(1, Role.ASSISTANT, Engine.CLAUDE, "Here is the picture",
                    attachments = listOf(Attachment("image", "reply.png", picture.size.toLong()))),
                Entry(2, Role.ASSISTANT, Engine.CLAUDE, "",
                    attachments = listOf(Attachment("file", "report.pdf", 123))),
            ),
            loaded = true,
        )
        show {
            ChatScreen(chat, Link.ONLINE, "", {}, {}, { _, _, _ -> }, {}, { _, _, _ -> },
                load = { id -> if (id == "image") picture else ByteArray(0) })
        }
        rule.onNodeWithText("Here is the picture").assertIsDisplayed()
        rule.onNodeWithContentDescription("reply.png").assertIsDisplayed()
        rule.onNodeWithText("report.pdf").assertIsDisplayed()
    }

    @Test fun contextReportShowsOnlyWhatTheServerSent() {
        show { ContextReportSheet(withContext, withContext.context!!, running = false, onCompact = {}, onDismiss = {}) }
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("Tokens left 116,000").assertIsDisplayed()
        rule.onNodeWithText("Compact context").assertIsDisplayed()
        rule.onNodeWithText("Tokens by item").assertDoesNotExist()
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
        show { AgentsScreen(nestedAgents, "Claude (main chat)", "디자인 리뷰") {} }
        rule.mainClock.autoAdvance = false
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("Sub-agents").assertIsDisplayed()
        rule.onNodeWithText("All 6").assertIsDisplayed()
        rule.onNodeWithText("Running 3").assertIsDisplayed()
        rule.onNodeWithText("Done 2").assertIsDisplayed()
        rule.onNodeWithText("Failed 1").assertIsDisplayed()
        rule.onNodeWithText("Claude (main chat)").assertIsDisplayed()
        rule.onNodeWithText("컴파일 오류 2건", substring = true).assertIsDisplayed()
        rule.onNodeWithText("API 읽기", substring = true).assertIsDisplayed()
        shot("agents-tree")
    }

    @Test fun agentDetailShowsOnlyWhatTheAgentHas() {
        show { AgentsScreen(nestedAgents, "Claude (main chat)", "디자인 리뷰") {} }
        rule.mainClock.autoAdvance = false
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("시험 실행", substring = true).performClick()
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("Delegated by").assertIsDisplayed()
        rule.onNodeWithText("Model").assertIsDisplayed()
        rule.onNodeWithText("haiku").assertIsDisplayed()
        rule.onNodeWithText("Elapsed").assertIsDisplayed()
        rule.onNodeWithText("Delegated below").assertDoesNotExist()
        shot("agents-detail")
    }

    @Test fun agentDetailListsWhatItHandedOn() {
        show { AgentsScreen(nestedAgents, "Claude (main chat)", "디자인 리뷰") {} }
        rule.mainClock.autoAdvance = false
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("앱 화면 만들기", substring = true).performClick()
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("Delegated below").assertIsDisplayed()
        rule.onNodeWithText("2 (API 읽기, 빌드 확인)").assertIsDisplayed()
        rule.onNodeWithText("Model").assertDoesNotExist()
        rule.onNodeWithText("Current step").assertIsDisplayed()
        rule.onNodeWithText("빌드 중").assertIsDisplayed()
    }

    @Test fun emptyAgentListSaysSo() {
        show { AgentsScreen(emptyList(), "Claude (main chat)", "") {} }
        rule.mainClock.autoAdvance = false
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("No sub-agents.").assertIsDisplayed()
        rule.onNodeWithText("Failed", substring = true).assertDoesNotExist()
    }

    @Test fun listMenuAndArchiveSection() {
        val archived = Conversation(4, "지난 주 정리", Engine.CLAUDE, updated = now - 7_200_000, archived = true)
        show {
            SessionListScreen(
                AppState(conversations = listOf(withContext, conversation(2, "안드로이드 빌드 오류", Engine.CODEX, RunState.IDLE), archived), listLoaded = true, link = Link.ONLINE),
                {}, { _, _, _ -> }, {}, {}, {},
            )
        }
        rule.onNodeWithText("Archive · 1").performClick()
        rule.onNodeWithText("지난 주 정리").assertIsDisplayed()
        shot("list-archive")
        rule.onNodeWithText("디자인 리뷰").performTouchInput { longClick() }
        rule.onNodeWithText("Rename").assertIsDisplayed()
        rule.onNodeWithText("Archive").assertIsDisplayed()
        rule.onNodeWithText("Delete").assertIsDisplayed()
        shot("list-menu")
    }

    @Test fun chatMenuOffersCompactOnlyWhereSupported() {
        show { ConversationMenu(true, {}, archived = false, onRename = {}, onArchive = {}, onDelete = {}, onCompact = {}) }
        rule.onNodeWithText("Compact context").assertIsDisplayed()
        rule.onNodeWithText("Archive").assertIsDisplayed()
        shot("chat-menu")
    }

    @Test fun sideChatShowsAnswersErrorsAndTheFork() {
        val side = ConvSide().newTab(1).ask(1, "캐시는 어디에 있나요?").settle(1, 0, "캐시는 `.cache`에 있습니다.", null)
            .ask(1, "다시 묻기").settle(1, 1, null, "The server does not support this feature.")
            .ask(1, "아직 대기 중")
        show { SideChatSheet(side, {}, {}, {}, {}, {}) }
        rule.mainClock.advanceTimeBy(500)
        // Once in the tab name and once in the question bubble.
        rule.onAllNodesWithText("캐시는 어디에 있나요?").assertCountEquals(2)
        rule.onNodeWithText("The server does not support this feature.").assertIsDisplayed()
        rule.onNodeWithText("Waiting for an answer…").assertIsDisplayed()
        shot("side-chat")
    }

    @Test fun conversationMenuOffersFork() {
        show {
            ConversationMenu(expanded = true, onDismiss = {}, archived = false, onRename = {}, onArchive = {}, onDelete = {}, onFork = {})
        }
        rule.mainClock.advanceTimeBy(500)
        rule.onNodeWithText("Fork").assertIsDisplayed()
    }
}
