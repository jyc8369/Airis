import AirisCore
import Foundation

/// Local copies of attachments in the caches folder: picked files (before and after sending) and files
/// received from the server. Nothing here is needed to send; the system may clear the folder at any time.
enum AttachmentFiles {
    private static let root = FileManager.default
        .urls(for: .cachesDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("airis-attachments", isDirectory: true)

    /// Where a picked file lives. Only computes the path.
    static func pickedPath(key: String, name: String) -> URL {
        root.appendingPathComponent("picked", isDirectory: true)
            .appendingPathComponent(fileName(key), isDirectory: true)
            .appendingPathComponent(fileName(name))
    }

    /// Writes a picked file once, so the thumbnails and QuickLook can read it.
    static func storePicked(_ file: OutgoingFile) throws {
        let url = pickedPath(key: file.key, name: file.name)
        if FileManager.default.fileExists(atPath: url.path) { return }
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try file.data.write(to: url, options: .atomic)
    }

    /// Where a received file lives, keyed by the server's id.
    static func receivedPath(id: String, name: String) -> URL {
        root.appendingPathComponent("received", isDirectory: true)
            .appendingPathComponent(fileName(id), isDirectory: true)
            .appendingPathComponent(fileName(name))
    }

    /// One path component, never empty.
    private static func fileName(_ name: String) -> String {
        let cleaned = String(name.map { $0 == "/" || $0 == ":" ? "_" : $0 })
        return cleaned.isEmpty ? "file" : cleaned
    }
}
