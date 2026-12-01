import SwiftUI

@MainActor
private func press(_ name: String, in driver: WindowDriver) throws {
    try driver.wait("Missing \(name)") { driver.elements.contains { $0.texts.contains(name) } }
    guard let element = driver.elements.first(where: { $0.texts.contains(name) }), element.press() else {
        throw WindowFailure("Could not press \(name)")
    }
}

@MainActor
private func performMenuEntry(_ menu: String, _ item: String) throws {
    guard let submenu = NSApp.mainMenu?.item(withTitle: menu)?.submenu,
          let entry = submenu.item(withTitle: item) else { throw WindowFailure("Missing \(menu) > \(item)") }
    submenu.performActionForItem(at: submenu.index(of: entry))
}

@MainActor
private func openPanel(_ menu: String, _ item: String, title: String) throws -> WindowDriver {
    try performMenuEntry(menu, item)
    let windows = NSApp.windows.filter { $0.title == title && $0.isVisible }
    try require(windows.count == 1, "\(item) must open one visible window")
    return WindowDriver(window: windows[0])
}

@MainActor
func exercisePanels() throws {
    try exercisePreferenceMigration()
    let rootBytes = Array("/tmp/drill-".utf8) + [0xFF]
    let parsed = (rootBytes + [0]).withUnsafeBytes {
        commandLineRoot($0.bindMemory(to: CChar.self).baseAddress)
    }
    let roundTrip = parsed.flatMap { url in
        url.withUnsafeFileSystemRepresentation { path in path.map { Data(bytes: $0, count: strlen($0)) } }
    }
    try require(roundTrip == Data(rootBytes), "--root must retain non-UTF-8 path bytes")
    let suite = "drill-panel-test-\(UUID())"
    guard let defaults = UserDefaults(suiteName: suite) else { throw WindowFailure("Missing test defaults") }
    let mcpPreferences = McpPreferences(domain: suite)
    let originalAppearance = NSApp.appearance
    defer {
        NSApp.appearance = originalAppearance
        defaults.removePersistentDomain(forName: suite)
    }

    let delegate = DrillDelegate(root: nil, defaults: defaults, mcpPreferences: mcpPreferences,
                                 accessibilityEnabled: true,
                                 present: presentPrivateWindow)
    delegate.installMenus()
    defer { withExtendedLifetime(delegate) {} }
    guard let menu = NSApp.mainMenu?.item(withTitle: "View")?.submenu else {
        throw WindowFailure("Missing View menu")
    }
    try require(menu.items.map(\.title) == ["Table", "Grid", "List", "Tree"]
                && menu.items.filter { $0.state == .on }.map(\.title) == ["Table"],
                "The View menu should start with Table checked")
    for item in menu.items.dropFirst() {
        menu.performActionForItem(at: menu.index(of: item))
        try require(menu.items.filter { $0.state == .on } == [item], "Only \(item.title) should be checked")
    }

    let interface = try openPanel("Settings", "Interface…", title: "Interface")
    defer { interface.window.close() }
    try press("Highlight matching text", in: interface)
    try press("Right-align Size and Date in a monospaced font", in: interface)
    try press("Show .app extensions", in: interface)
    try interface.wait("Presentation preferences did not persist") {
        defaults.object(forKey: InterfacePreferences.matchHighlightsKey) as? Bool == false
            && defaults.object(forKey: InterfacePreferences.metadataColumnsKey) as? Bool == false
            && defaults.object(forKey: InterfacePreferences.appExtensionsKey) as? Bool == true
    }
    try press("Dark", in: interface)
    try interface.wait("Dark appearance was not applied and saved") {
        NSApp.appearance?.name == .darkAqua && defaults.string(forKey: "appearance") == "Dark"
    }
    try press("Light", in: interface)
    try interface.wait("Light appearance was not applied") { NSApp.appearance?.name == .aqua }
    try press("Auto", in: interface)
    try interface.wait("Auto must follow the system appearance") { NSApp.appearance == nil }

    try press("Show EXE icons", in: interface)
    try interface.wait("EXE icons did not turn off independently") {
        defaults.object(forKey: "showExeIcons") as? Bool == false
            && defaults.object(forKey: "showAppImageIcons") as? Bool != false
    }
    try press("Show AppImage icons", in: interface)
    try press("Show EXE icons", in: interface)
    try interface.wait("The two icon preferences must persist independently") {
        defaults.bool(forKey: "showExeIcons") && defaults.object(forKey: "showAppImageIcons") as? Bool == false
    }

    guard let escape = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
                                        timestamp: ProcessInfo.processInfo.systemUptime,
                                        windowNumber: interface.window.windowNumber, context: nil,
                                        characters: "\u{1b}", charactersIgnoringModifiers: "\u{1b}",
                                        isARepeat: false, keyCode: 53) else {
        throw WindowFailure("Could not construct Escape")
    }
    try require(interface.window.performKeyEquivalent(with: escape), "Interface must handle Escape")
    try interface.wait("Escape did not dismiss Interface") { !interface.window.isVisible }
    let reopened = try openPanel("Settings", "Interface…", title: "Interface")
    try require(reopened.window === interface.window, "Reopening Interface should retain its window")

    defaults.set("Dark", forKey: "appearance")
    InterfacePreferences.applyAppearance(from: defaults)
    try require(NSApp.appearance?.name == .darkAqua, "Relaunch must restore the saved appearance")

    let permissions = try openPanel("Settings", "Permissions…", title: "Permissions")
    defer { permissions.window.close() }
    for title in ["Choose Desktop…", "Choose Documents…", "Choose Downloads…", "Choose iCloud Drive…",
                  "Choose another folder…", "Open Files and Folders Settings…", "Open Full Disk Access Settings…"] {
        try permissions.wait("Missing Permissions button \(title)") {
            permissions.elements.contains { $0.isNamed(title, role: .button) }
        }
    }
    try exercisePermissionChoices()

    try require(!mcpPreferences.isEnabled(), "MCP must start disabled without a saved opt-in")
    defaults.set(1, forKey: McpPreferences.key as String)
    try require(!mcpPreferences.isEnabled(), "MCP must ignore a non-Boolean opt-in")
    let ai = try openPanel("Settings", "AI…", title: "AI")
    defer { ai.window.close() }
    try press("Enable MCP server", in: ai)
    try ai.wait("Enabling MCP did not persist the opt-in") { mcpPreferences.isEnabled() }
    try press("Enable MCP server", in: ai)
    try ai.wait("Disabling MCP did not revoke the opt-in") { !mcpPreferences.isEnabled() }

    let syntax = try openPanel("Help", "Syntax", title: "Search syntax")
    defer { syntax.window.close() }
    syntax.window.contentView?.layoutSubtreeIfNeeded()
    guard let scroll = syntax.window.contentView?.subviews.compactMap({ $0 as? NSScrollView }).first,
          let document = scroll.documentView else { throw WindowFailure("Missing syntax scroll view") }
    try syntax.wait("Syntax help must be vertically scrollable") {
        document.frame.height > scroll.contentSize.height
    }
    try require(abs(scroll.documentVisibleRect.minY) < 1, "Syntax should open at the first section")
    document.scrollToVisible(NSRect(x: 0, y: document.bounds.maxY - 1, width: 1, height: 1))
    try require(scroll.documentVisibleRect.minY > 0, "Later syntax sections must be reachable")
    for text in ["project notes", "fuzzy:projecx notes", "glob:page[0-9]?.pdf", #"regex:^IMG_[0-9]{4}\.jpg$"#] {
        try syntax.wait("Missing syntax example \(text)") {
            syntax.elements.contains { $0.texts.contains(text) }
        }
    }
    try syntax.wait("Missing syntax pattern limits") {
        syntax.elements.contains { $0.texts.contains { $0.contains("4,096 bytes") && $0.contains("eight levels") } }
    }
}

