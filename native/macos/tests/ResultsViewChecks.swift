import AppKit

@MainActor
private func descendant<T: NSView>(of type: T.Type, in view: NSView?) -> T? {
    guard let view else { return nil }
    if let match = view as? T { return match }
    return view.subviews.lazy.compactMap { descendant(of: type, in: $0) }.first
}

@MainActor
func exerciseResultViews() throws {
    let suite = "drill-results-test-\(UUID())"
    guard let defaults = UserDefaults(suiteName: suite) else { throw WindowFailure("Missing test defaults") }
    defer { defaults.removePersistentDomain(forName: suite) }

    var opened: [URL] = []
    let model = SearchModel(root: FileManager.default.temporaryDirectory, openURL: { opened.append($0) })
    let window = makeSearchWindow(model: model, defaults: defaults, accessibilityEnabled: true)
    defer { window.close() }
    let driver = WindowDriver(window: window)
    model.query = "cafe app"
    model.stop()
    let prefix = Data("/drill-layout-fixture/".utf8)
    func sample(_ name: String, directory: Bool, parent: Data = Data()) -> SearchRow {
        let path = prefix + parent + Data(name.utf8)
        return SearchRow(url: URL(fileURLWithPath: String(decoding: path, as: UTF8.self)), path: path,
                         name: name, rank: 2, isDirectory: directory, size: 1024,
                         modifiedSeconds: 160_000, modifiedNanos: 0)
    }
    let app = sample("Café.ApP", directory: true)
    let file = sample("Café App.app", directory: false)
    let nested = sample("Café other.app", directory: false, parent: Data([0xff, 0x2f]))
    let sibling = sample("Café another.app", directory: false, parent: Data([0xfe, 0x2f]))
    model.append([app, file, nested, sibling])
    model.selection = app.path
    let rowRevision = model.rowsRevision
    try require(sample(".app", directory: true).displayName(showingAppExtensions: false) == ".app"
                && sample("Café.app.txt", directory: true).displayName(showingAppExtensions: false) == "Café.app.txt",
                "Only a terminal app extension following a nonempty directory name should be hidden")

    func table() -> NSTableView? { window.contentView.flatMap { resultsTable(in: $0) } }
    func label(_ table: NSTableView?, _ row: Int, _ column: Int = 0) -> NSTextField? {
        guard let table, row >= 0, row < table.numberOfRows else { return nil }
        return (table.view(atColumn: column, row: row, makeIfNecessary: true) as? NSTableCellView)?.textField
    }
    func emphasized(_ text: NSAttributedString?, at index: Int) -> Bool {
        guard let text, index < text.length,
              let font = text.attribute(.font, at: index, effectiveRange: nil) as? NSFont else { return false }
        return font.fontDescriptor.symbolicTraits.contains(.bold)
    }
    func emphasized(_ field: NSTextField?, at index: Int) -> Bool {
        emphasized(field?.attributedStringValue, at: index)
    }
    func isMonospaced(_ field: NSTextField?) -> Bool {
        field?.font?.fontDescriptor.symbolicTraits.contains(.monoSpace) == true
    }

    try driver.wait("Table should initially show matched names and right-aligned monospaced metadata") {
        guard let table = table(), table.numberOfColumns == 4 else { return false }
        return label(table, 0)?.stringValue == "Café" && label(table, 1)?.stringValue == file.name
            && emphasized(label(table, 0), at: 0) && emphasized(label(table, 0), at: 3)
            && (2...3).allSatisfy { label(table, 0, $0)?.alignment == .right && isMonospaced(label(table, 0, $0)) }
            && !isMonospaced(label(table, 0)) && !isMonospaced(label(table, 0, 1))
    }
    defaults.set(false, forKey: InterfacePreferences.metadataColumnsKey)
    defaults.set(false, forKey: InterfacePreferences.matchHighlightsKey)
    defaults.set(true, forKey: InterfacePreferences.appExtensionsKey)
    try driver.wait("Interface preference changes should redraw the existing table rows") {
        let table = table()
        return label(table, 0)?.stringValue == app.name && !emphasized(label(table, 0), at: 0)
            && (2...3).allSatisfy { label(table, 0, $0)?.alignment == .natural && !isMonospaced(label(table, 0, $0)) }
            && model.rowsRevision == rowRevision && model.selection == app.path
    }

    defaults.set(true, forKey: InterfacePreferences.matchHighlightsKey)
    defaults.set(false, forKey: InterfacePreferences.appExtensionsKey)
    model.resultsView = .list
    try driver.wait("List should be a selected, highlighted one-column native table with no header") {
        guard let table = table() else { return false }
        return table.headerView == nil && table.numberOfColumns == 1 && table.selectedRow == 0
            && label(table, 0)?.stringValue == "Café" && emphasized(label(table, 0), at: 0)
    }
    guard let list = table(), window.makeFirstResponder(list) else { throw WindowFailure("Could not focus List") }
    let compactArtwork = list.view(atColumn: 0, row: 0, makeIfNecessary: true)?
        .subviews.first { !($0 is NSTextField) }
    try require(compactArtwork?.fittingSize == NSSize(width: 32, height: 32),
                "List should retain compact artwork")

    model.resultsView = .grid
    func grid() -> NSCollectionView? { descendant(of: NSCollectionView.self, in: window.contentView) }
    try driver.wait("Grid should retain focus and the selected filename") {
        guard let grid = grid() else { return false }
        let index = IndexPath(item: 0, section: 0)
        guard let item = grid.item(at: index), let field = item.textField, field.stringValue == "Café",
              let artwork = item.view.subviews.first(where: { $0 !== field }) else { return false }
        item.view.layoutSubtreeIfNeeded()
        let paragraph = field.attributedStringValue.attribute(.paragraphStyle, at: 0, effectiveRange: nil)
            as? NSParagraphStyle
        return grid.numberOfItems(inSection: 0) == 4 && grid.selectionIndexPaths == [index]
            && emphasized(field, at: 0) && paragraph?.alignment == .center
            && field.toolTip == nil
            && item.view.frame.size == NSSize(width: 144, height: 152)
            && artwork.frame.size == NSSize(width: 96, height: 96) && artwork.fittingSize == artwork.frame.size
            && artwork.frame.midX == item.view.bounds.midX && !artwork.frame.intersects(field.frame)
            && window.firstResponder === grid
    }
    let sort = ResultSort(column: .name, ascending: false)
    model.setSort(sort)
    model.append([sample("Café z.app", directory: true)])
    try driver.wait("Grid should restore the selected path after streaming and sorting") {
        guard let grid = grid(), let index = grid.selectionIndexPaths.first else { return false }
        return grid.numberOfItems(inSection: 0) == 5 && model.rows[index.item].path == app.path
    }
    let originalSize = window.contentView?.bounds.size ?? .zero
    for (width, sameRow) in [(640.0, true), (440.0, false)] {
        window.setContentSize(NSSize(width: width, height: originalSize.height))
        try driver.wait("Grid should reflow as the window resizes and retain the selection") {
            guard let grid = grid(), let selection = grid.selectionIndexPaths.first,
                  let first = grid.layoutAttributesForItem(at: IndexPath(item: 0, section: 0)),
                  let third = grid.layoutAttributesForItem(at: IndexPath(item: 2, section: 0)) else { return false }
            return (first.frame.minY == third.frame.minY) == sameRow && model.rows[selection.item].path == app.path
        }
    }
    window.setContentSize(originalSize)
    try driver.key("\r", code: 36)
    try require(opened == [app.url], "Return in Grid must open the original application path")

    model.resultsView = .tree
    func tree() -> NSOutlineView? { table() as? NSOutlineView }
    try driver.wait("Tree should group paths and highlight the real result names") {
        guard let tree = tree(), tree.selectedRow > 0 else { return false }
        return tree.numberOfRows == 8 && label(tree, tree.selectedRow)?.stringValue == "Café"
            && emphasized(label(tree, tree.selectedRow), at: 0)
    }
    guard let initialTree = tree(), let ancestor = initialTree.item(atRow: 0) else {
        throw WindowFailure("Missing Tree items")
    }
    guard window.makeFirstResponder(initialTree) else { throw WindowFailure("Could not focus Tree") }
    let right = String(UnicodeScalar(NSRightArrowFunctionKey)!)
    let left = String(UnicodeScalar(NSLeftArrowFunctionKey)!)
    let up = String(UnicodeScalar(NSUpArrowFunctionKey)!)
    let replacementBranches = (0..<initialTree.numberOfRows).filter { label(initialTree, $0)?.stringValue == "\u{fffd}" }
    try require(replacementBranches.count == 2, "Lossy display names must not merge distinct raw directory paths")
    initialTree.collapseItem(ancestor)
    try require(initialTree.numberOfRows == 1 && initialTree.selectedRow == 0
                && model.selection == app.path && !model.canOpenSelection,
                "The collapsed ancestor should take focus without exposing a hidden file action")
    try driver.key("\r", code: 36)
    model.openSelection()
    try require(opened == [app.url], "Return and Open Selection should do nothing on a synthetic ancestor")
    try driver.key(right, code: 124)
    try require(initialTree.numberOfRows == 8 && model.selection == app.path && model.canOpenSelection
                && label(initialTree, initialTree.selectedRow)?.stringValue == "Café",
                "Right arrow should reopen a collapsed root and restore the remembered file")
    try driver.key(up, code: 126)
    try require(initialTree.selectedRow == 0 && !model.canOpenSelection && model.selection == app.path,
                "Up arrow should move keyboard focus to a synthetic ancestor")
    try driver.key(left, code: 123)
    try require(initialTree.numberOfRows == 1 && initialTree.selectedRow == 0 && !model.canOpenSelection,
                "Left arrow should collapse the selected ancestor")
    model.resultsView = .table
    try driver.wait("Switching out of Tree should preserve sorting and selection") {
        table()?.numberOfColumns == 4 && model.sort == sort && model.selection == app.path
    }
    model.append([sample("Café new.app", directory: true)])
    model.resultsView = .tree
    try driver.wait("Tree should restore a collapsed branch after streaming in another view") {
        guard let tree = tree(), let root = tree.item(atRow: 0) else { return false }
        return tree.numberOfRows == 1 && !tree.isItemExpanded(root)
    }
    guard let resumedTree = tree(), let root = resumedTree.item(atRow: 0) else {
        throw WindowFailure("Missing resumed Tree")
    }
    try require(window.makeFirstResponder(resumedTree) && resumedTree.selectedRow == 0,
                "The collapsed branch should remain reachable after returning to Tree")
    try driver.key(right, code: 124)
    try driver.wait("Expanding a branch should restore its selected result") {
        resumedTree.numberOfRows == 9 && model.selection == app.path
            && label(resumedTree, resumedTree.selectedRow)?.stringValue == "Café"
    }

    // A sorted stream can add rows to an existing branch and move that branch
    // earlier when its earliest result changes.
    let laterMatch = sample("Café zzz.app", directory: false, parent: Data([0xfe, 0x2f]))
    model.append([laterMatch, sample("Café a.app", directory: true, parent: Data("Navigation.ApP/".utf8))])
    try driver.wait("Tree should insert new branches and reposition existing ones in matching order") {
        resumedTree.numberOfRows == 12 && label(resumedTree, 2)?.stringValue == "\u{fffd}"
            && label(resumedTree, 3)?.stringValue == laterMatch.name
            && label(resumedTree, resumedTree.selectedRow)?.stringValue == "Café"
    }

    func branchLabel(_ name: String) -> NSTextField? {
        (0..<resumedTree.numberOfRows).lazy.compactMap { label(resumedTree, $0) }
            .first { $0.stringValue == name }
    }
    guard let bundleLabel = branchLabel("Navigation") else {
        throw WindowFailure("Synthetic app directory should hide its suffix")
    }
    try require(bundleLabel.allowsExpansionToolTips && bundleLabel.toolTip == nil,
                "A synthetic directory name should use native expansion for clipped text")
    defaults.set(true, forKey: InterfacePreferences.appExtensionsKey)
    try driver.wait("Show .app extensions should redraw synthetic folder names") {
        branchLabel("Navigation.ApP") != nil
    }
    defaults.set(false, forKey: InterfacePreferences.appExtensionsKey)
    try driver.wait("Synthetic app directory suffix should hide again") {
        branchLabel("Navigation") != nil
    }

    resumedTree.collapseItem(root)
    model.append([sample("Café hidden.app", directory: false, parent: Data([0xfe, 0x2f]))])
    try require(resumedTree.numberOfRows == 1 && model.selection == app.path,
                "Streaming into a collapsed branch should preserve the hidden selection")
    resumedTree.expandItem(root)
    try require(resumedTree.numberOfRows == 13 && label(resumedTree, resumedTree.selectedRow)?.stringValue == "Café",
                "Expanding the branch should show the newly streamed row and restore selection")

    model.mode = .apps
    model.query = "fuzzy:cafe"
    model.stop()
    model.append([app])
    try driver.wait("Tree should persist across search replacement and show the Apps name") {
        tree() === resumedTree && resumedTree.numberOfRows == 2 && label(resumedTree, 1)?.stringValue == "Café"
            && emphasized(label(resumedTree, 1), at: 0)
    }

    guard let newRoot = resumedTree.item(atRow: 0) else { throw WindowFailure("Missing new Tree root") }
    resumedTree.collapseItem(newRoot)
    try require(resumedTree.numberOfRows == 1 && resumedTree.selectedRow == -1 && model.selection == nil,
                "A fresh collapsed branch should have no remembered selection")
    let down = String(UnicodeScalar(NSDownArrowFunctionKey)!)
    try driver.key(down, code: 125)
    try require(resumedTree.selectedRow == 0 && !model.canOpenSelection,
                "Down arrow should focus the sole ancestor even without a remembered file")
    try driver.key(right, code: 124)
    try require(resumedTree.numberOfRows == 2 && model.selection == nil && !model.canOpenSelection,
                "Right arrow should disclose results without choosing a file")
    try driver.key(down, code: 125)
    try require(model.selection == app.path && model.canOpenSelection,
                "Down arrow should pick the disclosed file for actions")

    guard window.makeFirstResponder(window.initialFirstResponder),
          (window.firstResponder as? NSTextView)?.isFieldEditor == true else {
        throw WindowFailure("Could not focus the search field in Tree")
    }
    try driver.key(up, code: 126)
    try require(resumedTree.selectedRow == -1 && model.selection == nil,
                "Up from the first file in the search field should clear selection")
    try driver.key(down, code: 125)
    try require(resumedTree.selectedRow == 1 && model.selection == app.path && model.canOpenSelection,
                "Down from the search field should skip the synthetic ancestor and select the file")
    try driver.key("\r", code: 36)
    try require(opened == [app.url, app.url], "Return from the search field should open the selected file")

    // One supplementary character before a normalized literal occupies two UTF-16 units.
    let sampleText = ResultNameHighlight(query: "regex:café", apps: false)
        .text(for: "🌻café", displayedName: "🌻café", font: .systemFont(ofSize: 13),
              alignment: .natural, lineBreakMode: .byTruncatingTail)
    try require(!emphasized(sampleText, at: 1) && emphasized(sampleText, at: 2),
                "Filename match offsets should address the correct UTF-16 character")

    let longFile = sample("Film 1080p with a long title and extra words.mkv", directory: false)
    model.mode = .files
    model.query = "1080p"
    model.stop()
    model.append([longFile])
    model.resultsView = .grid
    let oneLineHeight = NSTextField(labelWithString: "Film").intrinsicContentSize.height
    try driver.wait("Grid should wrap a centered highlighted filename while retaining its full text") {
        guard let item = grid()?.item(at: IndexPath(item: 0, section: 0)), let field = item.textField,
              field.stringValue == longFile.name else { return false }
        item.view.layoutSubtreeIfNeeded()
        return field.frame.height > oneLineHeight && field.frame.height <= 2 * oneLineHeight + 1
            && emphasized(field, at: 5) && field.alignment == .center
            && field.maximumNumberOfLines == 2 && field.lineBreakMode == .byWordWrapping
            && field.cell?.truncatesLastVisibleLine == true
            && field.toolTip == longFile.name && item.view.toolTip == longFile.displayPath
    }
    model.resultsView = .table
    try driver.wait("A long filename should appear with its match highlighted") {
        guard let table = table(), table.numberOfColumns == 4 else { return false }
        return label(table, 0)?.stringValue == longFile.name && emphasized(label(table, 0), at: 5)
    }
    guard let filenameTable = table() else { throw WindowFailure("Missing Table") }
    filenameTable.columnAutoresizingStyle = .noColumnAutoresizing
    func resizeNameColumn(to width: CGFloat) throws -> NSTextField {
        filenameTable.tableColumns[0].width = width
        filenameTable.layoutSubtreeIfNeeded()
        guard let field = label(filenameTable, 0) else { throw WindowFailure("Missing long filename") }
        field.superview?.layoutSubtreeIfNeeded()
        return field
    }
    let narrowLabel = try resizeNameColumn(to: 110)
    try require(narrowLabel.frame.width <= 65 && narrowLabel.frame.height <= oneLineHeight + 1,
                "A narrow highlighted filename should occupy one line")
    let paragraph = narrowLabel.attributedStringValue.attribute(.paragraphStyle, at: 5, effectiveRange: nil)
        as? NSParagraphStyle
    try require(narrowLabel.usesSingleLineMode && narrowLabel.maximumNumberOfLines == 1
                && paragraph?.lineBreakMode == .byTruncatingTail,
                "A highlighted filename should truncate at the end of one line")
    try require(narrowLabel.allowsExpansionToolTips && narrowLabel.toolTip == nil
                && narrowLabel.expansionFrame(withFrame: narrowLabel.bounds).width > narrowLabel.bounds.width,
                "The clipped filename should offer a native expansion tooltip with its full text")
    let pathLabel = label(filenameTable, 0, 1)
    try require(pathLabel?.lineBreakMode == .byTruncatingMiddle && pathLabel?.superview?.toolTip == longFile.displayPath,
                "The Path column should keep its middle truncation and full path tooltip")
    let wideLabel = try resizeNameColumn(to: 500)
    try require(wideLabel.expansionFrame(withFrame: wideLabel.bounds).isEmpty,
                "The filename should stop offering an expansion tooltip when it fits")
    _ = try resizeNameColumn(to: 110)
    defaults.set(false, forKey: InterfacePreferences.matchHighlightsKey)
    try driver.wait("Turning off highlighting should retain the full single-line filename") {
        guard let field = label(filenameTable, 0) else { return false }
        field.superview?.layoutSubtreeIfNeeded()
        return field.stringValue == longFile.name && !emphasized(field, at: 5)
            && field.frame.height <= oneLineHeight + 1 && field.usesSingleLineMode
            && field.expansionFrame(withFrame: field.bounds).width > field.bounds.width
    }
}
