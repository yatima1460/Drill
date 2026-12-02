import Foundation

struct SemanticDemo {
    let search: @MainActor (String) async throws -> [String]

    init(search: @escaping @MainActor (String) async throws -> [String]) {
        self.search = search
    }

    init?(port: String?) {
        guard let port, let number = UInt16(port), number > 0 else { return nil }
        let configuration = URLSessionConfiguration.ephemeral
        configuration.connectionProxyDictionary = [:]
        configuration.urlCache = nil
        configuration.timeoutIntervalForRequest = 15
        configuration.timeoutIntervalForResource = 30
        let session = URLSession(configuration: configuration, delegate: LoopbackSessionDelegate(),
                                 delegateQueue: nil)
        search = { query in
            var endpoint = URLComponents()
            endpoint.scheme = "http"
            endpoint.host = "127.0.0.1"
            endpoint.port = Int(number)
            endpoint.path = "/search"
            endpoint.queryItems = [URLQueryItem(name: "q", value: query)]
            // Some query-string parsers interpret a literal '+' as a space.
            endpoint.percentEncodedQuery = endpoint.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
            guard let url = endpoint.url else { throw URLError(.badURL) }
            let (data, response) = try await session.data(from: url)
            guard (response as? HTTPURLResponse)?.statusCode == 200 else {
                throw URLError(.badServerResponse)
            }
            return try JSONDecoder().decode([String].self, from: data)
        }
    }

    static func usesSemanticSearch(for query: String) -> Bool {
        let text = query.drop(while: \.isWhitespace)
        return !text.isEmpty && !text.utf8.contains(UInt8(ascii: "*"))
            && !["regex:", "glob:", "fuzzy:"].contains(where: { text.hasPrefix($0) })
    }

    static func rows(for paths: [String], in root: URL) async throws -> [SearchRow] {
        let folder = root.standardizedFileURL.resolvingSymlinksInPath()
        let prefix = folder.path.hasSuffix("/") ? folder.path : folder.path + "/"
        var seen = Set<Data>()
        var rows: [SearchRow] = []
        for path in paths {
            try Task.checkCancellation()
            let components = path.split(separator: "/", omittingEmptySubsequences: false)
            guard !path.utf8.contains(0),
                  components.allSatisfy({ !$0.isEmpty && $0 != "." && $0 != ".." }) else { continue }
            let url = folder.appendingPathComponent(path).resolvingSymlinksInPath()
            guard url.path.utf8.starts(with: prefix.utf8), let values = try? url.resourceValues(forKeys: [
                .isRegularFileKey, .fileSizeKey, .contentModificationDateKey,
            ]), values.isRegularFile == true,
                let bytes = url.withUnsafeFileSystemRepresentation({ pointer in
                    pointer.map { Data(bytes: $0, count: strlen($0)) }
                }), seen.insert(bytes).inserted else { continue }

            let modified = values.contentModificationDate?.timeIntervalSince1970
            let seconds = modified.map { $0.rounded(.down) }
            let nanos = modified.map { UInt32(($0 - $0.rounded(.down)) * 1_000_000_000) } ?? 0
            rows.append(SearchRow(url: url, path: bytes, name: url.lastPathComponent, rank: 2,
                                  isDirectory: false, size: values.fileSize.flatMap(UInt64.init(exactly:)),
                                  modifiedSeconds: seconds.flatMap(Int64.init(exactly:)), modifiedNanos: nanos))
        }
        return rows
    }
}

private final class LoopbackSessionDelegate: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}
