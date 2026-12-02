import Foundation

struct FolderPriorityDemo {
    let requestHints: @MainActor (String) async throws -> [String]

    init(requestHints: @escaping @MainActor (String) async throws -> [String]) {
        self.requestHints = requestHints
    }

    init?(port: String?) {
        guard let port, let number = UInt16(port), number > 0 else { return nil }
        let configuration = URLSessionConfiguration.ephemeral
        configuration.connectionProxyDictionary = [:]
        configuration.urlCache = nil
        configuration.timeoutIntervalForRequest = 1
        configuration.timeoutIntervalForResource = 1
        let session = URLSession(configuration: configuration, delegate: LoopbackSessionDelegate(),
                                 delegateQueue: nil)
        requestHints = { query in
            try await Self.fetchHints(query, port: Int(number), session: session)
        }
    }

    private static func fetchHints(_ query: String, port: Int, session: URLSession) async throws -> [String] {
        var endpoint = URLComponents()
        endpoint.scheme = "http"
        endpoint.host = "127.0.0.1"
        endpoint.port = port
        endpoint.path = "/search"
        endpoint.queryItems = [URLQueryItem(name: "q", value: query)]
        // Some query-string parsers interpret a literal '+' as a space.
        endpoint.percentEncodedQuery = endpoint.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        guard let url = endpoint.url else { throw URLError(.badURL) }
        let (bytes, response) = try await session.bytes(from: url)
        guard (response as? HTTPURLResponse)?.statusCode == 200 else {
            throw URLError(.badServerResponse)
        }
        var data = Data()
        for try await byte in bytes {
            guard data.count < 512 * 1024 else { throw URLError(.dataLengthExceedsMaximum) }
            data.append(byte)
        }
        return try JSONDecoder().decode([String].self, from: data)
    }

    static func acceptsQuery(for query: String) -> Bool {
        let text = query.drop(while: \.isWhitespace)
        return !text.isEmpty && !text.utf8.contains(UInt8(ascii: "*"))
            && !["regex:", "glob:", "fuzzy:"].contains(where: { text.hasPrefix($0) })
    }

    static func encodeHints(_ paths: [String]) -> Data {
        // Match the bridge's limits for NUL-terminated relative path bytes.
        var payload = Data()
        var seen = Set<Data>()
        for path in paths.prefix(64) {
            let utf8 = path.utf8
            let components = utf8.split(separator: UInt8(ascii: "/"), omittingEmptySubsequences: false)
            guard utf8.count <= 4096, !utf8.contains(0), (1...32).contains(components.count),
                  components.allSatisfy({ !$0.isEmpty && !$0.elementsEqual(".".utf8) && !$0.elementsEqual("..".utf8) })
            else { continue }
            let bytes = Data(utf8)
            guard seen.insert(bytes).inserted else { continue }
            guard payload.count + bytes.count + 1 <= 64 * 1024 else { break }
            payload.append(bytes)
            payload.append(0)
        }
        return payload
    }
}

private final class LoopbackSessionDelegate: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}
