package kr.airis.core

/** The subset of Markdown that assistant answers commonly use. */
sealed interface Block {
    data class Paragraph(val text: String) : Block
    data class Heading(val level: Int, val text: String) : Block
    data class Code(val language: String, val code: String) : Block
    data class Item(val marker: String, val depth: Int, val text: String) : Block
    data class Quote(val text: String) : Block
    data class Table(val header: List<String>, val rows: List<List<String>>) : Block
    data object Rule : Block
}

private val heading = Regex("""^ {0,3}(#{1,6})\s+(.*)$""")
private val item = Regex("""^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$""")
private val fence = Regex("""^ {0,3}(`{3,}|~{3,})\s*([^`]*)$""")
private val rule = Regex("""^ {0,3}([-*_])(\s*\1){2,}\s*$""")
private val separatorCell = Regex("""^:?-+:?$""")

fun parseMarkdown(source: String): List<Block> {
    val lines = source.replace("\r\n", "\n").split('\n')
    val out = mutableListOf<Block>()
    val paragraph = mutableListOf<String>()
    fun flush() {
        if (paragraph.isNotEmpty()) out += Block.Paragraph(paragraph.joinToString("\n"))
        paragraph.clear()
    }
    var i = 0
    while (i < lines.size) {
        val line = lines[i]
        val open = fence.find(line)
        if (open != null) {
            flush()
            val mark = open.groupValues[1]
            val indent = line.indexOfFirst { it != ' ' }
            val code = mutableListOf<String>()
            i++
            // An unclosed fence is normal while the answer is still streaming.
            while (i < lines.size && !(lines[i].trim().startsWith(mark) && lines[i].trim().all { it == mark[0] })) {
                code += lines[i].drop(minOf(indent, lines[i].indexOfFirst { it != ' ' }.coerceAtLeast(0)))
                i++
            }
            out += Block.Code(open.groupValues[2].trim(), code.joinToString("\n"))
            i++
            continue
        }
        if ('|' in line && i + 1 < lines.size && isSeparator(lines[i + 1])) {
            flush()
            val header = cells(line)
            val rows = mutableListOf<List<String>>()
            i += 2
            while (i < lines.size && '|' in lines[i] && lines[i].isNotBlank()) {
                val row = cells(lines[i])
                rows += List(header.size) { row.getOrElse(it) { "" } }
                i++
            }
            out += Block.Table(header, rows)
            continue
        }
        val h = heading.find(line)
        val li = item.find(line)
        when {
            line.isBlank() -> flush()
            h != null -> {
                flush()
                out += Block.Heading(h.groupValues[1].length, h.groupValues[2].trimEnd('#', ' '))
            }
            rule.matches(line) -> {
                flush()
                out += Block.Rule
            }
            li != null -> {
                flush()
                val marker = li.groupValues[2].let { if (it.length == 1 && it[0] in "-*+") "•" else it }
                out += Block.Item(marker, (li.groupValues[1].length / 2).coerceAtMost(4), li.groupValues[3])
            }
            line.trimStart().startsWith(">") -> {
                flush()
                val text = line.trimStart().removePrefix(">").removePrefix(" ")
                val last = out.lastOrNull()
                if (last is Block.Quote && i > 0 && lines[i - 1].trimStart().startsWith(">")) {
                    out[out.lastIndex] = Block.Quote(last.text + "\n" + text)
                } else {
                    out += Block.Quote(text)
                }
            }
            else -> paragraph += line
        }
        i++
    }
    flush()
    return out
}

private fun cells(line: String): List<String> {
    val t = line.trim().removePrefix("|").let { if (it.endsWith("|") && !it.endsWith("\\|")) it.dropLast(1) else it }
    return t.split(Regex("""(?<!\\)\|""")).map { it.trim().replace("\\|", "|") }
}

private fun isSeparator(line: String) =
    '-' in line && '|' in line && cells(line).all { separatorCell.matches(it) }

