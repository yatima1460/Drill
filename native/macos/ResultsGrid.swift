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
    static let size = NSSize(width: 144, height: 152)
    private static let inset: CGFloat = 8
    private static let nameLines = 2
    private let nameField = NSTextField(wrappingLabelWithString: "")
    private var icon: NSHostingView<ResultArtwork>?
    private static let font = NSFont.systemFont(ofSize: NSFont.systemFontSize)

    override func loadView() {
        let view = NSView()
        view.wantsLayer = true
        view.layer?.cornerRadius = 6
        nameField.translatesAutoresizingMaskIntoConstraints = false
        nameField.font = Self.font
        nameField.alignment = .center
        nameField.maximumNumberOfLines = Self.nameLines
        nameField.lineBreakMode = .byWordWrapping
        nameField.cell?.truncatesLastVisibleLine = true
        nameField.preferredMaxLayoutWidth = Self.size.width - Self.inset * 2
        nameField.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.addSubview(nameField)
        NSLayoutConstraint.activate([
            nameField.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: Self.inset),
            nameField.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -Self.inset),
            nameField.bottomAnchor.constraint(lessThanOrEqualTo: view.bottomAnchor, constant: -Self.inset),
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
        // Measure the full label using the same width, wrapping and match highlights.
        let visibleHeight = nameField.intrinsicContentSize.height
        nameField.maximumNumberOfLines = 0
        let fullHeight = nameField.intrinsicContentSize.height
        nameField.maximumNumberOfLines = Self.nameLines
        nameField.toolTip = fullHeight > visibleHeight ? nameField.stringValue : nil
        view.toolTip = row.displayPath
        let artwork = ResultArtwork(row: row, defaults: defaults, size: .grid)
        if let icon {
            if icon.rootView.row?.hasSameIcon(as: row) != true {
                icon.rootView = artwork
            }
        } else {
            let icon = NSHostingView(rootView: artwork)
            icon.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(icon)
            NSLayoutConstraint.activate([
                icon.topAnchor.constraint(equalTo: view.topAnchor, constant: Self.inset),
                icon.centerXAnchor.constraint(equalTo: view.centerXAnchor),
                icon.widthAnchor.constraint(equalToConstant: artwork.size.points),
                icon.heightAnchor.constraint(equalToConstant: artwork.size.points),
                nameField.topAnchor.constraint(equalTo: icon.bottomAnchor, constant: 4),
            ])
            self.icon = icon
        }
    }
}

@MainActor
final class ResultsGrid: FlatResults, NSCollectionViewDataSource, NSCollectionViewDelegate, ResultsSurface {
    let scroll: NSScrollView
    private let grid: NativeResultsGrid

    init(model: SearchModel, input: ResultInput, defaults: UserDefaults) {
        let grid = NativeResultsGrid()
        self.grid = grid
        scroll = resultScroll(document: grid)
        super.init(model: model, defaults: defaults)
        let layout = NSCollectionViewFlowLayout()
        layout.itemSize = ResultTile.size
        layout.sectionInset = NSEdgeInsets(top: 8, left: 8, bottom: 8, right: 8)
        layout.minimumInteritemSpacing = 8
        layout.minimumLineSpacing = 8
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
        if readNewRows() != nil {
            grid.reloadData()
        } else if refreshAppearance {
            for tile in grid.visibleItems() {
                if let index = grid.indexPath(for: tile), let row = row(at: index.item) {
                    (tile as? ResultTile)?.display(row, presentation: presentation, defaults: defaults)
                }
            }
        }

        let selected = selectedIndex
        let index = selected.map { IndexPath(item: $0, section: 0) }
        let selection = index.map { Set([$0]) } ?? []
        if grid.selectionIndexPaths != selection {
            grid.selectionIndexPaths = selection
            if !selection.isEmpty { grid.scrollToItems(at: selection, scrollPosition: .nearestVerticalEdge) }
        }
    }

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
