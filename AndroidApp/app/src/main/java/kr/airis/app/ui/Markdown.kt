package kr.airis.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kr.airis.core.Block
import kr.airis.core.naturalColumnWidth
import kr.airis.core.parseInline
import kr.airis.core.tableColumnWidths
import kotlin.math.roundToInt
import kr.airis.core.parseMarkdown

fun inline(text: String): AnnotatedString = buildAnnotatedString {
    parseInline(text).forEach { span ->
        val style = SpanStyle(
            fontWeight = if (span.bold) FontWeight.Bold else null,
            color = if (span.bold) Emphasis else Color.Unspecified,
            fontStyle = if (span.italic) FontStyle.Italic else null,
            fontFamily = if (span.code) FontFamily.Monospace else null,
            background = if (span.code) Surface2 else Color.Unspecified,
            textDecoration = if (span.strike) TextDecoration.LineThrough else null,
        )
        val link = span.link
        if (link == null) {
            withStyle(style) { append(span.text) }
        } else {
            val linkStyle = SpanStyle(color = Color(0xFF8AB4FF), textDecoration = TextDecoration.Underline)
            withLink(LinkAnnotation.Url(link, TextLinkStyles(linkStyle))) { withStyle(style) { append(span.text) } }
        }
    }
}

@Composable
fun Markdown(source: String) {
    val blocks = remember(source) { parseMarkdown(source) }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        blocks.forEach { block ->
            when (block) {
                is Block.Paragraph -> Text(inline(block.text), color = BodyInk)
                is Block.Heading -> Text(
                    inline(block.text),
                    color = Emphasis,
                    fontWeight = FontWeight.Bold,
                    style = when (block.level) {
                        1 -> MaterialTheme.typography.headlineSmall
                        2 -> MaterialTheme.typography.titleLarge
                        else -> MaterialTheme.typography.titleMedium
                    },
                )
                is Block.Item -> Row(Modifier.padding(start = (block.depth * 18).dp)) {
                    Text(block.marker, Modifier.width(if (block.marker == "•") 18.dp else 26.dp), color = Dim)
                    Text(inline(block.text), color = BodyInk)
                }
                is Block.Quote -> Row(Modifier.height(IntrinsicSize.Min)) {
                    Box(Modifier.width(3.dp).fillMaxHeight().background(Line))
                    Text(inline(block.text), Modifier.padding(start = 12.dp), color = Dim)
                }
                is Block.Code -> if (block.language.equals("mermaid", true)) Mermaid(block.code) else CodeBlock(block)
                is Block.Table -> Table(block)
                Block.Rule -> HorizontalDivider(color = Line)
            }
        }
    }
}

@Composable
private fun CodeBlock(block: Block.Code) {
    val context = LocalContext.current
    Column(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.small).background(Surface1)) {
        Row(Modifier.fillMaxWidth().padding(start = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(block.language.ifEmpty { "Code" }, Modifier.weight(1f), color = Dim, style = MaterialTheme.typography.labelMedium)
            IconButton({
                val clipboard = context.getSystemService(android.content.ClipboardManager::class.java)
                clipboard.setPrimaryClip(android.content.ClipData.newPlainText("code", block.code))
            }) { Icon(Icons.Copy, "Copy", tint = Dim) }
        }
        Text(
            block.code,
            Modifier.horizontalScroll(rememberScrollState()).padding(start = 14.dp, end = 14.dp, bottom = 12.dp),
            fontFamily = FontFamily.Monospace, fontSize = 13.sp, lineHeight = 19.sp, softWrap = false,
        )
    }
}

/**
 * A table with horizontal rules only: no outer grid, no header fill. It fills the text width, and a
 * wide table scrolls sideways. Each row is as tall as its tallest wrapped cell.
 */
@Composable
private fun Table(table: Block.Table) {
    val natural = remember(table) {
        table.header.indices.map { i -> naturalColumnWidth(table.rows.map { it[i] } + table.header[i]) }
    }
    BoxWithConstraints(Modifier.fillMaxWidth()) {
        val available = maxWidth.value.roundToInt()
        val widths = remember(natural, available) { tableColumnWidths(natural, available) }
        Box(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
            Column(Modifier.width(widths.sum().dp)) {
                (listOf(table.header) + table.rows).forEachIndexed { r, row ->
                    Row(Modifier.fillMaxWidth()) {
                        row.forEachIndexed { i, cell ->
                            Text(
                                inline(cell),
                                Modifier.width(widths[i].dp).padding(horizontal = 8.dp, vertical = 8.dp),
                                style = MaterialTheme.typography.bodyMedium,
                                color = if (r == 0) Emphasis else BodyInk,
                                fontWeight = if (r == 0) FontWeight.Bold else null,
                            )
                        }
                    }
                    HorizontalDivider(color = Line)
                }
            }
        }
    }
}