@MainActor
func exerciseSearchSettings() throws {
    let manager = FileManager.default
    let suite = "drill-search-settings-test-\(UUID())"
    let root = manager.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
    let packageName = "Fixture.photoslibrary"
    let originals = root.appendingPathComponent("\(packageName)/originals", isDirectory: true)
    try manager.createDirectory(at: originals, withIntermediateDirectories: true)
    defer { try? manager.removeItem(at: root) }
    let outside = "needle-outside.txt", inside = "needle-inside.txt"
    try Data().write(to: root.appendingPathComponent(outside))
    try Data().write(to: originals.appendingPathComponent(inside))

    guard let defaults = UserDefaults(suiteName: suite) else { throw WindowFailure("Missing test defaults") }
    let originalAppearance = NSApp.appearance
    let originalMenu = NSApp.mainMenu
    defer {
        defaults.removePersistentDomain(forName: suite)
        NSApp.appearance = originalAppearance
        NSApp.mainMenu = originalMenu
    }

    func withSearchWindow(defaults: UserDefaults, run: (WindowDriver) throws -> Void) throws {
        var search: NSWindow?
        let delegate = DrillDelegate(root: root, defaults: defaults, accessibilityEnabled: true) { window in
            if window.title == "Drill" { search = window }
            presentPrivateWindow(window)
        }
        delegate.applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
        guard let window = search else { throw WindowFailure("Missing fixture search window") }
        defer { withExtendedLifetime(delegate) { window.close() } }
        try run(WindowDriver(window: window))
    }

    func replaceQuery(_ query: String, in driver: WindowDriver) throws {
        driver.window.contentView?.layoutSubtreeIfNeeded()
        guard let field = driver.window.initialFirstResponder as? NSSearchField,
              driver.window.makeFirstResponder(field),
              let editor = driver.window.firstResponder as? NSTextView, editor.isFieldEditor else {
            throw WindowFailure("Could not focus the fixture search field")
        }
        editor.selectAll(nil)
        editor.insertText(query, replacementRange: editor.selectedRange())
        try require(field.stringValue == query, "The fixture query did not reach the search field")
    }

    func waitForFiles(_ names: [String], in driver: WindowDriver) throws {
        let status = names.count == 1 ? "1 result" : "\(names.count) results"
        try driver.wait("Search did not finish with \(names)") {
            let rows = driver.rows()
            return rows.count == names.count && names.allSatisfy { name in rows.contains { $0.contains(name) } }
                && driver.elements.contains { $0.role == NSAccessibility.Role.staticText.rawValue && $0.texts.contains(status) }
        }
    }

    func togglePhotosSearch(in panel: WindowDriver) throws {
        let label = "Search inside Photos libraries"
        func checkbox() -> AccessibleNode? {
            panel.elements.first { $0.role == NSAccessibility.Role.checkBox.rawValue && $0.texts.contains(label) }
        }
        try panel.wait("Missing the Photos search checkbox") { checkbox() != nil }
        try require(checkbox()?.press() == true, "Could not press the Photos search checkbox")
    }

    let key = "searchInsidePhotosLibraries"
    try withSearchWindow(defaults: defaults) { driver in
        try waitForFiles([packageName, outside], in: driver)
        try replaceQuery("needle", in: driver)
        try waitForFiles([outside], in: driver)

        let panel = try openPanel("Settings", "Search…", title: "Search")
        try togglePhotosSearch(in: panel)
        try panel.wait("Enabling Photos search did not save the preference") {
            defaults.persistentDomain(forName: suite)?[key] as? Bool == true
        }
        try waitForFiles([outside, inside], in: driver)
    }

    guard let reopenedDefaults = UserDefaults(suiteName: suite) else { throw WindowFailure("Missing saved defaults") }
    try withSearchWindow(defaults: reopenedDefaults) { driver in
        // The startup browse uses the saved setting and samples the visible package contents.
        try waitForFiles([packageName, "originals", outside, inside], in: driver)
        try replaceQuery("needle", in: driver)
        try waitForFiles([outside, inside], in: driver)

        let panel = try openPanel("Settings", "Search…", title: "Search")
        try togglePhotosSearch(in: panel)
        try panel.wait("Disabling Photos search did not save the preference") {
            reopenedDefaults.persistentDomain(forName: suite)?[key] as? Bool == false
        }
        try waitForFiles([outside], in: driver)

        try replaceQuery("needle-outside", in: driver)
        try performMenuEntry("Search", "Stop")
        try driver.wait("Stop did not cancel the fixture search") {
            driver.elements.contains { $0.isNamed("Stopped", role: .staticText) }
        }
        try togglePhotosSearch(in: panel)
        try panel.wait("Re-enabling Photos search did not save the preference") {
            reopenedDefaults.persistentDomain(forName: suite)?[key] as? Bool == true
        }
        try require(driver.elements.contains { $0.isNamed("Stopped", role: .staticText) },
                    "Changing Photos search must honor an explicit Stop")
        try replaceQuery("needle", in: driver)
        try waitForFiles([outside, inside], in: driver)
    }

    for malformed in ["true" as Any, 1 as Any] {
        defaults.set(malformed, forKey: key)
        try withSearchWindow(defaults: defaults) { driver in
            try waitForFiles([packageName, outside], in: driver)
        }
    }

    let pagedModel = SearchModel(root: root, defaults: defaults, pageSize: 1)
    let pagedWindow = makeSearchWindow(model: pagedModel, accessibilityEnabled: true)
    defer { pagedWindow.close() }
    let pagedDriver = WindowDriver(window: pagedWindow)
    pagedModel.query = "needle"
    try require(pagedModel.isSearching, "The fixture query must be active before changing the setting")
    pagedModel.setSearchInsidePhotosLibraries(true)
    try pagedDriver.wait("Enabling Photos search must restart the active query and reach a page boundary") {
        pagedModel.canContinue && pagedModel.rows.count == 1
    }
    pagedModel.setSearchInsidePhotosLibraries(false)
    try pagedDriver.wait("Disabling Photos search must replace the paused scan and discard its queued hit") {
        pagedModel.phase == .finished && pagedModel.rows.map(\.name) == [outside]
    }
}

