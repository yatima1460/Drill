import AppKit

// The file under a click may change before the next click arrives, and a
// context menu continues to act on the file that originally opened it.
@MainActor
final class ResultInput {
    private var firstClickPath: Data?
    private weak var firstClickView: NSView?
    private let model: SearchModel
    var preview: (URL) -> Void

    init(model: SearchModel, preview: @escaping (URL) -> Void) {
        self.model = model
        self.preview = preview
    }

    func mouseDown(_ event: NSEvent, in view: NSView, rowAt: (NSPoint) -> SearchRow?,
                   selectAt: (NSPoint) -> Void, forward: () -> Void) {
        let start = view.convert(event.locationInWindow, from: nil)
        let result = rowAt(start)
        if let result, let window = view.window, let location = heldLocation(event, in: window) {
            let point = view.convert(location, from: nil)
            if rowAt(point)?.path == result.path {
                firstClickPath = nil
                selectAt(point)
                preview(result.url)
                return
            }
        }
        if event.clickCount == 1 {
            firstClickPath = result?.path
            firstClickView = view
        }
        forward()
        if event.clickCount == 2, let result, firstClickView === view, firstClickPath == result.path {
            model.open(row: result)
        }
    }

    func mouseDown(_ event: NSEvent, in table: NSTableView,
                   rowAtIndex: (Int) -> SearchRow?, forward: () -> Void) {
        mouseDown(event, in: table, rowAt: { rowAtIndex(table.row(at: $0)) }, selectAt: {
            table.selectRowIndexes(IndexSet(integer: table.row(at: $0)), byExtendingSelection: false)
        }, forward: forward)
    }

    func menu(for event: NSEvent, in table: NSTableView, rowAtIndex: (Int) -> SearchRow?) -> NSMenu? {
        let index = table.row(at: table.convert(event.locationInWindow, from: nil))
        guard let result = rowAtIndex(index) else { return nil }
        table.selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
        return menu(for: result)
    }

    func menu(for row: SearchRow) -> NSMenu {
        ResultActions().makeMenu(for: row, model: model, preview: preview)
    }

    func open(_ row: SearchRow?) {
        if let row { model.open(row: row) }
    }

    private func heldLocation(_ event: NSEvent, in window: NSWindow) -> NSPoint? {
        guard event.clickCount == 1,
              event.modifierFlags.intersection([.control, .shift, .option, .command]).isEmpty else { return nil }
        // AppKit tracks the primary button inside mouseDown. Check for a hold
        // first and leave ordinary releases and drags queued for AppKit.
        let deadline = Date(timeIntervalSinceNow: 0.5)
        let events: NSEvent.EventTypeMask = [.leftMouseUp, .leftMouseDragged]
        let start = event.locationInWindow
        var location = start
        while let next = window.nextEvent(matching: events, until: deadline, inMode: .eventTracking, dequeue: false) {
            guard next.type == .leftMouseDragged else { return nil }
            location = next.locationInWindow
            guard hypot(location.x - start.x, location.y - start.y) <= 4 else { return nil }
            _ = window.nextEvent(matching: events, until: deadline, inMode: .eventTracking, dequeue: true)
        }
        return location
    }
}
