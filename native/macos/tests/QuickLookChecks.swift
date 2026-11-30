import AppKit
import QuickLookUI

@MainActor
func checkNativeQuickLook(window: NSWindow, expected: URL) throws {
    guard let content = window.contentView, let table = resultsTable(in: content) as? NativeResultsTable,
          table.numberOfRows > 0 else { throw WindowFailure("No result row to preview") }
    let row = table.rect(ofRow: 0)
    let location = table.convert(NSPoint(x: row.minX + 10, y: row.midY), to: nil)
    guard let event = NSEvent.mouseEvent(
        with: .rightMouseDown, location: location, modifierFlags: [],
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, eventNumber: 1, clickCount: 1, pressure: 1
    ), let menu = table.menu(for: event), menu.items.count > 1,
       menu.items[1].title == "Preview" else { throw WindowFailure("Missing row preview menu item") }
    func mouseEvent(_ type: NSEvent.EventType, at point: NSPoint = location) throws -> NSEvent {
        guard let event = NSEvent.mouseEvent(
            with: type, location: point, modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
            context: nil, eventNumber: 2, clickCount: 1, pressure: type == .leftMouseUp ? 0 : 1
        ) else { throw WindowFailure("Could not construct a primary button event") }
        return event
    }
    func previewIsVisible() -> Bool {
        QLPreviewPanel.sharedPreviewPanelExists() && QLPreviewPanel.shared()?.isVisible == true
    }
    func requirePreview(_ message: String) throws {
        try WindowDriver(window: window).wait(message) {
            previewIsVisible()
                && QLPreviewPanel.shared()?.currentPreviewItem?.previewItemURL?.resolvingSymlinksInPath()
                    == expected.resolvingSymlinksInPath()
        }
    }
    defer {
        if QLPreviewPanel.sharedPreviewPanelExists() { QLPreviewPanel.shared()?.close() }
    }
    menu.performActionForItem(at: 1)
    try requirePreview("The Preview menu did not present the clicked file")
    QLPreviewPanel.shared()?.close()
    try WindowDriver(window: window).wait("Quick Look did not close") { !previewIsVisible() }

    func click(draggingTo end: NSPoint? = nil) throws {
        if let end { NSApp.postEvent(try mouseEvent(.leftMouseDragged, at: end), atStart: false) }
        NSApp.postEvent(try mouseEvent(.leftMouseUp, at: end ?? location), atStart: false)
        table.mouseDown(with: try mouseEvent(.leftMouseDown))
        while let leftover = NSApp.nextEvent(matching: [.leftMouseUp, .leftMouseDragged],
                                              until: Date(), inMode: .default, dequeue: true) {
            if leftover.type == .leftMouseUp { table.mouseUp(with: leftover) }
        }
    }

    let preview = table.previewRow
    var gestureURLs: [URL] = []
    table.previewRow = { url in
        gestureURLs.append(url)
        preview?(url)
    }
    defer { table.previewRow = preview }
    try click()
    try click(draggingTo: NSPoint(x: location.x + 24, y: location.y))
    try require(gestureURLs.isEmpty, "A quick click or drag should not open Quick Look")
    table.mouseDown(with: try mouseEvent(.leftMouseDown))
    try require(gestureURLs == [expected], "A sustained press should preview the held file once: \(gestureURLs)")
    try requirePreview("A sustained primary press did not preview the held file before release")
    table.mouseUp(with: try mouseEvent(.leftMouseUp))
}
