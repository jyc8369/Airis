package kr.airis.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.toMutableStateList
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kr.airis.app.AirisApp
import kr.airis.app.Notifications
import kr.airis.core.ApiStatus
import kr.airis.core.ConvSide
import kr.airis.core.Link
import kr.airis.core.OutgoingFile
import kr.airis.core.SlashCommand
import kr.airis.core.exchanges
import kr.airis.core.parseSlash

/** The two top-level tabs. Both keep their state while the other is shown. */
enum class MainTab { CHAT, DOCS, AGENTS, DASHBOARD }

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AirisRoot(app: AirisApp, openRequest: MutableState<Long?>, askNotifications: () -> Unit) = AirisTheme {
    val state by app.session.state.collectAsState()
    val always by app.alwaysConnected.collectAsState()
    val push by app.pushState.collectAsState()
    val update by app.updates.state.collectAsState()
    var settingsOpen by rememberSaveable { mutableStateOf(false) }
    var usageOpen by rememberSaveable { mutableStateOf(false) }
    var tab by rememberSaveable { mutableStateOf(MainTab.CHAT) }
    // The docs sheet opened from a chat. It shares the docs navigation with the Docs tab.
    var docsSheet by rememberSaveable { mutableStateOf(false) }
    // The docs route stack, kept here so the Docs tab and the docs sheet show the same place.
    val docsStack: SnapshotStateList<String> = rememberSaveable(
        saver = listSaver(save = { it.toList() }, restore = { it.toMutableStateList() }),
    ) { mutableStateListOf("f:") }
    val foreground by app.foreground.collectAsState()
    // Survives process death so that the open conversation is restored.
    var openId by rememberSaveable { mutableStateOf<Long?>(null) }
    var restored by remember { mutableStateOf(false) }
    // Per conversation: the unsent text, the files picked for the next message, and the transcript scroll.
    val drafts = remember { mutableStateMapOf<Long, String>() }
    val quotes = remember { mutableStateMapOf<Long, List<ChatQuote>>() }
    val picked = remember { mutableStateMapOf<Long, List<OutgoingFile>>() }
    val scrolls = remember { mutableMapOf<Long, LazyListState>() }
    // Side chats (memory only) per conversation, and the conversation whose side sheet is open.
    val sides = remember { mutableStateMapOf<Long, ConvSide>() }
    var sideFor by rememberSaveable { mutableStateOf<Long?>(null) }
    var tabSeq by rememberSaveable { mutableStateOf(0) }
    val snackbar = remember { SnackbarHostState() }
    val context = LocalContext.current

    fun nextTab(): Int {
        tabSeq += 1
        return tabSeq
    }

    /** Asks a side question in the conversation's active tab, opening a tab when there is none. */
    fun askSide(convId: Long, question: String) {
        var side = sides[convId] ?: ConvSide()
        if (side.activeTab() == null) side = side.newTab(nextTab())
        val tabNow = side.activeTab() ?: return
        val index = tabNow.turns.size
        sides[convId] = side.ask(tabNow.id, question)
        app.session.askSide(convId, question, tabNow.exchanges()) { answer, error ->
            sides[convId] = (sides[convId] ?: ConvSide()).settle(tabNow.id, index, answer, error)
        }
    }

    /** "/btw" and "/fork" typed in the composer. Neither is sent as a message. */
    fun runSlash(convId: Long, slash: SlashCommand, typed: String) {
        if (slash.name == "btw") {
            sideFor = convId
            if (slash.arg.isEmpty()) {
                // "/btw" alone opens an empty side chat, as on the desktop.
                sides[convId] = (sides[convId] ?: ConvSide()).newTab(nextTab())
            } else {
                askSide(convId, slash.arg)
            }
        } else {
            app.session.fork(convId, slash.arg.ifEmpty { null }) { ok ->
                // A failed fork gives the typed text back, as the desktop does.
                if (!ok && drafts[convId].isNullOrEmpty()) drafts[convId] = typed
            }
        }
    }

    LaunchedEffect(openRequest.value) {
        openRequest.value?.let {
            // A notification brings the chat to the front, even when Docs, Usage or Settings is open.
            settingsOpen = false
            usageOpen = false
            docsSheet = false
            tab = MainTab.CHAT
            app.session.open(it)
            openRequest.value = null
        }
    }
    LaunchedEffect(state.chat?.id) {
        // The docs sheet belongs to a chat; it closes with it.
        if (state.chat == null) docsSheet = false
        if (!restored) {
            restored = true
            val saved = openId
            if (state.chat == null && saved != null && openRequest.value == null) {
                app.session.open(saved)
                return@LaunchedEffect
            }
        }
        openId = state.chat?.id
        state.chat?.id?.let { Notifications.cancel(context, it) }
    }
    // Usage is read only when the screen opens and when the app returns to the foreground. It is not polled.
    LaunchedEffect(usageOpen, foreground) {
        if (usageOpen && foreground) app.session.loadUsage(false)
    }
    // Docs are received when the docs are shown (tab or sheet) and when the app returns to the foreground.
    val docsShown = tab == MainTab.DOCS || docsSheet
    LaunchedEffect(docsShown, foreground) {
        if (docsShown && foreground) app.docs.refresh()
    }
    // The chat header shows the three bars; they are read when a conversation opens, like the usage screen.
    LaunchedEffect(state.chat?.id, foreground) {
        if (state.chat != null && foreground) app.session.loadUsage(false)
    }
    LaunchedEffect(state.notice) {
        state.notice?.let {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(it)
            app.session.noticeShown()
        }
    }

    val settingsScreen: @Composable () -> Unit = {
        SettingsScreen(
            address = app.settings.address,
            link = state.link,
            always = always,
            canGoBack = settingsOpen,
            pushState = push,
            appVersion = "${app.updates.installedName} (${app.updates.installedCode})",
            updateNotice = update.notice,
            checking = update.checking,
            onCheckUpdate = app.updates::checkNow,
            onBack = { settingsOpen = false },
            onAlways = {
                if (it) askNotifications()
                app.setAlwaysConnected(it)
            },
            onSave = { address ->
                app.settings.saveServer(address)
                app.applySettings()
                askNotifications()
                settingsOpen = false
            },
        )
    }

    Surface(Modifier.fillMaxSize(), color = Bg) {
        Box(Modifier.fillMaxSize().navigationBarsPadding().imePadding()) {
            val chat = state.chat
            androidx.compose.runtime.CompositionLocalProvider(LocalAddQuote provides chat?.let { current ->
                { quote: ChatQuote ->
                    quotes[current.id] = quotes[current.id].orEmpty() + quote
                    docsSheet = false
                    tab = MainTab.CHAT
                }
            }) {
            if (state.link == Link.NOT_CONFIGURED) {
                settingsScreen()
            } else {
                // Both tabs stay composed, so each keeps its state; the one not shown takes no space.
                MainLayer(visible = tab == MainTab.CHAT) {
                    BackHandler(
                        enabled = chat != null && tab == MainTab.CHAT && !settingsOpen && !usageOpen && !docsSheet && sideFor == null,
                    ) { app.session.close() }
                    if (chat != null) {
                        ChatScreen(
                            chat = chat,
                            link = state.link,
                            draft = drafts[chat.id].orEmpty(),
                            onDraft = { drafts[chat.id] = it },
                            quotes = quotes[chat.id].orEmpty(),
                            onQuotes = { quotes[chat.id] = it },
                            files = picked[chat.id].orEmpty(),
                            onFiles = { picked[chat.id] = it },
                            lists = scrolls,
                            loadDelegateJobs = app.session::delegateJobs,
                            onBack = app.session::close,
                            onSend = { text, files, result ->
                                val pendingQuotes = quotes[chat.id].orEmpty()
                                val slash = parseSlash(text)?.takeIf { files.isEmpty() && pendingQuotes.isEmpty() }
                                if (pendingQuotes.isEmpty() && files.isEmpty() && text == "/compact" && chat.info?.let { kr.airis.core.canCompact(it.engine) } == true && !chat.running) {
                                    drafts[chat.id] = ""
                                    app.session.compact(chat.id)
                                    result(true)
                                } else if (slash != null) {
                                    drafts[chat.id] = ""
                                    result(true)
                                    runSlash(chat.id, slash, text)
                                } else {
                                    askNotifications()
                                    drafts[chat.id] = ""
                                    val message = (pendingQuotes.map { it.message() } + listOf(text).filter { it.isNotBlank() }).joinToString("\n\n")
                                    app.session.send(chat.id, message, files) { ok ->
                                        if (!ok && drafts[chat.id].isNullOrEmpty()) drafts[chat.id] = text
                                        result(ok)
                                    }
                                }
                            },
                            loadWork = { app.session.workDetail(chat.id, it) },
                            onQueueAction = { id, send -> app.session.queueAction(chat.id, id, send) },
                            onStop = { app.session.interrupt(chat.id) },
                            onSwitch = { engine, model, effort -> app.session.switchEngine(chat.id, engine, model, effort) },
                            models = state.models,
                            onPick = app.session::loadModels,
                            usage = state.usage,
                            onUsage = { usageOpen = true },
                            onDocs = { docsSheet = true },
                            onRename = { app.session.rename(chat.id, it) },
                            onArchive = { app.session.setArchived(chat.id, it) },
                            onCompact = { app.session.compact(chat.id) },
                            onDelete = { app.session.delete(chat.id) },
                            onFork = { app.session.fork(chat.id, null) {} },
                            load = { app.session.attachmentBytes(it) },
                        )
                        if (sideFor == chat.id) {
                            val side = sides[chat.id] ?: ConvSide()
                            SideChatSheet(
                                side = side,
                                onSelect = { sides[chat.id] = side.select(it) },
                                onNewTab = { sides[chat.id] = side.newTab(nextTab()) },
                                onCloseTab = { sides[chat.id] = side.closeTab(it) },
                                onAsk = { askSide(chat.id, it) },
                                onDismiss = { sideFor = null },
                            )
                        }
                    } else {
                        SessionListScreen(
                            state = state,
                            onOpen = app.session::open,
                            onCreate = { engine, model, effort -> app.session.create(engine, model, effort) },
                            onDelete = { app.session.delete(it) },
                            onSettings = { settingsOpen = true },
                            onRetry = app.session::reconnect,
                            onPick = app.session::loadModels,
                            onUsage = { usageOpen = true },
                            onRename = { id, title -> app.session.rename(id, title) },
                            onArchive = { id, archived -> app.session.setArchived(id, archived) },
                            onDocs = { tab = MainTab.DOCS },
                            onTab = { tab = it },
                            onFork = { id -> app.session.fork(id, null) {} },
                        )
                    }
                }
                if (tab == MainTab.DASHBOARD) {
                    DashboardScreen(foreground, app.session::dashboards) { tab = it }
                }
                if (tab == MainTab.AGENTS) {
                    AgentsTab(state.conversations, { tab = it }) { id ->
                        app.session.open(id)
                        tab = MainTab.CHAT
                    }
                }
                MainLayer(visible = tab == MainTab.DOCS) {
                    DocsScreen(
                        docs = app.docs,
                        stack = docsStack,
                        active = tab == MainTab.DOCS && !settingsOpen && !usageOpen,
                        onClose = { tab = MainTab.CHAT },
                        onTab = { tab = it },
                    )
                }
            }
            // Over the tabs: Settings and Usage, each with its own back.
            if (settingsOpen && state.link != Link.NOT_CONFIGURED) {
                BackHandler { settingsOpen = false }
                Box(Modifier.fillMaxSize().background(Bg)) { settingsScreen() }
            }
            if (usageOpen) {
                BackHandler { usageOpen = false }
                Box(Modifier.fillMaxSize().background(Bg)) {
                    UsageScreen(
                        state = state.usage,
                        onBack = { usageOpen = false },
                        onRefresh = { app.session.loadUsage(true) },
                    )
                }
            }
            if (docsSheet && chat != null) {
                LargeSheet(onDismiss = { docsSheet = false }) {
                    DocsScreen(
                        docs = app.docs,
                        stack = docsStack,
                        active = true,
                        onClose = { docsSheet = false },
                        onTab = null,
                    )
                }
            }
            // Over every screen, including settings, once a newer build is downloaded.
            app.updates.pending(update)?.let { ready ->
                UpdateBand(ready.version) { app.updates.install(ready) }
            }
            SnackbarHost(snackbar, Modifier.align(Alignment.BottomCenter).padding(bottom = 96.dp)) {
                Snackbar(it, containerColor = Surface2, contentColor = Ink)
            }
            // Shown over every screen while the server speaks another API; hidden only while settings are open.
            (state.api as? ApiStatus.Blocked)?.takeIf { !settingsOpen }?.let {
                ApiBlockedDialog(
                    verdict = it.verdict,
                    onRecheck = app.session::reconnect,
                    onSettings = { settingsOpen = true },
                )
            }
        }
    }
    }
}

/**
 * One top-level tab's content. A hidden tab keeps its composition (so its state and scroll survive),
 * but takes no space and gets no touches.
 */
@Composable
private fun MainLayer(visible: Boolean, content: @Composable () -> Unit) {
    Box(if (visible) Modifier.fillMaxSize() else Modifier.size(0.dp), content = { content() })
}

/** A sheet that covers most of the screen, for the docs browser opened from a chat. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun LargeSheet(onDismiss: () -> Unit, content: @Composable () -> Unit) {
    val screenHeight = LocalConfiguration.current.screenHeightDp
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Bg,
    ) {
        Box(Modifier.fillMaxWidth().height((screenHeight * 0.92f).dp)) { content() }
    }
}
