import AppKit

private final class ResultTreeNode: NSObject {
    let path: Data
    let name: String
    var result: SearchRow?
    var children: [ResultTreeNode] = []

    init(path: Data) {
        self.path = path
        let name = path.drop(while: { $0 == 0x2f }).split(separator: 0x2f).last
        self.name = name.map { String(decoding: $0, as: UTF8.self) } ?? "/"
    }
}

private struct ResultHierarchy {
    private(set) var roots: [ResultTreeNode] = []
    private(set) var nodes: [Data: ResultTreeNode] = [:]

    init(rows: [SearchRow], previous: [Data: ResultTreeNode]) {
        func node(for path: Data) -> ResultTreeNode {
            if let node = nodes[path] { return node }
            let entry = previous[path] ?? ResultTreeNode(path: path)
            entry.result = nil
            entry.children.removeAll()
            nodes[path] = entry
            if let slash = path.lastIndex(of: 0x2f), slash > path.startIndex {
                node(for: Data(path.prefix(upTo: slash))).children.append(entry)
            } else {
                roots.append(entry)
            }
            return entry
        }
        // Keep byte-identical ancestors shared even when different invalid UTF-8
        // directory names produce the same label.
        for row in rows { node(for: row.path).result = row }
    }
}

private final class NativeResultsTree: NSOutlineView {
    var input: ResultInput?
    var firstResultRow: () -> Int? = { nil }

    private func result(at row: Int) -> SearchRow? {
        guard row >= 0 else { return nil }
        return (item(atRow: row) as? ResultTreeNode)?.result
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let index = row(at: convert(event.locationInWindow, from: nil))
        guard let result = result(at: index) else { return nil }
        selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
        return input?.menu(for: result)
    }

    override func mouseDown(with event: NSEvent) {
        guard let input else { return super.mouseDown(with: event) }
        let point = convert(event.locationInWindow, from: nil)
        let index = row(at: point)
        if index >= 0, frameOfOutlineCell(atRow: index).contains(point) {
            return super.mouseDown(with: event)
        }
        input.mouseDown(event, in: self, rowAt: { self.result(at: self.row(at: $0)) }, selectAt: {
            self.selectRowIndexes(IndexSet(integer: self.row(at: $0)), byExtendingSelection: false)
        }, forward: { super.mouseDown(with: event) })
    }

    override func keyDown(with event: NSEvent) {
        switch event.keyCode {
        case 36, 76: input?.open(result(at: selectedRow))
        case 126 where selectedRow == firstResultRow():
            deselectAll(nil)
            window?.makeFirstResponder(window?.initialFirstResponder)
        default: super.keyDown(with: event)
        }
    }
}

@MainActor
final class ResultsTree: NSObject, NSOutlineViewDataSource, NSOutlineViewDelegate, ResultsSurface {
    let scroll: NSScrollView
    private let outline: NativeResultsTree
    private let model: SearchModel
    private let defaults: UserDefaults
    private var hierarchy = ResultHierarchy(rows: [], previous: [:])
    private var collapsed: Set<Data> = []
    private var revision: UInt?
    private var presentation: ResultPresentation?
    private var applying = false
    private var visiblePaths: [Data] = []

    init(model: SearchModel, input: ResultInput, defaults: UserDefaults) {
        self.model = model
        self.defaults = defaults
        let outline = NativeResultsTree()
        self.outline = outline
        scroll = resultScroll(document: outline)
        super.init()
        outline.style = .fullWidth
        outline.rowHeight = 36
        outline.intercellSpacing = .zero
        outline.headerView = nil
        outline.columnAutoresizingStyle = .firstColumnOnlyAutoresizingStyle
        let column = NSTableColumn(identifier: .init(ResultColumn.name.rawValue))
        outline.addTableColumn(column)
        outline.outlineTableColumn = column
        outline.setAccessibilityLabel("Search results")
        outline.setAccessibilityIdentifier("search-results")
        outline.input = input
        outline.firstResultRow = { [weak self] in
            guard let self, let path = self.visiblePaths.first, let node = self.hierarchy.nodes[path] else { return nil }
            return self.outline.row(forItem: node)
        }
        outline.dataSource = self
        outline.delegate = self
    }