data class Span(
    val text: String,
    val bold: Boolean = false,
    val italic: Boolean = false,
    val code: Boolean = false,
    val strike: Boolean = false,
    val link: String? = null,
)

/**
 * CJK letters and punctuation. CommonMark's flanking rules need a space or punctuation next to a delimiter,
 * which Korean and Japanese text rarely has (`**고쳤습니다.**라고`), so a delimiter touching one of these counts as a boundary.
 */
private const val CJK = """\u1100-\u11FF\u3000-\u30FF\u3130-\u318F\u3400-\u4DBF\u4E00-\u9FFF\uA960-\uA97F\uAC00-\uD7FF\uF900-\uFAFF\uFF00-\uFFEF"""

private val inline = Regex(
    """`([^`\n]+)`""" +
        """|\*\*(\S(?:.*?\S)??)\*\*""" +
        // __bold__ is only emphasis when the text between the pair has CJK. Identifiers like __init__ stay as they are.
        """|(?:(?<!\w)|(?<=[$CJK]))__(?=(?:(?!__)[^\n])*?[$CJK])(\S(?:.*?\S)??)__(?:(?!\w)|(?=[$CJK]))""" +
        """|~~(\S(?:.*?\S)??)~~""" +
        """|\[([^\]\n]+)]\(([^)\s]+)\)""" +
        """|(?:(?<![*\w])|(?<=[$CJK]))\*([^*\s](?:[^*\n]*[^*\s])?)\*(?:(?![*\w])|(?=[$CJK]))""" +
        """|(https?://[^\s<>()\[\]`*]+[^\s<>()\[\]`*.,;:!?'"])""",
)

/** Underscore emphasis is only recognized for `__` around CJK text: it would mangle identifiers like `a_b_c` and `__init__`. */
fun parseInline(text: String, base: Span = Span("")): List<Span> {
    val out = mutableListOf<Span>()
    var at = 0
    for (m in inline.findAll(text)) {
        if (m.range.first > at) out += base.copy(text = text.substring(at, m.range.first))
        val (code, bold, underBold, strike, label, url, italic, bare) = m.destructured
        when {
            code.isNotEmpty() -> out += base.copy(text = code, code = true)
            bold.isNotEmpty() -> out += parseInline(bold, base.copy(bold = true))
            underBold.isNotEmpty() -> out += parseInline(underBold, base.copy(bold = true))
            strike.isNotEmpty() -> out += parseInline(strike, base.copy(strike = true))
            label.isNotEmpty() -> out += parseInline(label, base.copy(link = url.takeIf(::isWeb)))
            italic.isNotEmpty() -> out += parseInline(italic, base.copy(italic = true))
            else -> out += base.copy(text = bare, link = bare)
        }
        at = m.range.last + 1
    }
    if (at < text.length) out += base.copy(text = text.substring(at))
    return out
}

private fun isWeb(url: String) = url.startsWith("https://") || url.startsWith("http://")

/** Width wanted by a table column for its longest cell, in dp. Wide characters (Hangul and others) count double. */
fun naturalColumnWidth(cells: List<String>): Int {
    val longest = cells.maxOfOrNull { cell ->
        cell.fold(0) { sum, c -> sum + if (c.code >= 0x1100) 14 else 8 }
    } ?: 0
    return (longest + 26).coerceIn(56, 260)
}

/**
 * Column widths for a table that fills [available] dp when it fits: columns grow in proportion to their
 * natural widths. When the natural widths are already wider than [available], they are kept and the table scrolls.
 */
fun tableColumnWidths(natural: List<Int>, available: Int): List<Int> {
    val total = natural.sum()
    if (natural.isEmpty() || total <= 0 || total >= available) return natural
    val out = natural.map { it * available / total }.toMutableList()
    // Integer rounding leaves a few dp; the last column takes them so the row is exactly full.
    out[out.lastIndex] += available - out.sum()
    return out
}
