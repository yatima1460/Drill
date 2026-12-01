import SwiftUI

private final class NativeResultsGrid: NSCollectionView {
    var rowAtIndex: (Int) -> SearchRow? = { _ in nil }
    var input: ResultInput?
    var selectionChanged: (() -> Void)?

    private func result(at point: NSPoint) -> SearchRow? {
        indexPathForItem(at: point).flatMap { rowAtIndex($0.item) }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let point = convert(event.locationInWindow, from: nil)
        guard let index = indexPathForItem(at: point), let row = rowAtIndex(index.item) else { return nil }
        selectionIndexPaths = [index]
        // Assigning selectionIndexPaths does not send the selection delegate callback.
        selectionChanged?()
        return input?.menu(for: row)
    }

    override func mouseDown(with event: NSEvent) {
        guard let input else { return super.mouseDown(with: event) }
        input.mouseDown(event, in: self, rowAt: { self.result(at: $0) }, selectAt: {
            if let index = self.indexPathForItem(at: $0) {
                self.selectionIndexPaths = [index]
                self.selectionChanged?()
            }
        }, forward: { super.mouseDown(with: event) })
    }

    override func keyDown(with event: NSEvent) {
        let selected = selectionIndexPaths.first
        switch event.keyCode {
        case 36, 76: input?.open(selected.flatMap { rowAtIndex($0.item) })
        case 126 where selected?.item == 0:
            selectionIndexPaths = []
            selectionChanged?()
            window?.makeFirstResponder(window?.initialFirstResponder)
        default: super.keyDown(with: event)
        }
    }
}

private final class ResultTile: NSCollectionViewItem {
    static let identifier = NSUserInterfaceItemIdentifier("drill-result-tile")
    private let nameField = NSTextField(labelWithString: "")
    private var icon: NSHostingView<ResultArtwork>?
    private static let font = NSFont.systemFont(ofSize: NSFont.systemFontSize)

    override func loadView() {
        let view = NSView()
        view.wantsLayer = true
        view.layer?.cornerRadius = 6
        nameField.translatesAutoresizingMaskIntoConstraints = false
        nameField.font = Self.font
        nameField.alignment = .center
        nameField.lineBreakMode = .byTruncatingTail
        nameField.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.addSubview(nameField)
        NSLayoutConstraint.activate([
            nameField.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 5),
            nameField.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -5),
            nameField.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -8),
        ])
        self.view = view
        textField = nameField
    }

    override var isSelected: Bool {
        didSet {
            view.layer?.backgroundColor = isSelected ? NSColor.selectedContentBackgroundColor.cgColor : nil
            nameField.textColor = isSelected ? .alternateSelectedControlTextColor : .labelColor
        }
    }

    func display(_ row: SearchRow, presentation: ResultPresentation?, defaults: UserDefaults) {
        if let presentation {
            presentation.displayName(of: row, in: nameField, font: Self.font)
        } else {
            nameField.stringValue = row.name
        }
        view.toolTip = row.displayPath
        if let icon {
            if icon.rootView.row?.hasSameIcon(as: row) != true {
                icon.rootView = ResultArtwork(row: row, defaults: defaults)
            }
        } else {
            let icon = NSHostingView(rootView: ResultArtwork(row: row, defaults: defaults))
            icon.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(icon)
            NSLayoutConstraint.activate([
                icon.topAnchor.constraint(equalTo: view.topAnchor, constant: 7),
                icon.centerXAnchor.constraint(equalTo: view.centerXAnchor),
                icon.widthAnchor.constraint(equalToConstant: 32),
                icon.heightAnchor.constraint(equalToConstant: 32),
            ])
            self.icon = icon
        }
    }
}

@MainActor
final class ResultsGrid: NSObject, NSCollectionViewDataSource, NSCollectionViewDelegate, ResultsSurface {
    let scroll: NSScrollView
    private let grid: NativeResultsGrid
    private let model: SearchModel
    private let defaults: UserDefaults
    private var rows: [SearchRow] = []
    private var revision: UInt?
    private var presentation: ResultPresentation?
    private var applying = false

    init(model: SearchModel, input: ResultInput, defaults: UserDefaults) {
        self.model = model
        self.defaults = defaults
        let grid = NativeResultsGrid()
        self.grid = grid
        scroll = resultScroll(document: grid)
        super.init()
        let layout = NSCollectionViewFlowLayout()
        layout.itemSize = NSSize(width: 128, height: 66)
        layout.sectionInset = NSEdgeInsets(top: 8, left: 8, bottom: 8, right: 8)
        layout.minimumInteritemSpacing = 8
        layout.minimumLineSpacing = 6
        grid.collectionViewLayout = layout
        grid.autoresizingMask = .width
        grid.isSelectable = true
        grid.setAccessibilityLabel("Search results")
        grid.setAccessibilityIdentifier("search-results")
        grid.register(ResultTile.self, forItemWithIdentifier: ResultTile.identifier)
        grid.dataSource = self
        grid.delegate = self
        grid.rowAtIndex = { [weak self] in self?.row(at: $0) }
        grid.input = input
        grid.selectionChanged = { [weak self] in self?.syncSelection() }
    }

    func update(_ presentation: ResultPresentation) {
        applying = true
        defer { applying = false }
        let refreshAppearance = !presentation.displaysSameStyle(as: self.presentation)
        self.presentation = presentation
        if revision != model.rowsRevision {
            revision = model.rowsRevision
            rows = model.rows
            grid.reloadData()
        } else if refreshAppearance {
            for tile in grid.visibleItems() {
                if let index = grid.indexPath(for: tile), let row = row(at: index.item) {
                    (tile as? ResultTile)?.display(row, presentation: presentation, defaults: defaults)
                }
            }
        }

        let selected = model.selection.flatMap { path in rows.firstIndex { $0.path == path } }
        let index = selected.map { IndexPath(item: $0, section: 0) }
        let selection = index.map { Set([$0]) } ?? []
        if grid.selectionIndexPaths != selection {
            grid.selectionIndexPaths = selection
            if !selection.isEmpty { grid.scrollToItems(at: selection, scrollPosition: .nearestVerticalEdge) }
        }
    }

    private func row(at index: Int) -> SearchRow? { rows.indices.contains(index) ? rows[index] : nil }

    func numberOfSections(in collectionView: NSCollectionView) -> Int { 1 }
    func collectionView(_ collectionView: NSCollectionView, numberOfItemsInSection section: Int) -> Int { rows.count }

    func collectionView(_ collectionView: NSCollectionView, itemForRepresentedObjectAt indexPath: IndexPath) -> NSCollectionViewItem {
        let tile = collectionView.makeItem(withIdentifier: ResultTile.identifier, for: indexPath)
        if let tile = tile as? ResultTile, let row = row(at: indexPath.item) {
            tile.display(row, presentation: presentation, defaults: defaults)
        }
        return tile
    }

    private func syncSelection() {
        guard !applying else { return }
        model.selection = grid.selectionIndexPaths.first.flatMap { row(at: $0.item)?.path }
    }

    func collectionView(_ collectionView: NSCollectionView, didSelectItemsAt indexPaths: Set<IndexPath>) { syncSelection() }
    func collectionView(_ collectionView: NSCollectionView, didDeselectItemsAt indexPaths: Set<IndexPath>) { syncSelection() }
}
