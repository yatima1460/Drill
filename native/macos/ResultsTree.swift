import AppKit

private struct TreePosition {
    let hit: SearchRow
    let arrival: Int

    func precedes(_ other: Self, sort: ResultSort?) -> Bool {
        if let sort {
            if hit.path != other.hit.path { return sort.precedes(hit, other.hit) }
        } else {
            let rank = min(hit.rank, 2), otherRank = min(other.hit.rank, 2)
            if rank != otherRank { return rank < otherRank }
        }
        return arrival < other.arrival
    }
}

private final class ResultTreeNode: NSObject {
    let path: Data
    let name: String
    weak var parent: ResultTreeNode?
    var first: TreePosition
    var result: SearchRow?
    var children: [ResultTreeNode] = []
    var expanded = false

    // AppKit's row(forItem:) can scan its flattened outline. Parent disclosure
    // state answers visibility in O(depth) even when a branch contains many hits.
    var showsChildren: Bool { expanded && isVisible }
    var isVisible: Bool { parent?.showsChildren ?? true }

    init(path: Data, first: TreePosition, parent: ResultTreeNode?) {
        self.path = path
        self.first = first
        self.parent = parent
        let name = path.drop(while: { $0 == 0x2f }).split(separator: 0x2f).last
        self.name = name.map { String(decoding: $0, as: UTF8.self) } ?? "/"
    }
}

final class TreeDisclosure {
    var collapsed: Set<Data> = []
}

private final class NativeResultsTree: NSOutlineView {
    var input: ResultInput?

    private func result(at row: Int) -> SearchRow? {
        guard row >= 0 else { return nil }
        return (item(atRow: row) as? ResultTreeNode)?.result
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        input?.menu(for: event, in: self, rowAtIndex: result(at:))
    }

    override func mouseDown(with event: NSEvent) {
        guard let input else { return super.mouseDown(with: event) }
        let point = convert(event.locationInWindow, from: nil)
        let index = row(at: point)
        if index >= 0, frameOfOutlineCell(atRow: index).contains(point) {
            return super.mouseDown(with: event)
        }
        input.mouseDown(event, in: self, rowAtIndex: result(at:)) { super.mouseDown(with: event) }
    }

