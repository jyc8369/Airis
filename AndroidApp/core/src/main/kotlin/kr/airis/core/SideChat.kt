package kr.airis.core

/** A slash command typed in the composer. [arg] is the text after the name, trimmed. */
data class SlashCommand(val name: String, val arg: String)

val SLASH_COMMANDS = listOf("btw", "fork")

private val slashLine = Regex("""^/([a-z]+)(?:\s([\s\S]*))?$""")

/** "/name" or "/name text" for a known command. Anything else is an ordinary message (null). */
fun parseSlash(text: String): SlashCommand? {
    val m = slashLine.find(text) ?: return null
    val name = m.groupValues[1]
    if (name !in SLASH_COMMANDS) return null
    return SlashCommand(name, m.groupValues[2].trim())
}

/** One question of a side chat and its answer. [pending] until the answer or error arrives. */
data class SideTurn(val question: String, val answer: String? = null, val error: String? = null, val pending: Boolean = true)

/** A side chat tab. Tabs are kept in memory only; their answers are never saved to the conversation. */
data class SideTab(val id: Int, val turns: List<SideTurn> = emptyList())

/** The side chats of one conversation: its tabs and the selected one. */
data class ConvSide(val tabs: List<SideTab> = emptyList(), val active: Int? = null) {
    fun activeTab(): SideTab? = tabs.find { it.id == active }

    /** Opens a new empty tab and selects it. */
    fun newTab(id: Int): ConvSide = copy(tabs = tabs + SideTab(id), active = id)

    fun select(id: Int): ConvSide = copy(active = id)

    /** After a tab closes, the next one is selected (or the previous one when it was last). */
    fun closeTab(id: Int): ConvSide {
        val i = tabs.indexOfFirst { it.id == id }
        if (i < 0) return this
        val rest = tabs.filterNot { it.id == id }
        val next = if (active == id) (rest.getOrNull(i) ?: rest.getOrNull(i - 1))?.id else active
        return copy(tabs = rest, active = next)
    }

    /** Adds an unanswered question to the tab. Its index in [SideTab.turns] is the number of turns before it. */
    fun ask(tabId: Int, question: String): ConvSide = mapTab(tabId) { it.copy(turns = it.turns + SideTurn(question)) }

    /** Records the answer (or the error) of the turn at [turnIndex]. */
    fun settle(tabId: Int, turnIndex: Int, answer: String?, error: String?): ConvSide = mapTab(tabId) { tab ->
        tab.copy(
            turns = tab.turns.mapIndexed { i, t ->
                when {
                    i != turnIndex -> t
                    error != null -> t.copy(pending = false, error = error)
                    else -> t.copy(pending = false, answer = answer)
                }
            },
        )
    }

    private fun mapTab(tabId: Int, f: (SideTab) -> SideTab): ConvSide =
        copy(tabs = tabs.map { if (it.id == tabId) f(it) else it })
}

/** Earlier finished answers of a tab, sent along with a follow-up question. */
fun SideTab.exchanges(): List<Exchange> = turns
    .filter { !it.pending && it.error == null && it.answer != null }
    .map { Exchange(it.question, it.answer!!) }

/** A finished question and answer, as `POST .../btw` takes them in `history`. */
data class Exchange(val question: String, val answer: String)

/** Tab name: the first question in one line, cut to 16 characters. */
fun sideTabTitle(tab: SideTab): String {
    val first = tab.turns.firstOrNull() ?: return "New side chat"
    val text = first.question.replace(Regex("\\s+"), " ").trim()
    return if (text.length > 16) text.take(16) + "…" else text
}
