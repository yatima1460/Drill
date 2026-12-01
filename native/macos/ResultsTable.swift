import SwiftUI

class NativeResultsTable: NSTableView {
    var rowAtIndex: (Int) -> SearchRow? = { _ in nil }
    var input: ResultInput?

    override func menu(for event: NSEvent) -> NSMenu? {
        let index = row(at: convert(event.locationInWindow, from: nil))
        guard let result = rowAtIndex(index) else { return nil }
        selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
        return input?.menu(for: result)
    }

    override func mouseDown(with event: NSEvent) {
        guard let input else { return super.mouseDown(with: event) }
        input.mouseDown(event, in: self, rowAt: { self.rowAtIndex(self.row(at: $0)) }, selectAt: {
            self.selectRowIndexes(IndexSet(integer: self.row(at: $0)), byExtendingSelection: false)
        }, forward: { super.mouseDown(with: event) })
    }

    override func keyDown(with event: NSEvent) {
        switch event.keyCode {
        case 36, 76: input?.open(rowAtIndex(selectedRow))
        case 126 where selectedRow == 0:
            deselectAll(nil)
            window?.makeFirstResponder(window?.initialFirstResponder)
        default: super.keyDown(with: event)
        }
    }
}

final class ResultCell: NSTableCellView {
    private let column: ResultColumn
    private let defaults: UserDefaults
    private var icon: NSHostingView<ResultArtwork>?
    private static let bodyFont = NSFont.systemFont(ofSize: NSFont.systemFontSize)
    private static let metadataFont = NSFont.monospacedSystemFont(ofSize: NSFont.systemFontSize, weight: .regular)

    init(column: ResultColumn, defaults: UserDefaults) {
        self.column = column
        self.defaults = defaults
        super.init(frame: .zero)
        let text = NSTextField(labelWithString: "")
        text.translatesAutoresizingMaskIntoConstraints = false
        text.lineBreakMode = column == .path ? .byTruncatingMiddle : .byTruncatingTail
        text.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        addSubview(text)
        textField = text
        if column == .name {
            let icon = NSHostingView(rootView: ResultArtwork(row: nil, defaults: defaults))
            icon.translatesAutoresizingMaskIntoConstraints = false
            addSubview(icon)
            NSLayoutConstraint.activate([
                icon.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 5),
                icon.centerYAnchor.constraint(equalTo: centerYAnchor),
                icon.widthAnchor.constraint(equalToConstant: 32),
                icon.heightAnchor.constraint(equalToConstant: 32),
                text.leadingAnchor.constraint(equalTo: icon.trailingAnchor, constant: 7),
            ])
            self.icon = icon
        } else {
            text.leadingAnchor.constraint(equalTo: leadingAnchor, constant: 5).isActive = true
        }
        NSLayoutConstraint.activate([
            text.centerYAnchor.constraint(equalTo: centerYAnchor),
            text.trailingAnchor.constraint(equalTo: trailingAnchor, constant: -5),
        ])
    }

    required init?(coder: NSCoder) { fatalError("ResultCell is created programmatically") }

    func display(_ row: SearchRow, presentation: ResultPresentation?) {
        let string = column.text(for: row)
        let align = presentation?.appearance.monospacedMetadata == true && (column == .size || column == .date)
        textField?.font = align ? Self.metadataFont : Self.bodyFont
        textField?.alignment = align ? .right : .natural
        if column == .name, let presentation, let textField {
            presentation.displayName(of: row, in: textField, font: Self.bodyFont)
        } else {
            textField?.stringValue = string
        }
        textField?.toolTip = column == .name ? row.displayPath : nil
        toolTip = column == .name ? nil : column == .path ? row.displayPath : string
        if let icon, icon.rootView.row?.hasSameIcon(as: row) != true {
            icon.rootView = ResultArtwork(row: row, defaults: defaults)
        }
    }

    func displayAncestor(name: String, path: String) {
        textField?.font = Self.bodyFont
        textField?.stringValue = name
        textField?.toolTip = path
        if let icon, icon.rootView.row != nil {
            icon.rootView = ResultArtwork(row: nil, defaults: defaults)
        }
    }
}

@MainActor
final class ResultsTable: NSObject, NSTableViewDataSource, NSTableViewDelegate, ResultsSurface {
    let scroll: NSScrollView
    private let table: NativeResultsTable
    private let model: SearchModel
    private let defaults: UserDefaults
    private var rows: [SearchRow] = []
    private var revision: UInt?
    private var presentation: ResultPresentation?
    private var applying = false

