import Foundation

extension RelayClient: DocsAPI {
    public func docsManifest() async throws -> DocsManifest {
        let r = try request("GET", "/v1/docs")
        do {
            return try JSONDecoder().decode(DocsManifest.self, from: try await call(r))
        } catch let error as APIError where error.status == 404 {
            throw DocsError.notSupported
        }
    }

    public func docsFile(_ path: String) async throws -> Data {
        var allowed = CharacterSet.urlQueryAllowed
        allowed.remove(charactersIn: "&+=?#")
        let encoded = path.addingPercentEncoding(withAllowedCharacters: allowed) ?? path
        let r = try request("GET", "/v1/docs/file?path=" + encoded)
        return try await call(r)
    }
}
