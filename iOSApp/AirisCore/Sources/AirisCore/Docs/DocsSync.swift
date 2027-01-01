import CryptoKit
import Foundation

/// One list line that the docs screen receives from the server \`/v1/docs\`.
public struct DocEntry: Codable, Equatable, Sendable {
    public var path: String
    public var hash: String
    public var size: Int
    public var modified: Int

    public init(path: String, hash: String, size: Int, modified: Int) {
        self.path = path
        self.hash = hash
        self.size = size
        self.modified = modified
    }
}

/// Response of \`GET /v1/docs\`.
public struct DocsManifest: Codable, Equatable, Sendable {
    public var revision: String
    public var files: [DocEntry]

    public init(revision: String, files: [DocEntry]) {
        self.revision = revision
        self.files = files
    }
}

/// Does not trust the path sent by the server. Accepts only relative paths inside the vault.
public enum DocPath {
    public static let imageExtensions: Set<String> = ["png", "jpg", "jpeg", "gif", "webp"]

    public static func isSafe(_ path: String) -> Bool {
        if path.isEmpty || path.hasPrefix("/") || path.contains("\\") || path.contains("\0") { return false }
        for part in path.split(separator: "/", omittingEmptySubsequences: false) {
            if part.isEmpty || part == "." || part == ".." || part.hasPrefix(".") { return false }
        }
        return true
    }

    public static func name(_ path: String) -> String {
        String(path.split(separator: "/").last ?? "")
    }

    /// Note name: the file name without its extension.
    public static func noteName(_ path: String) -> String {
        let file = name(path)
        return file.hasSuffix(".md") ? String(file.dropLast(3)) : file
    }

    public static func isNote(_ path: String) -> Bool { path.hasSuffix(".md") }

    /// Folder names in the path (excluding the file name).
    public static func folders(_ path: String) -> [String] {
        path.split(separator: "/").dropLast().map(String.init)
    }
}

/// Difference between the local and server lists. Files with the same hash are not downloaded again.
public struct DocsDiff: Equatable, Sendable {
    public var fetch: [DocEntry]
    public var remove: [String]

    public static func compute(local: [DocEntry], remote: [DocEntry]) -> DocsDiff {
        let localByPath = Dictionary(local.map { ($0.path, $0) }, uniquingKeysWith: { _, b in b })
        let remotePaths = Set(remote.map(\.path))
        let fetch = remote.filter { entry in
            guard DocPath.isSafe(entry.path) else { return false }
            return localByPath[entry.path]?.hash != entry.hash
        }
        let remove = local.map(\.path).filter { !remotePaths.contains($0) }.sorted()
        return DocsDiff(fetch: fetch, remove: remove)
    }
}

public enum DocsError: Error, Equatable, Sendable {
    case unsafePath(String)
    case hashMismatch(String)
    case notSupported
    case notFound
}

/// Server call. RelayClient handles the details.
public protocol DocsAPI: Sendable {
    func docsManifest() async throws -> DocsManifest
    func docsFile(_ path: String) async throws -> Data
}

public func sha256Hex(_ data: Data) -> String {
    SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
}

/// Saved copy: \`<root>/files/<vault path>\` and \`<root>/manifest.json\`.
/// Files are written to a temp file and then renamed. The manifest is written last, after all files are downloaded.
public final class DocsStore: @unchecked Sendable {
    public struct Saved: Codable, Equatable, Sendable {
        public var manifest: DocsManifest
        public var fetchedAt: Date
    }

    public let root: URL
    private let fm = FileManager.default

    public init(root: URL) {
        self.root = root
    }

    var filesRoot: URL { root.appendingPathComponent("files", isDirectory: true) }
    var manifestURL: URL { root.appendingPathComponent("manifest.json") }

    public func saved() -> Saved? {
        guard let data = try? Data(contentsOf: manifestURL) else { return nil }
        return try? JSONDecoder().decode(Saved.self, from: data)
    }

    /// Location of a saved file. Returned only when the path is safe and the file exists.
    public func fileURL(_ path: String) -> URL? {
        guard DocPath.isSafe(path) else { return nil }
        let url = filesRoot.appendingPathComponent(path)
        return fm.fileExists(atPath: url.path) ? url : nil
    }

    public func read(_ path: String) -> Data? {
        fileURL(path).flatMap { try? Data(contentsOf: $0) }
    }

    /// Syncs with the server. On failure it throws; files already downloaded are kept and the manifest keeps its previous version.
    @discardableResult
    public func sync(_ api: DocsAPI, now: Date = Date()) async throws -> DocsDiff {
        let remote = try await api.docsManifest()
        guard remote.files.allSatisfy({ DocPath.isSafe($0.path) }) else {
            throw DocsError.unsafePath("list")
        }
        let local = saved()?.manifest.files ?? []
        let diff = DocsDiff.compute(local: local, remote: remote.files)
        try fm.createDirectory(at: filesRoot, withIntermediateDirectories: true)

        for entry in diff.fetch {
            let data = try await api.docsFile(entry.path)
            guard sha256Hex(data) == entry.hash else { throw DocsError.hashMismatch(entry.path) }
            try write(data, to: entry.path)
        }
        for path in diff.remove {
            if let url = fileURL(path) { try? fm.removeItem(at: url) }
        }
        let saved = Saved(manifest: remote, fetchedAt: now)
        let data = try JSONEncoder().encode(saved)
        let tmp = root.appendingPathComponent("manifest.tmp")
        try data.write(to: tmp, options: .atomic)
        if fm.fileExists(atPath: manifestURL.path) {
            _ = try fm.replaceItemAt(manifestURL, withItemAt: tmp)
        } else {
            try fm.moveItem(at: tmp, to: manifestURL)
        }
        return diff
    }

    private func write(_ data: Data, to path: String) throws {
        let url = filesRoot.appendingPathComponent(path)
        try fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        let tmp = url.deletingLastPathComponent().appendingPathComponent(".tmp-\(UUID().uuidString)")
        try data.write(to: tmp)
        if fm.fileExists(atPath: url.path) {
            _ = try fm.replaceItemAt(url, withItemAt: tmp)
        } else {
            try fm.moveItem(at: tmp, to: url)
        }
    }
}
