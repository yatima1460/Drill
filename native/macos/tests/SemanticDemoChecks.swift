import AppKit

@MainActor
func checkSemanticDemo() throws {
    let manager = FileManager.default
    let fixture = manager.temporaryDirectory.appendingPathComponent("drill-semantic-\(UUID())", isDirectory: true)
    let root = fixture.appendingPathComponent("documents", isDirectory: true)
    let invoices = root.appendingPathComponent("bills", isDirectory: true)
    let first = invoices.appendingPathComponent("Utility Statement Ü.txt")
    let second = root.appendingPathComponent("Account Summary.txt")
    let outside = fixture.appendingPathComponent("outside.txt")
    try manager.createDirectory(at: invoices, withIntermediateDirectories: true)
    defer { try? manager.removeItem(at: fixture) }
    try Data("fixture".utf8).write(to: first)
    try Data().write(to: second)
    try Data().write(to: outside)
    try manager.createSymbolicLink(at: root.appendingPathComponent("outside-link.txt"), withDestinationURL: outside)
    guard let defaults = UserDefaults(suiteName: fixture.lastPathComponent) else {
        throw WindowFailure("Missing semantic fixture defaults")
    }
    defer { defaults.removePersistentDomain(forName: fixture.lastPathComponent) }

    var requests: [String] = []
    var pending: CheckedContinuation<[String], Never>?
    var cancelledQueries: [String] = []
    let demo = SemanticDemo { query in
        requests.append(query)
        if ["slow request", "stop request"].contains(query) {
            let paths = await withCheckedContinuation { pending = $0 }
            if Task.isCancelled { cancelledQueries.append(query) }
            return paths
        }
        return query == "March power bill"
            ? ["bills/Utility Statement Ü.txt", "../outside.txt", outside.path,
               "outside-link.txt", "bills/./Utility Statement Ü.txt",
               "bills/Utility Statement Ü.txt", "missing.txt", "Account Summary.txt"]
            : ["Account Summary.txt"]
    }
    defer { pending?.resume(returning: []) }

    let ordinary = SearchModel(defaults: defaults, semanticDemo: demo)
    try require(ordinary.query.isEmpty && !ordinary.isSemanticDemo, "The demo requires an explicit root")
    try require(SemanticDemo(port: "0") == nil && SemanticDemo(port: "65536") == nil
        && SemanticDemo(port: "https://example.com") == nil, "The demo endpoint must be a loopback port")

    var opened: URL?
    let model = SearchModel(root: root, defaults: defaults, pageSize: 1, semanticDemo: demo) { opened = $0 }
    let window = makeSearchWindow(model: model, defaults: defaults, accessibilityEnabled: true)
    defer { window.close() }
    let driver = WindowDriver(window: window)
    try require(window.title == "Drill – Local Semantic Demo", "The window must identify the semantic demo")
    try driver.wait("The prefilled query did not show the top semantic result") {
        model.canContinue && model.rows.map(\.name) == [first.lastPathComponent]
            && driver.rows().contains { $0.contains(first.lastPathComponent) }
    }
    try require(model.query == "March power bill" && requests == [model.query], "The demo must search on launch")
    try require(model.rows.first?.size == 7 && model.rows.first?.modifiedSeconds != nil,
                "The result must carry the fixture file's metadata")
    model.moveSelection(by: 1)
    model.openSelection()
    try require(opened?.path == first.resolvingSymlinksInPath().path, "Open must use the real fixture file")

    model.resume()
    try require(model.phase == .finished && model.rows.map(\.name) == [first.lastPathComponent, second.lastPathComponent],
                "Continue must preserve model order and keep unique files within the fixture")
    try require(requests.count == 1, "Continue must use the same search results")

    model.query = "slow request"
    try driver.wait("The slow semantic request did not start") { pending != nil }
    model.query = "new request"
    try driver.wait("The newer semantic request did not finish") {
        model.phase == .finished && model.rows.map(\.name) == [second.lastPathComponent]
    }
    pending?.resume(returning: ["bills/Utility Statement Ü.txt"])
    pending = nil
    try driver.wait("Replacing a query did not cancel its task") { cancelledQueries == ["slow request"] }
    try require(model.rows.map(\.name) == [second.lastPathComponent], "A late response replaced the new results")

    model.query = "stop request"
    try driver.wait("The stoppable semantic request did not start") { pending != nil }
    model.stop()
    pending?.resume(returning: ["bills/Utility Statement Ü.txt"])
    pending = nil
    try driver.wait("Stop did not cancel the semantic task") { cancelledQueries == ["slow request", "stop request"] }
    try require(model.phase == .stopped && model.rows.isEmpty, "A late response changed the stopped search")

    let requestCount = requests.count
    for query in [" regex:^Account", "glob:Account*", "Account*", "fuzzy:Account"] {
        model.query = query
        try driver.wait("Explicit filename syntax did not use the ordinary search") {
            model.phase == .finished && model.rows.map(\.name) == [second.lastPathComponent]
        }
    }
    model.mode = .apps
    model.query = "Account"
    try driver.wait("Apps did not use the ordinary search") { model.phase == .finished }
    model.mode = .files
    model.query = " "
    try driver.wait("Blank input did not restore browsing") { model.canContinue && model.rows.count == 1 }
    try require(requests.count == requestCount, "Apps, blank input, and patterns must stay off the relay")
}
