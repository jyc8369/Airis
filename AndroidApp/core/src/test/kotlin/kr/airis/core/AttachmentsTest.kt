package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class AttachmentsTest {
    @Test fun countAndSizeLimits() {
        assertNull(attachmentProblem(10, listOf(1, 2)))
        assertEquals("You can attach up to 10 files at once.", attachmentProblem(11, emptyList()))
        assertNull(attachmentProblem(1, listOf(MAX_ATTACHMENT_BYTES)))
        assertEquals("Each file can be up to 20 MB.", attachmentProblem(1, listOf(MAX_ATTACHMENT_BYTES + 1)))
    }

    @Test fun kindsAndExtensions() {
        assertEquals(AttachmentKind.IMAGE, attachmentKind("캡처.PNG"))
        assertEquals(AttachmentKind.PDF, attachmentKind("회의록.pdf"))
        assertEquals(AttachmentKind.OTHER, attachmentKind("data.csv"))
        assertEquals("PDF", attachmentExtension("회의록.pdf"))
        assertEquals("File", attachmentExtension("README"))
        assertEquals("File", attachmentExtension(".hidden"))
    }

    @Test fun pastedNameUsesTheMimeExtension() {
        assertEquals("pasted-42.png", pastedFileName("png", 42))
        assertEquals("pasted-42.jpg", pastedFileName(".JPG", 42))
        assertEquals("pasted-42.bin", pastedFileName(null, 42))
        assertEquals("pasted-42.bin", pastedFileName("  ", 42))
    }

    @Test fun sizesAreShortEnglish() {
        assertEquals("587 bytes", sizeText(587))
        assertEquals("1.5KB", sizeText(1536))
        assertEquals("2.0MB", sizeText(2 * 1024 * 1024))
    }

    @Test fun queryNameIsPercentEncoded() {
        assertEquals("a%20b%2Fc.txt", attachmentQueryName("a b/c.txt"))
        assertEquals("%ED%9A%8C%EC%9D%98%EB%A1%9D.pdf", attachmentQueryName("회의록.pdf"))
    }

    @Test fun outgoingFileKnowsItsSize() {
        assertEquals(3L, OutgoingFile("a.txt", byteArrayOf(1, 2, 3)).size)
    }
}
