import AppKit

@MainActor
func checkFolderPriorityDemo() throws {
    let manager = FileManager.default
    let fixture = manager.temporaryDirectory.appendingPathComponent("drill-folder-priority-\(UUID())", isDirectory: true)
    let root = fixture.appendingPathComponent("documents", isDirectory: true)
    let bills = root.appendingPathComponent("Bills Ü", isDirectory: true)
    let first = bills.appendingPathComponent("Electricity_Statement_2026-03.pdf")
    let second = root.appendingPathComponent("Electricity_Statement_2026-04.pdf")
    let nonmatch = bills.appendingPathComponent("Utility Invoice.txt")
    let fallbackFile = root.appendingPathComponent("Account Summary.txt")
    try manager.createDirectory(at: bills, withIntermediateDirectories: true)
    defer { try? manager.removeItem(at: fixture) }
    for file in [first, second, nonmatch, fallbackFile] {
        try Data("fixture".utf8).write(to: file)
    }
    guard let defaults = UserDefaults(suiteName: fixture.lastPathComponent) else {
        throw WindowFailure("Missing folder priority fixture defaults")
    }
    defer { defaults.removePersistentDomain(forName: fixture.lastPathComponent) }

    let hints = ["Bills Ü", "../outside", fixture.path, "Bills Ü/./child", "", "bad\0path", "Bills Ü", "other/nested"]
    try require(FolderPriorityDemo.encodeHints(hints) == Data("Bills Ü\0other/nested\0".utf8),
                "Only unique relative paths with valid components should reach the bridge, in relay order")
    try require(FolderPriorityDemo.encodeHints((0..<65).map(String.init)) == Data((0..<64).map { "\($0)\0" }.joined().utf8),
                "The bridge payload must contain at most 64 hints")
    try require(FolderPriorityDemo(port: "0") == nil && FolderPriorityDemo(port: "65536") == nil
        && FolderPriorityDemo(port: "https://example.com") == nil, "The demo endpoint must be a loopback port")

    var requests: [String] = []
    var pending: CheckedContinuation<[String], Never>?
    var cancelledQueries: [String] = []
    let demo = FolderPriorityDemo { query in
        requests.append(query)
        if ["Account Summary", "slow request", "stop request"].contains(query) {
            let paths = await withCheckedContinuation { pending = $0 }
            if Task.isCancelled { cancelledQueries.append(query) }
            return paths
        }
        if query == "Account" { throw URLError(.cannotConnectToHost) }
        return hints + ["Bills Ü/Utility Invoice.txt"]
    }
    defer { pending?.resume(returning: []) }

    let ordinary = SearchModel(defaults: defaults, folderPriorityDemo: demo)
    try require(ordinary.query.isEmpty && !ordinary.isFolderPriorityDemo, "The demo requires an explicit root")

    var opened: URL?
    let model = SearchModel(root: root, defaults: defaults, pageSize: 1, folderPriorityDemo: demo) { opened = $0 }
    let window = makeSearchWindow(model: model, defaults: defaults, accessibilityEnabled: true)
    defer { window.close() }
    let driver = WindowDriver(window: window)
    try require(window.title == "Drill – Folder Priority Demo", "The window must identify the demo")
    let matches = Set([first.lastPathComponent, second.lastPathComponent])
    try driver.wait("The prefilled query did not show a real filename match") {
        guard model.canContinue, let row = model.rows.first, matches.contains(row.name) else { return false }
        return driver.rows().contains { $0.contains(row.name) }
    }
    try require(model.query == "electricity statement" && requests == [model.query], "The demo must search on launch")
    try require(model.rows.first?.size == 7 && model.rows.first?.modifiedSeconds != nil,
                "The match must carry the fixture file's metadata")
    model.moveSelection(by: 1)
    model.openSelection()
    try require(opened?.path == model.rows.first?.url.path, "Open must use the real fixture file")

    model.resume()
    try driver.wait("Continue did not find both literal files across folder priorities") {
        model.phase == .finished && model.rows.count == 2 && Set(model.rows.map(\.name)) == matches
    }
    try require(requests.count == 1, "Continue must use the same search")

    model.query = "March power bill"
    try driver.wait("Folder hints must preserve literal matching") { model.phase == .finished }
    try require(model.rows.isEmpty && requests.last == model.query, "A semantic paraphrase must not produce a match")

    model.query = "Account Summary"
    try driver.wait("The scan must find the file while the relay request is pending") {
        pending != nil && model.phase == .finished && model.rows.map(\.name) == [fallbackFile.lastPathComponent]
    }
    pending?.resume(returning: ["Bills Ü"])
    pending = nil
    try driver.wait("Starting the ordinary scan did not cancel its pending hints") { cancelledQueries == ["Account Summary"] }

    model.query = "slow request"
    try driver.wait("The slow folder request did not start") { pending != nil }
    model.query = "Account"
    pending?.resume(returning: ["Bills Ü"])
    pending = nil
    try driver.wait("Replacing a query did not cancel its task") {
        cancelledQueries == ["Account Summary", "slow request"]
    }
    try driver.wait("An offline relay prevented a literal result") {
        model.phase == .finished && model.rows.map(\.name) == [fallbackFile.lastPathComponent]
    }

    model.query = "stop request"
    try driver.wait("The stoppable folder request did not start") { pending != nil }
    model.stop()
    pending?.resume(returning: ["Bills Ü"])
    pending = nil
    try driver.wait("Stop did not cancel the folder request") {
        cancelledQueries == ["Account Summary", "slow request", "stop request"]
    }
    try require(model.phase == .stopped && model.rows.isEmpty, "A late response changed the stopped search")

    let requestCount = requests.count
    for query in [" regex:^Account", "glob:Account*", "Account*", "fuzzy:Account"] {
        model.query = query
        try driver.wait("Explicit filename syntax did not use the ordinary search") {
            model.phase == .finished && model.rows.map(\.name) == [fallbackFile.lastPathComponent]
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