    init(model: SearchModel, input: ResultInput, defaults: UserDefaults, list: Bool,
         table: NativeResultsTable? = nil) {
        self.model = model
        self.defaults = defaults
        let table = table ?? NativeResultsTable()
        self.table = table
        scroll = resultScroll(document: table, horizontally: !list)
        super.init()

        table.style = .fullWidth
        table.usesAlternatingRowBackgroundColors = !list
        table.allowsColumnReordering = false
        table.allowsColumnResizing = !list
        table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
        table.rowHeight = 36
        table.intercellSpacing = .zero
        table.setAccessibilityLabel("Search results")
        table.setAccessibilityIdentifier("search-results")
        if list { table.headerView = nil }

        for kind in list ? [.name] : ResultColumn.allCases {
            let column = NSTableColumn(identifier: .init(kind.rawValue))
            column.title = kind.rawValue
            if !list {
                column.sortDescriptorPrototype = NSSortDescriptor(key: kind.rawValue, ascending: true)
            }
            switch kind {
            case .name: column.width = 208; column.minWidth = 80
            case .path: column.width = 223; column.minWidth = 80
            case .size: column.width = 65; column.minWidth = 52
            case .date: column.width = 166; column.minWidth = 90
            }
            column.resizingMask = kind == .name || kind == .path
                ? [.userResizingMask, .autoresizingMask] : [.userResizingMask]
            table.addTableColumn(column)
        }

        table.dataSource = self
        table.delegate = self
        table.rowAtIndex = { [weak self] in self?.row(at: $0) }
        table.input = input
    }

    private func row(at index: Int) -> SearchRow? { rows.indices.contains(index) ? rows[index] : nil }
    func numberOfRows(in tableView: NSTableView) -> Int { rows.count }

    func update(_ presentation: ResultPresentation) {
        applying = true
        defer { applying = false }
        let refreshAppearance = !presentation.displaysSameStyle(as: self.presentation)
        self.presentation = presentation

        if revision != model.rowsRevision {
            let previous = rows
            rows = model.rows
            revision = model.rowsRevision
            table.noteNumberOfRowsChanged()
            // Keep unchanged visible cells alive, including their asynchronous file icons.
            let visible = table.rows(in: table.visibleRect)
            if visible.length > 0 {
                let changed = IndexSet((visible.location..<NSMaxRange(visible)).filter {
                    rows.indices.contains($0) && (!previous.indices.contains($0) || !previous[$0].displaysSameValues(as: rows[$0]))
                })
                if !changed.isEmpty {
                    table.reloadData(forRowIndexes: changed,
                                     columnIndexes: IndexSet(integersIn: 0..<table.numberOfColumns))
                }
            }
        }
        if refreshAppearance {
            table.enumerateAvailableRowViews { _, index in
                guard let row = self.row(at: index) else { return }
                for column in 0..<self.table.numberOfColumns {
                    let cell = self.table.view(atColumn: column, row: index, makeIfNecessary: false) as? ResultCell
                    cell?.display(row, presentation: presentation)
                }
            }
        }
        let selected = model.selection.flatMap { path in rows.firstIndex { $0.path == path } } ?? -1
        if selected != table.selectedRow {
            if selected >= 0 {
                table.selectRowIndexes(IndexSet(integer: selected), byExtendingSelection: false)
                table.scrollRowToVisible(selected)
            } else {
                table.deselectAll(nil)
            }
        }
    }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row index: Int) -> NSView? {
        guard let tableColumn, let column = ResultColumn(rawValue: tableColumn.identifier.rawValue),
              let row = row(at: index) else { return nil }
        let cell = tableView.makeView(withIdentifier: tableColumn.identifier, owner: self) as? ResultCell
            ?? ResultCell(column: column, defaults: defaults)
        cell.identifier = tableColumn.identifier
        cell.display(row, presentation: presentation)
        return cell
    }

    func tableView(_ tableView: NSTableView, sortDescriptorsDidChange oldDescriptors: [NSSortDescriptor]) {
        guard let order = tableView.sortDescriptors.first, let key = order.key,
              let column = ResultColumn(rawValue: key) else { return }
        model.setSort(ResultSort(column: column, ascending: order.ascending))
        if let presentation { update(presentation) }
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        guard !applying else { return }
        model.selection = row(at: table.selectedRow)?.path
    }
}
