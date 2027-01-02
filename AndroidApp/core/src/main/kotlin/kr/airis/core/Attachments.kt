package kr.airis.core

import java.net.URLEncoder
import java.util.UUID

/** How many files one message may carry. */
const val MAX_ATTACHMENTS = 10
/** Size of one file (20 MB). */
const val MAX_ATTACHMENT_BYTES = 20L * 1024 * 1024

/** Why these files cannot be attached, in a sentence for the user. Null when they can. */
fun attachmentProblem(count: Int, sizes: List<Long>): String? = when {
    count > MAX_ATTACHMENTS -> "You can attach up to ${MAX_ATTACHMENTS} files at once."
    sizes.any { it > MAX_ATTACHMENT_BYTES } -> "Each file can be up to 20 MB."
    else -> null
}

/** Percent-encodes a file name for the `name` query value. Only unreserved characters stay as they are. */
fun attachmentQueryName(name: String): String =
    URLEncoder.encode(name, Charsets.UTF_8.name()).replace("+", "%20")

/** Answer of `POST /v1/attachments`. */
@kotlinx.serialization.Serializable
data class UploadedAttachment(val id: String, val name: String = "", val size: Long = 0)

/** A file the user picked, not yet uploaded. [key] names its local copy and is not sent. */
class OutgoingFile(val name: String, val bytes: ByteArray, val key: String = UUID.randomUUID().toString()) {
    val size get() = bytes.size.toLong()
}

/**
 * Name for a file pasted without a display name (clipboard and keyboard content). [extension] is the
 * MIME type's extension without the dot, or null when unknown.
 */
fun pastedFileName(extension: String?, stamp: Long): String {
    val ext = extension?.trim()?.trimStart('.')?.lowercase()?.takeIf { it.isNotEmpty() } ?: "bin"
    return "pasted-$stamp.$ext"
}

/** How a file is shown: images and PDFs get a picture, other files a card. */
enum class AttachmentKind { IMAGE, PDF, OTHER }

fun attachmentKind(name: String): AttachmentKind = when (extension(name).lowercase()) {
    "png", "jpg", "jpeg", "heic", "heif", "gif", "webp" -> AttachmentKind.IMAGE
    "pdf" -> AttachmentKind.PDF
    else -> AttachmentKind.OTHER
}

/** Upper-case extension for the file icon, or "file" when there is none. */
fun attachmentExtension(name: String): String = extension(name).uppercase().ifEmpty { "File" }

private fun extension(name: String): String {
    val dot = name.lastIndexOf('.')
    return if (dot <= 0 || dot == name.length - 1) "" else name.substring(dot + 1)
}

/** Bytes as a short human-readable size, e.g. "587 bytes", "1.5MB". */
fun sizeText(bytes: Long): String = when {
    bytes < 1024 -> "${bytes} bytes"
    bytes < 1024 * 1024 -> String.format(java.util.Locale.US, "%.1fKB", bytes / 1024.0)
    else -> String.format(java.util.Locale.US, "%.1fMB", bytes / (1024.0 * 1024.0))
}