@MainActor
func exerciseResultPagingSettings() throws {
    let suite = "drill-result-paging-test-\(UUID())"
    guard let defaults = UserDefaults(suiteName: suite) else { throw WindowFailure("Missing test defaults") }
    let manager = FileManager.default
    let root = manager.temporaryDirectory.appendingPathComponent(suite, isDirectory: true)
    try manager.createDirectory(at: root, withIntermediateDirectories: true)
    defer {
        try? manager.removeItem(at: root)
        defaults.removePersistentDomain(forName: suite)
    }

    let fixtures = (1...10).map { "paged-\($0)" }
    let retainedNames = ["retained-1", "retained-2"]
    for name in fixtures + ["exact-1", "exact-2"] + retainedNames {
        try Data().write(to: root.appendingPathComponent(name))
    }
    let sizeKey = "searchResultPageSize"
    let limitKey = "limitSearchResults"
    for malformed in ["2" as Any, true as Any, 0 as Any, -1 as Any, 1.5 as Any, 4_294_967_296 as Any] {
        defaults.set(malformed, forKey: sizeKey)
        defaults.set("false", forKey: limitKey)
        let fresh = SearchModel(root: root, defaults: defaults)
        try require(fresh.pageSize == 10_000 && fresh.limitResults, "Malformed defaults must keep the standard result limit")
    }
    defaults.removeObject(forKey: limitKey)
    defaults.set(2, forKey: sizeKey)

    let model = SearchModel(root: root, defaults: defaults, pollBatchSize: 1)
    let window = makeSearchWindow(model: model, accessibilityEnabled: true)
    let driver = WindowDriver(window: window)
    let panelWindow = makePanel(title: "Result paging fixture", size: NSSize(width: 420, height: 250),
                                accessibilityEnabled: true) { _ in SearchSettings(model: model) }
    let panel = WindowDriver(window: panelWindow)
    defer {
        panelWindow.close()
        window.close()
    }
    presentPrivateWindow(panelWindow)

    func editableField(in view: NSView) -> NSTextField? {
        if let field = view as? NSTextField, field.isEditable { return field }
        return view.subviews.lazy.compactMap { editableField(in: $0) }.first
    }
    func applyPageSize(_ text: String) throws {
        guard let content = panelWindow.contentView, let field = editableField(in: content),
              panelWindow.makeFirstResponder(field),
              let editor = panelWindow.firstResponder as? NSTextView, editor.isFieldEditor else {
            throw WindowFailure("Could not focus the Results per page field")
        }
        editor.selectAll(nil)
        editor.insertText(text, replacementRange: editor.selectedRange())
        try press("Apply", in: panel)
    }
    func waitForPause(at count: Int) throws {
        try driver.wait("Expected the scan to pause after \(count) results") {
            model.canContinue && model.rows.count == count
        }
    }

    model.query = "paged"
    try waitForPause(at: 2)
    let originalPaths = Set(model.rows.map(\.path))
    let selection = model.rows.first?.id
    model.selection = selection

    for malformed in ["0", "-1", "1.5", "4294967296", "invalid", ""] {
        try applyPageSize(malformed)
        try require(model.pageSize == 2 && model.canContinue && model.rows.count == 2
                    && defaults.integer(forKey: sizeKey) == 2,
                    "Invalid page size \(malformed.debugDescription) changed the active or saved limit")
    }
    try applyPageSize("3")
    try waitForPause(at: 3)
    try require(model.selection == selection && originalPaths.isSubset(of: model.rows.map(\.path)),
                "Increasing the page size must retain the visible rows and selection")

    model.resume()
    try waitForPause(at: 6)
    try applyPageSize("1")
    try require(model.canContinue && model.rows.count == 6, "Reducing a page must preserve delivered rows")
    model.resume()
    try waitForPause(at: 7)
    try press("Pause after a page of results", in: panel)
    try driver.wait("Disabling the limit must release the paused scan") {
        model.phase == .finished && Set(model.rows.map(\.name)) == Set(fixtures)
    }
    try require(model.rows.count == fixtures.count && model.selection == selection,
                "Finishing without a limit must keep the selection and deliver each hit once")
    let reopened = SearchModel(root: root, defaults: defaults)
    try require(!reopened.limitResults && reopened.pageSize == 1, "Disabling must remember the page size across launches")

    model.waitAfterPoll = { _ in try await Task.sleep(nanoseconds: 80_000_000) }
    model.query = "paged-"
    try driver.wait("Expected unlimited search to stream past one result") {
        model.isSearching && model.rows.count >= 3
    }
    let unlimitedCount = model.rows.count
    try press("Pause after a page of results", in: panel)
    try waitForPause(at: unlimitedCount)
    model.stop()
    model.setLimitResults(false)
    try require(model.phase == .stopped && model.rows.count == unlimitedCount,
                "Disabling the limit after Stop must preserve the stopped scan")

    model.setLimitResults(true)
    try applyPageSize("2")
    model.query = "exact"
    try driver.wait("An exact page must finish without Continue") {
        model.phase == .finished && model.rows.count == 2
    }

    try applyPageSize("1")
    model.query = "retained"
    try waitForPause(at: 1)
    guard let unseenName = retainedNames.first(where: { $0 != model.rows.first?.name }) else {
        throw WindowFailure("Could not identify the retained result")
    }
    try manager.removeItem(at: root.appendingPathComponent(unseenName))
    try applyPageSize("2")
    try driver.wait("Increasing the boundary must deliver the retained hit from the same scan") {
        model.phase == .finished && model.rows.count == 2 && Set(model.rows.map(\.name)) == Set(retainedNames)
    }

    try applyPageSize("4294967295")
    let largest = SearchModel(root: root, defaults: defaults)
    try require(model.phase == .finished && model.rows.count == 2 && largest.pageSize == .max,
                "The full UInt32 range must persist without restarting a finished scan")
}

