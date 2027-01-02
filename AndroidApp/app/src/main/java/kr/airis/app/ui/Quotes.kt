package kr.airis.app.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.text.selection.rememberSelectionState
import androidx.compose.foundation.text.contextmenu.builder.item
import androidx.compose.foundation.text.contextmenu.modifier.appendTextContextMenuComponents
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

data class ChatQuote(val text: String, val source: String = "", val comment: String = "") {
    fun message(): String {
        val body = if (source.isEmpty()) text else "$text\n\n— $source"
        return body.trim().lines().joinToString("\n") { if (it.isEmpty()) ">" else "> $it" } +
            if (comment.isBlank()) "" else "\n\n${comment.trim()}"
    }
}

val LocalAddQuote = compositionLocalOf<((ChatQuote) -> Unit)?> { null }

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun QuoteSelection(source: String = "", content: @Composable () -> Unit) {
    val add = LocalAddQuote.current
    val selection = rememberSelectionState()
    SelectionContainer(selection, Modifier.appendTextContextMenuComponents {
        if (add != null && selection.selectedTexts.isNotEmpty()) {
            item("airis-quote", "Add to chat") {
                val text = selection.selectedTexts.joinToString("\n") { it.text }.trim()
                if (text.isNotEmpty()) add(ChatQuote(text, source))
                selection.clear()
                close()
            }
        }
    }, content)
}

@Composable
fun QuoteChips(quotes: List<ChatQuote>, onQuotes: (List<ChatQuote>) -> Unit) {
    quotes.forEachIndexed { index, quote ->
        Column(Modifier.fillMaxWidth()) {
            Row {
                Text(quote.text, Modifier.weight(1f).padding(6.dp), maxLines = 2)
                TextButton({ onQuotes(quotes.filterIndexed { i, _ -> i != index }) }) { Text("Remove") }
            }
            OutlinedTextField(quote.comment, { value ->
                onQuotes(quotes.mapIndexed { i, q -> if (i == index) q.copy(comment = value) else q })
            }, Modifier.fillMaxWidth(), placeholder = { Text("Optional comment") }, maxLines = 2)
        }
    }
}
