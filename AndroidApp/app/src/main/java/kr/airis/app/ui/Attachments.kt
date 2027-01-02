package kr.airis.app.ui

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.core.content.FileProvider
import java.io.File
import kr.airis.core.Attachment
import kr.airis.core.AttachmentKind
import kr.airis.core.OutgoingFile
import kr.airis.core.attachmentExtension
import kr.airis.core.attachmentKind
import kr.airis.core.pastedFileName
import kr.airis.core.sizeText
import kotlinx.coroutines.launch

/** Reads a picked file into memory. Null when the provider gives no bytes. */
fun readPicked(context: Context, uri: Uri): OutgoingFile? {
    val resolver = context.contentResolver
    // Clipboard and keyboard content often has no display name, so one is made from its MIME type.
    val name = resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
        if (c.moveToFirst()) c.getString(0) else null
    }?.takeIf { it.isNotBlank() } ?: uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
        ?: pastedFileName(resolver.getType(uri)?.let(MimeTypeMap.getSingleton()::getExtensionFromMimeType), System.currentTimeMillis())
    val bytes = resolver.openInputStream(uri)?.use { it.readBytes() } ?: return null
    return OutgoingFile(name, bytes)
}

private fun mimeOf(name: String): String =
    MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"

/** Decodes an image of [bytes], or null when it is not one. */
private fun decode(bytes: ByteArray) = runCatching { BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap() }.getOrNull()

/** Writes the file into the cache and hands it to another app. False when no app can show it. */
fun openFile(context: Context, name: String, id: String, bytes: ByteArray): Boolean {
    val dir = File(context.cacheDir, "attachments/$id").apply { mkdirs() }
    val file = File(dir, name.replace('/', '_').ifBlank { "file" })
    file.writeBytes(bytes)
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
    val intent = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mimeOf(name)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    return try {
        context.startActivity(intent)
        true
    } catch (_: ActivityNotFoundException) {
        false
    }
}

/** Chips for files picked but not sent yet. Each can be removed. */
@Composable
fun PendingChips(files: List<OutgoingFile>, onRemove: (OutgoingFile) -> Unit) {
    LazyRow(
        Modifier.fillMaxWidth().padding(bottom = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 6.dp, vertical = 6.dp),
    ) {
        items(files, key = { it.key }) { file ->
            Box(Modifier.size(72.dp)) {
                Box(
                    Modifier.fillMaxSize().clip(RoundedCornerShape(14.dp)).background(Surface2),
                    contentAlignment = Alignment.Center,
                ) {
                    if (attachmentKind(file.name) == AttachmentKind.IMAGE) {
                        val bitmap by produceState<androidx.compose.ui.graphics.ImageBitmap?>(null, file.key) {
                            value = decode(file.bytes)
                        }
                        bitmap?.let { Image(it, file.name, Modifier.fillMaxSize(), contentScale = ContentScale.Crop) }
                            ?: Text(attachmentExtension(file.name), color = Dim, style = MaterialTheme.typography.labelMedium)
                    } else {
                        Text(attachmentExtension(file.name), color = Dim, style = MaterialTheme.typography.labelMedium)
                    }
                }
                Box(
                    Modifier.align(Alignment.TopEnd).padding(2.dp).size(24.dp).clip(CircleShape).background(Color(0xCC000000))
                        .clickable(onClickLabel = "Remove attachment") { onRemove(file) }
                        .semantics { contentDescription = "Remove attachment ${file.name}" },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Close, null, tint = Ink, modifier = Modifier.size(14.dp))
                }
            }
        }
    }
}

/** A file inside a sent message: a picture for images, a card for everything else. */
@Composable
fun MessageAttachment(attachment: Attachment, load: suspend (String) -> ByteArray) {
    val context = LocalContext.current
    val id = attachment.id
    val kind = attachmentKind(attachment.name)
    var showing by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf<String?>(null) }
    val thumb by produceState<androidx.compose.ui.graphics.ImageBitmap?>(null, id, kind) {
        value = if (id != null && kind == AttachmentKind.IMAGE) {
            runCatching { decode(load(id)) }.getOrNull()
        } else null
    }
    val scope = rememberCoroutineScope()
    val onClick: (() -> Unit)? = id?.let { fileId ->
        {
            if (kind == AttachmentKind.IMAGE && thumb != null) {
                showing = true
            } else {
                scope.launch {
                    failed = runCatching {
                        val bytes = load(fileId)
                        if (openFile(context, attachment.name, fileId, bytes)) null else "No app can open this file."
                    }.getOrElse { "Couldn't open the file." }
                }
            }
        }
    }
    val image = thumb
    if (kind == AttachmentKind.IMAGE && image != null) {
        Image(
            image, attachment.name,
            Modifier.fillMaxWidth().heightIn(max = 260.dp).clip(RoundedCornerShape(14.dp))
                .clickable(enabled = onClick != null, onClick = { onClick?.invoke() }),
            contentScale = ContentScale.Fit,
        )
    } else {
        Row(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Surface2)
                .clickable(enabled = onClick != null, onClickLabel = "Open file", onClick = { onClick?.invoke() })
                .padding(10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier.size(52.dp).clip(RoundedCornerShape(10.dp)).background(Surface1),
                contentAlignment = Alignment.Center,
            ) {
                Text(attachmentExtension(attachment.name), color = Ink, style = MaterialTheme.typography.labelSmall)
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(attachment.name, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
                Text(sizeText(attachment.size), color = Dim, style = MaterialTheme.typography.bodySmall)
                failed?.let { Text(it, color = ErrorRed, style = MaterialTheme.typography.bodySmall) }
            }
        }
    }
    if (showing && image != null) {
        Dialog(onDismissRequest = { showing = false }) {
            Box(Modifier.fillMaxSize().background(Color.Black).clickable { showing = false }, contentAlignment = Alignment.Center) {
                Image(image, attachment.name, Modifier.fillMaxWidth(), contentScale = ContentScale.Fit)
            }
        }
    }
}