    override func keyDown(with event: NSEvent) {
        switch event.keyCode {
        case 36, 76: input?.open(result(at: selectedRow))
        case 126 where selectedRow == 0:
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
    private let disclosure: TreeDisclosure
    private var roots: [ResultTreeNode] = []
    private var nodes: [Data: ResultTreeNode] = [:]
    private var nextArrival = 0
    private var presentation: ResultPresentation?
    private var applying = false
    private var focusedAncestor: Data?

    init(model: SearchModel, input: ResultInput, defaults: UserDefaults, disclosure: TreeDisclosure) {
        self.model = model
        self.defaults = defaults
        self.disclosure = disclosure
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
        outline.dataSource = self
        outline.delegate = self
    }

    func start() {
        replaceRows()
        model.onRowsChanged = { [weak self] change in
            guard let self else { return }
            switch change {
            case .appended(let batch): self.append(batch)
            case .replaced: self.replaceRows()
            }
        }
    }

    func update(_ presentation: ResultPresentation) {
        if !presentation.displaysSameStyle(as: self.presentation) {
            self.presentation = presentation
            outline.enumerateAvailableRowViews { _, row in
                if let cell = self.outline.view(atColumn: 0, row: row, makeIfNecessary: false) as? ResultCell,
                   let node = self.outline.item(atRow: row) as? ResultTreeNode {
                    self.display(node, in: cell)
                }
            }
        }
        applying = true
        restoreSelection()
        applying = false
    }

    private func replaceRows() {
        applying = true
        defer { applying = false }
        nodes.removeAll()
        roots.removeAll()
        nextArrival = 0
        for row in model.rows { _ = insert(row, intoOutline: false) }
        if let focusedAncestor, nodes[focusedAncestor] == nil { self.focusedAncestor = nil }
        outline.reloadData()
        expand(roots)
        restoreSelection()
    }

    private func append(_ batch: [SearchRow]) {
        applying = true
        defer { applying = false }
        var changed: Set<ResultTreeNode> = []
        outline.beginUpdates()
        for row in batch {
            changed.formUnion(insert(row, intoOutline: true))
        }
        outline.endUpdates()
        if !changed.isEmpty, outline.numberOfRows > 0 {
            // Resolve the row at the end before reloading a newly appended
            // branch there. Otherwise AppKit searches unresolved rows by item.
            _ = outline.item(atRow: outline.numberOfRows - 1)
        }
        // The first child makes its parent expandable. Wait until insertions
        // finish before asking AppKit to reload or expand those visible items.
        for node in changed where node.isVisible {
            outline.reloadItem(node)
            if !node.expanded, !node.children.isEmpty, !disclosure.collapsed.contains(node.path) {
                outline.expandItem(node)
                expand(node.children)
            }
        }
        restoreSelection()
    }

    private func insert(_ hit: SearchRow, intoOutline: Bool) -> [ResultTreeNode] {
        let position = TreePosition(hit: hit, arrival: nextArrival)
        nextArrival += 1
        let sort = model.sort
        var changed: [ResultTreeNode] = []

        func index(in siblings: [ResultTreeNode], for position: TreePosition) -> Int {
            var low = 0, high = siblings.count
            while low < high {
                let middle = low + (high - low) / 2
                if siblings[middle].first.precedes(position, sort: sort) { low = middle + 1 }
                else { high = middle }
            }
            return low
        }

        func editSiblings(of parent: ResultTreeNode?, _ edit: (inout [ResultTreeNode]) -> Void) {
            if let parent { edit(&parent.children) }
            else { edit(&roots) }
        }

        func showingChildren(of parent: ResultTreeNode?) -> Bool {
            intoOutline && (parent?.showsChildren ?? true)
        }

        func promote(_ node: ResultTreeNode) {
            guard position.precedes(node.first, sort: sort) else { return }
            if let parent = node.parent { promote(parent) }
            var old = 0, new = 0
            editSiblings(of: node.parent) { siblings in
                old = index(in: siblings, for: node.first)
                new = index(in: siblings, for: position)
                node.first = position
                if old != new {
                    siblings.remove(at: old)
                    siblings.insert(node, at: new)
                }
            }
            if old != new, showingChildren(of: node.parent) {
                outline.moveItem(at: old, inParent: node.parent, to: new, inParent: node.parent)
            }
        }

        func node(for path: Data, result: SearchRow? = nil) -> ResultTreeNode {
            if let node = nodes[path] {
                promote(node)
                if let result {
                    node.result = result
                    if intoOutline { changed.append(node) }
                }
                return node
            }
            let parent: ResultTreeNode?
            if let slash = path.lastIndex(of: 0x2f), slash > path.startIndex {
                parent = node(for: Data(path.prefix(upTo: slash)))
            } else {
                parent = nil
            }
            let entry = ResultTreeNode(path: path, first: position, parent: parent)
            entry.result = result
            nodes[path] = entry
            var insertion = 0
            editSiblings(of: parent) { siblings in
                insertion = index(in: siblings, for: position)
                siblings.insert(entry, at: insertion)
            }
            if showingChildren(of: parent) {
                outline.insertItems(at: IndexSet(integer: insertion), inParent: parent, withAnimation: [])
            }
            if intoOutline, let parent, parent.children.count == 1 { changed.append(parent) }
            return entry
        }

        // Raw path bytes distinguish ancestors even if their lossy labels match.
        _ = node(for: hit.path, result: hit)
        return changed
    }

    private func expand(_ nodes: [ResultTreeNode]) {
        for node in nodes where !node.children.isEmpty && !disclosure.collapsed.contains(node.path) {
            if !node.expanded { outline.expandItem(node) }
            expand(node.children)
        }
    }

    private func visibleFocus() -> ResultTreeNode? {
        let focusedBranch = focusedAncestor.flatMap { nodes[$0] }.flatMap { $0.result == nil ? $0 : nil }
        let selectedResult = model.selection.flatMap { nodes[$0] }
        var target = focusedBranch ?? selectedResult
        while let node = target, !node.isVisible { target = node.parent }
        // A collapsed ancestor can take keyboard focus. If a parent also
        // matched, leave it unselected until the user chooses it explicitly.
        if target?.result != nil, target !== selectedResult { return nil }
        return target
    }

    private func restoreSelection() {
        let target = visibleFocus()
        model.treeActionableSelection = target?.result?.path
        let current = outline.selectedRow
        if current >= 0, let selected = outline.item(atRow: current) as? ResultTreeNode, selected === target { return }
        let next = target.map { outline.row(forItem: $0) } ?? -1
        if next >= 0 {
            outline.selectRowIndexes(IndexSet(integer: next), byExtendingSelection: false)
            outline.scrollRowToVisible(next)
        } else if current >= 0 {
            outline.deselectAll(nil)
        }
    }

    func moveSearchFieldSelection(by offset: Int) {
        var row = outline.selectedRow + offset
        while row >= 0, row < outline.numberOfRows {
            if (outline.item(atRow: row) as? ResultTreeNode)?.result != nil {
                outline.selectRowIndexes(IndexSet(integer: row), byExtendingSelection: false)
                outline.scrollRowToVisible(row)
                return
            }
            row += offset
        }
        if offset < 0, model.treeActionableSelection != nil { outline.deselectAll(nil) }
    }

    private func children(of item: Any?) -> [ResultTreeNode] {
        (item as? ResultTreeNode)?.children ?? roots
    }

    func outlineView(_ outlineView: NSOutlineView, numberOfChildrenOfItem item: Any?) -> Int { children(of: item).count }
    func outlineView(_ outlineView: NSOutlineView, child index: Int, ofItem item: Any?) -> Any { children(of: item)[index] }
    func outlineView(_ outlineView: NSOutlineView, isItemExpandable item: Any) -> Bool { !children(of: item).isEmpty }

    private func display(_ node: ResultTreeNode, in cell: ResultCell) {
        if let result = node.result {
            cell.display(result, presentation: presentation)
        } else {
            let name = resultDisplayName(node.name, isDirectory: true,
                                         showingAppExtensions: presentation?.appearance.showAppExtensions ?? false)
            cell.displayAncestor(name: name, path: String(decoding: node.path, as: UTF8.self))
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
        let row = outline.selectedRow
        let node = row >= 0 ? outline.item(atRow: row) as? ResultTreeNode : nil
        focusedAncestor = node?.result == nil ? node?.path : nil
        model.treeActionableSelection = node?.result?.path
        if let result = node?.result {
            model.selection = result.path
        } else if node == nil, let path = model.selection, nodes[path]?.isVisible == true {
            model.selection = nil
        }
    }

    func outlineViewItemWillCollapse(_ notification: Notification) {
        guard !applying, let node = notification.userInfo?["NSObject"] as? ResultTreeNode else { return }
        applying = true
        disclosure.collapsed.insert(node.path)
    }

    func outlineViewItemDidCollapse(_ notification: Notification) {
        guard let node = notification.userInfo?["NSObject"] as? ResultTreeNode else { return }
        node.expanded = false
        guard disclosure.collapsed.contains(node.path) else { return }
        restoreSelection()
        applying = false
    }

    func outlineViewItemDidExpand(_ notification: Notification) {
        guard let node = notification.userInfo?["NSObject"] as? ResultTreeNode else { return }
        node.expanded = true
        guard !applying else { return }
        disclosure.collapsed.remove(node.path)
        applying = true
        expand(node.children)
        if focusedAncestor == node.path, let path = model.selection, let selected = nodes[path], selected.isVisible {
            // Reopening the branch can restore its remembered file selection.
            var parent = selected.parent
            while let branch = parent, branch !== node { parent = branch.parent }
            if parent != nil { focusedAncestor = nil }
        }
        restoreSelection()
        applying = false
    }
}
