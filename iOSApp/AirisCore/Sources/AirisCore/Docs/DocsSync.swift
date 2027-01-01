import CryptoKit
import Foundation

/// 문서 화면이 서버 `/v1/docs`에서 받는 목록 한 줄.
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

/// `GET /v1/docs` 응답.
public struct DocsManifest: Codable, Equatable, Sendable {
    public var revision: String
    public var files: [DocEntry]

    public init(revision: String, files: [DocEntry]) {
        self.revision = revision
        self.files = files
    }
}

/// 서버가 준 경로를 믿지 않는다. 볼트 안의 상대경로만 받는다.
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

    /// 파일 이름에서 확장자를 뺀 노트 이름.
    public static func noteName(_ path: String) -> String {
        let file = name(path)
        return file.hasSuffix(".md") ? String(file.dropLast(3)) : file
    }

    public static func isNote(_ path: String) -> Bool { path.hasSuffix(".md") }

    /// 경로의 폴더 이름들(파일 이름 제외).
    public static func folders(_ path: String) -> [String] {
        path.split(separator: "/").dropLast().map(String.init)
    }
}

/// 로컬 목록과 서버 목록의 차이. hash가 같은 파일은 다시 받지 않는다.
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

/// 서버 호출. RelayClient가 맞춘다.
public protocol DocsAPI: Sendable {
    func docsManifest() async throws -> DocsManifest
    func docsFile(_ path: String) async throws -> Data
}

public func sha256Hex(_ data: Data) -> String {
    SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
}

/// 저장본: `<root>/files/<볼트 경로>` 와 `<root>/manifest.json`.
/// 파일은 임시 파일에 쓴 뒤 이름을 바꾼다. manifest는 모든 파일을 받은 뒤 마지막에 쓴다.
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

    /// 저장본 파일의 위치. 경로가 안전하고 실제로 있을 때만 준다.
    public func fileURL(_ path: String) -> URL? {
        guard DocPath.isSafe(path) else { return nil }
        let url = filesRoot.appendingPathComponent(path)
        return fm.fileExists(atPath: url.path) ? url : nil
    }

    public func read(_ path: String) -> Data? {
        fileURL(path).flatMap { try? Data(contentsOf: $0) }
    }

    /// 서버와 맞춘다. 실패하면 throw하고, 이미 받은 파일은 그대로 두며 manifest는 이전 것을 유지한다.
    @discardableResult
    public func sync(_ api: DocsAPI, now: Date = Date()) async throws -> DocsDiff {
        let remote = try await api.docsManifest()
        guard remote.files.allSatisfy({ DocPath.isSafe($0.path) }) else {
            throw DocsError.unsafePath("목록")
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
