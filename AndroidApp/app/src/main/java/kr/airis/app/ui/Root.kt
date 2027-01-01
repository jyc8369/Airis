package kr.airis.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import kr.airis.app.AirisApp
import kr.airis.app.Notifications
import kr.airis.core.ApiStatus
import kr.airis.core.Link

@Composable
fun AirisRoot(app: AirisApp, openRequest: MutableState<Long?>, askNotifications: () -> Unit) = AirisTheme {
    val state by app.session.state.collectAsState()
    val always by app.alwaysConnected.collectAsState()
    val push by app.pushState.collectAsState()
    val update by app.updates.state.collectAsState()
    var settingsOpen by rememberSaveable { mutableStateOf(false) }
    var usageOpen by rememberSaveable { mutableStateOf(false) }
    var docsOpen by rememberSaveable { mutableStateOf(false) }
    val foreground by app.foreground.collectAsState()
    // Survives process death so that the open conversation is restored.
    var openId by rememberSaveable { mutableStateOf<Long?>(null) }
    var restored by remember { mutableStateOf(false) }
    val drafts = remember { mutableStateMapOf<Long, String>() }
    val snackbar = remember { SnackbarHostState() }
    val context = LocalContext.current

    LaunchedEffect(openRequest.value) {
        openRequest.value?.let {
            settingsOpen = false
            app.session.open(it)
            openRequest.value = null
        }
    }
    LaunchedEffect(state.chat?.id) {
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
    // Docs are received when the screen opens and when the app returns to the foreground (only on the docs screen).
    LaunchedEffect(docsOpen, foreground) {
        if (docsOpen && foreground) app.docs.refresh()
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

    Surface(Modifier.fillMaxSize(), color = Bg) {
        Box(Modifier.fillMaxSize().navigationBarsPadding().imePadding()) {
            val chat = state.chat
            when {
                settingsOpen || state.link == Link.NOT_CONFIGURED -> {
                    BackHandler(settingsOpen) { settingsOpen = false }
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
                usageOpen -> {
                    BackHandler { usageOpen = false }
                    UsageScreen(
                        state = state.usage,
                        onBack = { usageOpen = false },
                        onRefresh = { app.session.loadUsage(true) },
                    )
                }
                docsOpen -> DocsScreen(docs = app.docs, onClose = { docsOpen = false })
                chat != null -> {
                    BackHandler { app.session.close() }
                    ChatScreen(
                        chat = chat,
                        link = state.link,
                        draft = drafts[chat.id].orEmpty(),
                        onDraft = { drafts[chat.id] = it },
                        onBack = app.session::close,
                        onSend = { text, files, result ->
                            askNotifications()
                            drafts[chat.id] = ""
                            app.session.send(chat.id, text, files) { ok ->
                                if (!ok && drafts[chat.id].isNullOrEmpty()) drafts[chat.id] = text
                                result(ok)
                            }
                        },
                        onStop = { app.session.interrupt(chat.id) },
                        onSwitch = { engine, model, effort -> app.session.switchEngine(chat.id, engine, model, effort) },
                        models = state.models,
                        onPick = app.session::loadModels,
                        usage = state.usage,
                        onUsage = { usageOpen = true },
                        onRename = { app.session.rename(chat.id, it) },
                        onArchive = { app.session.setArchived(chat.id, it) },
                        onCompact = { app.session.compact(chat.id) },
                        onDelete = { app.session.delete(chat.id) },
                        load = { app.session.attachmentBytes(it) },
                    )
                }
                else -> SessionListScreen(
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
                    onDocs = { docsOpen = true },
                )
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
