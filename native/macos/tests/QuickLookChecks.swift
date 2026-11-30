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
    guard let press = table.gestureRecognizers.first(where: { $0.delegate === table }),
          let down = NSEvent.mouseEvent(
              with: .leftMouseDown, location: location, modifierFlags: [],
              timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
              context: nil, eventNumber: 2, clickCount: 1, pressure: 1
          ) else { throw WindowFailure("Missing sustained press recognizer") }
    let point = table.convert(location, from: nil)
    try require(table.gestureRecognizer(press, shouldAttemptToRecognizeWith: down)
                && table.pressMenu(for: .ended, at: point)?.item(withTitle: "Preview") != nil
                && table.pressMenu(for: .ended, at: point) == nil,
                "A recognized hold should offer Preview exactly once")
    if table.numberOfRows > 1 {
        let nextRow = table.rect(ofRow: 1)
        try require(table.gestureRecognizer(press, shouldAttemptToRecognizeWith: down)
                    && table.pressMenu(for: .ended, at: NSPoint(x: nextRow.minX + 10, y: nextRow.midY)) == nil,
                    "A hold should never use a different row")
    }
    defer {
        if QLPreviewPanel.sharedPreviewPanelExists() { QLPreviewPanel.shared()?.close() }
    }
    menu.performActionForItem(at: 1)
    try WindowDriver(window: window).wait("Quick Look did not present the clicked file") {
        QLPreviewPanel.sharedPreviewPanelExists()
            && QLPreviewPanel.shared()?.currentPreviewItem?.previewItemURL?.resolvingSymlinksInPath()
                == expected.resolvingSymlinksInPath()
    }
}
