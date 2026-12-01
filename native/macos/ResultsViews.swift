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
            tree.moveSelection(by: offset)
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
        let next = surface(for: mode)
        activeMode = mode
        activeSurface = next
        next.scroll.frame = bounds
        next.scroll.autoresizingMask = [.width, .height]
        addSubview(next.scroll)
        next.update(presentation)
        if retainFocus { window?.makeFirstResponder(next.scroll.documentView) }
    }

    private func surface(for mode: ResultsViewMode) -> any ResultsSurface {
        if let surface = surfaces[mode] { return surface }
        let surface: any ResultsSurface
        switch mode {
        case .table, .list: surface = ResultsTable(model: model, input: input, defaults: defaults, list: mode == .list)
        case .grid: surface = ResultsGrid(model: model, input: input, defaults: defaults)
        case .tree: surface = ResultsTree(model: model, input: input, defaults: defaults)
        }
        surfaces[mode] = surface
        return surface
    }
}
