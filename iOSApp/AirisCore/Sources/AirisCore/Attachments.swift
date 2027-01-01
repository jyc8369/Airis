import Foundation

/// Maximum number of files per message.
public let maxAttachments = 10
/// Maximum size of one file (20MB).
public let maxAttachmentBytes = 20 * 1024 * 1024

/// Why these files cannot be attached, in a sentence for the user. Nil when they can.
public func attachmentProblem(count: Int, bytes: [Int]) -> String? {
    if count > maxAttachments { return "You can attach up to \(maxAttachments)files at a time." }
    if bytes.contains(where: { $0 > maxAttachmentBytes }) { return "Each file can be up to 20 MB." }
    return nil
}

/// Percent-encodes a file name for the `name` query value. Only unreserved characters stay as they are.
public func attachmentQueryName(_ name: String) -> String {
    var allowed = CharacterSet.alphanumerics
    allowed.insert(charactersIn: "-._~")
    return name.addingPercentEncoding(withAllowedCharacters: allowed) ?? "file"
}

/// Answer of `POST /v1/attachments`.
public struct UploadedAttachment: Decodable, Equatable, Sendable {
    public var id: String
    public var name: String
    public var size: Int64
}

/// A file the user picked, not yet uploaded. `key` names its local copy; it is not sent.
public struct OutgoingFile: Equatable, Sendable {
    public var name: String
    public var data: Data
    public var key: String

    public init(name: String, data: Data, key: String = UUID().uuidString) {
        self.name = name
        self.data = data
        self.key = key
    }
}

/// How a file is shown: images and PDFs get a picture, other files a card.
public enum AttachmentKind: Equatable, Sendable {
    case image, pdf, other
}

public func attachmentKind(_ name: String) -> AttachmentKind {
    switch (name as NSString).pathExtension.lowercased() {
    case "png", "jpg", "jpeg", "heic", "heif", "gif", "webp": .image
    case "pdf": .pdf
    default: .other
    }
}

/// Upper-case extension for the file icon, or the Korean label for "file" when there is none.
public func attachmentExtension(_ name: String) -> String {
    let ext = (name as NSString).pathExtension
    return ext.isEmpty ? "File" : ext.uppercased()
}