    func update(_ presentation: ResultPresentation) {
        applying = true
        defer { applying = false }
        let refreshAppearance = !presentation.displaysSameStyle(as: self.presentation)
        self.presentation = presentation
        if revision != model.rowsRevision {
            revision = model.rowsRevision
            hierarchy = ResultHierarchy(rows: model.rows, previous: hierarchy.nodes)
            outline.reloadData()
            expand(hierarchy.roots)
            refreshVisiblePaths()
        } else if refreshAppearance {
            outline.enumerateAvailableRowViews { _, row in
                if let cell = self.outline.view(atColumn: 0, row: row, makeIfNecessary: false) as? ResultCell,
                   let node = self.outline.item(atRow: row) as? ResultTreeNode {
                    self.display(node, in: cell)
                }
            }
        }
        restoreSelection()
    }

    private func expand(_ nodes: [ResultTreeNode]) {
        for node in nodes where !node.children.isEmpty && !collapsed.contains(node.path) {
            if !outline.isItemExpanded(node) { outline.expandItem(node) }
            expand(node.children)
        }
    }

    private func restoreSelection() {
        let selected = model.selection.flatMap { hierarchy.nodes[$0] }.map { outline.row(forItem: $0) } ?? -1
        guard selected != outline.selectedRow else { return }
        if selected >= 0 {
            outline.selectRowIndexes(IndexSet(integer: selected), byExtendingSelection: false)
            outline.scrollRowToVisible(selected)
        } else {
            outline.deselectAll(nil)
        }
    }

    private func refreshVisiblePaths() {
        visiblePaths = (0..<outline.numberOfRows).compactMap {
            (outline.item(atRow: $0) as? ResultTreeNode)?.result?.path
        }
    }

    func moveSelection(by offset: Int) {
        guard !visiblePaths.isEmpty else { return }
        let current = model.selection.flatMap { visiblePaths.firstIndex(of: $0) } ?? -1
        let target = max(-1, min(visiblePaths.count - 1, current + offset))
        model.selection = target < 0 ? nil : visiblePaths[target]
    }

    private func children(of item: Any?) -> [ResultTreeNode] {
        (item as? ResultTreeNode)?.children ?? hierarchy.roots
    }

    func outlineView(_ outlineView: NSOutlineView, numberOfChildrenOfItem item: Any?) -> Int { children(of: item).count }
    func outlineView(_ outlineView: NSOutlineView, child index: Int, ofItem item: Any?) -> Any { children(of: item)[index] }
    func outlineView(_ outlineView: NSOutlineView, isItemExpandable item: Any) -> Bool { !children(of: item).isEmpty }
    func outlineView(_ outlineView: NSOutlineView, shouldSelectItem item: Any) -> Bool { (item as? ResultTreeNode)?.result != nil }

    private func display(_ node: ResultTreeNode, in cell: ResultCell) {
        if let result = node.result {
            cell.display(result, presentation: presentation)
        } else {
            cell.displayAncestor(name: node.name, path: String(decoding: node.path, as: UTF8.self))
        }
    }

    func outlineView(_ outlineView: NSOutlineView, viewFor tableColumn: NSTableColumn?, item: Any) -> NSView? {
        guard let tableColumn, let node = item as? ResultTreeNode else { return nil }
        let cell = outlineView.makeView(withIdentifier: tableColumn.identifier, owner: self) as? ResultCell
            ?? ResultCell(column: .name, defaults: defaults)
        cell.identifier = tableColumn.identifier
        display(node, in: cell)
        return cell
    }

    func outlineViewSelectionDidChange(_ notification: Notification) {
        guard !applying else { return }
        let selected = outline.selectedRow
        if selected >= 0 {
            model.selection = (outline.item(atRow: selected) as? ResultTreeNode)?.result?.path
        } else if let path = model.selection, let node = hierarchy.nodes[path], outline.row(forItem: node) >= 0 {
            // AppKit may send the deselection after the collapse notification.
            // If the item became hidden, retain its path until it is visible again.
            model.selection = nil
        }
    }

    func outlineViewItemWillCollapse(_ notification: Notification) {
        guard !applying, let node = notification.userInfo?["NSObject"] as? ResultTreeNode else { return }
        applying = true
        collapsed.insert(node.path)
    }

    func outlineViewItemDidCollapse(_ notification: Notification) {
        guard let node = notification.userInfo?["NSObject"] as? ResultTreeNode,
              collapsed.contains(node.path) else { return }
        refreshVisiblePaths()
        restoreSelection()
        applying = false
    }

    func outlineViewItemDidExpand(_ notification: Notification) {
        guard !applying, let node = notification.userInfo?["NSObject"] as? ResultTreeNode else { return }
        collapsed.remove(node.path)
        applying = true
        expand(node.children)
        refreshVisiblePaths()
        restoreSelection()
        applying = false
    }
}