@MainActor
private func exercisePermissionChoices() throws {
    let manager = FileManager.default
    let folder = manager.temporaryDirectory.appendingPathComponent("drill-permission-test-\(UUID())", isDirectory: true)
    try manager.createDirectory(at: folder, withIntermediateDirectories: true)
    defer { try? manager.removeItem(at: folder) }

    var roots: [URL] = []
    var selected: URL? = folder
    var destinations: [URL] = []
    let window = makePanel(title: "Permission fixture", size: NSSize(width: 550, height: 600),
                           accessibilityEnabled: true) { window in
        PermissionsView(addSearchRoot: { roots.append($0) }, window: { [weak window] in window },
                        pickFolder: { _, _ in selected })
            .environment(\.openURL, OpenURLAction { url in
                destinations.append(url)
                return .handled
            })
    }
    defer { window.close() }
    let driver = WindowDriver(window: window)
    try press("Choose another folder…", in: driver)
    try driver.wait("Chosen folder did not reach the search roots and listing check") {
        roots == [folder] && driver.elements.contains { $0.texts.contains("Last checked: Can list this folder") }
    }
    selected = folder.appendingPathComponent("missing", isDirectory: true)
    try press("Choose Downloads…", in: driver)
    try driver.wait("Failed folder listing must be reported") {
        driver.elements.contains { $0.texts.contains("Last checked: Unavailable") }
    }
    try press("Open Files and Folders Settings…", in: driver)
    try press("Open Full Disk Access Settings…", in: driver)
    try require(destinations.map(\.absoluteString) == [
        "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_FilesAndFolders",
        "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles",
    ], "The permissions buttons must open the corresponding privacy panes")
}
