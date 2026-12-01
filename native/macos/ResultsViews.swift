import SwiftUI

enum ResultsViewMode: String, CaseIterable {
    case table = "Table"
    case grid = "Grid"
    case list = "List"
    case tree = "Tree"
}

@MainActor
protocol ResultsSurface: AnyObject {
    var scroll: NSScrollView { get }
    func update(_ presentation: ResultPresentation)
}

@MainActor
class FlatResults: NSObject {
    let model: SearchModel
    let defaults: UserDefaults
    private(set) var rows: [SearchRow] = []
    private var revision: UInt?
    var presentation: ResultPresentation?
    var applying = false

    init(model: SearchModel, defaults: UserDefaults) {
        self.model = model
        self.defaults = defaults
    }

    func readNewRows() -> [SearchRow]? {
        guard revision != model.rowsRevision else { return nil }
        let previous = rows
        rows = model.rows
        revision = model.rowsRevision
        return previous
    }

    func discardRows() {
        rows.removeAll()
        revision = nil
    }

    func row(at index: Int) -> SearchRow? { rows.indices.contains(index) ? rows[index] : nil }

    var selectedIndex: Int? {
        model.selection.flatMap { path in rows.firstIndex { $0.path == path } }
    }
}

struct ResultsViews: NSViewRepresentable {
    @ObservedObject var model: SearchModel
    let appearance: ResultAppearance
    let defaults: UserDefaults
    let preview: (URL) -> Void

    func makeNSView(context: Context) -> ResultsHost {
        ResultsHost(model: model, defaults: defaults, preview: preview)
    }

    func updateNSView(_ host: ResultsHost, context: Context) {
        host.update(appearance)
    }
}

final class ResultsHost: NSView {
    private let model: SearchModel
    private let defaults: UserDefaults
    private let input: ResultInput
    private var activeMode: ResultsViewMode?
    private var activeSurface: (any ResultsSurface)?
    private let treeDisclosure = TreeDisclosure()
    private var surfaces: [ResultsViewMode: any ResultsSurface] = [:]
    private var query: String?
    private var isApps = false
    private var highlight: ResultNameHighlight?

    init(model: SearchModel, defaults: UserDefaults, preview: @escaping (URL) -> Void) {
        self.model = model
        self.defaults = defaults
        input = ResultInput(model: model, preview: preview)
        super.init(frame: .zero)
    }

    required init?(coder: NSCoder) { fatalError("ResultsHost is created programmatically") }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        (window as? MainSearchWindow)?.moveResultsSelection = { [weak self] offset in
            self?.moveSelection(by: offset)
        }
    }

    private func moveSelection(by offset: Int) {
        if let tree = activeSurface as? ResultsTree {
            tree.moveSearchFieldSelection(by: offset)
        } else {
            model.moveSelection(by: offset)
        }
    }

    func update(_ appearance: ResultAppearance) {
        let apps = model.mode == .apps
        if query?.utf8.elementsEqual(model.query.utf8) != true || isApps != apps {
            query = model.query
            isApps = apps
            highlight = nil
        }
        if appearance.highlightsNames && highlight == nil {
            highlight = ResultNameHighlight(query: model.query, apps: apps)
        }

        let presentation = ResultPresentation(appearance: appearance, highlight: appearance.highlightsNames ? highlight : nil)
        let mode = model.resultsView
        if mode == activeMode {
            activeSurface?.update(presentation)
            return
        }

        // Preserve the results responder only when it owned focus at the time
        // of the switch. Invoking View from the search field leaves it editing.
        let responder = window?.firstResponder as? NSView
        let retainFocus = activeSurface.map { responder?.isDescendant(of: $0.scroll) == true } ?? false
        activeSurface?.scroll.removeFromSuperview()
        (activeSurface as? FlatResults)?.discardRows()
        if activeMode == .tree {
            model.onRowsChanged = nil
            surfaces[.tree] = nil
        }
        let next = surface(for: mode)
        activeMode = mode
        activeSurface = next
        next.scroll.frame = bounds
        next.scroll.autoresizingMask = [.width, .height]
        addSubview(next.scroll)
        next.update(presentation)
        (next as? ResultsTree)?.start()
        if retainFocus { window?.makeFirstResponder(next.scroll.documentView) }
    }

    private func surface(for mode: ResultsViewMode) -> any ResultsSurface {
        if let surface = surfaces[mode] { return surface }
        let surface: any ResultsSurface
        switch mode {
        case .table, .list: surface = ResultsTable(model: model, input: input, defaults: defaults, list: mode == .list)
        case .grid: surface = ResultsGrid(model: model, input: input, defaults: defaults)
        case .tree:
            surface = ResultsTree(model: model, input: input, defaults: defaults, disclosure: treeDisclosure)
        }
        surfaces[mode] = surface
        return surface
    }
}
