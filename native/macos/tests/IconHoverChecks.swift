import AppKit

private final class HoverFixtureWindow: NSWindow {
    override var isKeyWindow: Bool { true }
    override var mouseLocationOutsideOfEventStream: NSPoint { NSPoint(x: 16, y: 16) }
    override var screen: NSScreen? { NSScreen.main }
}

@MainActor
func exerciseIconHoverTip() throws {
    let frame = NSRect(x: 80, y: 80, width: 32, height: 32)
    let window = HoverFixtureWindow(contentRect: frame, styleMask: .borderless, backing: .buffered, defer: false)
    let anchor = IconHoverTipAnchor(frame: NSRect(origin: .zero, size: frame.size))
    window.contentView = anchor
    anchor.message = "This file hasn’t been downloaded to this Mac."
    defer { anchor.hideTip() }
    func hover(_ type: NSEvent.EventType) throws -> NSEvent {
        guard let event = NSEvent.enterExitEvent(
            with: type, location: NSPoint(x: 16, y: 16), modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
            context: nil, eventNumber: 1, trackingNumber: 1, userData: nil
        ) else { throw WindowFailure("Could not create an icon hover event") }
        return event
    }

    let entered = try hover(.mouseEntered), exited = try hover(.mouseExited)
    anchor.mouseEntered(with: entered)
    anchor.mouseExited(with: exited)
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.25))
    try require(window.childWindows?.isEmpty != false, "Leaving the icon should cancel the tooltip")

    anchor.mouseEntered(with: entered)
    try require(window.childWindows?.isEmpty != false, "The tooltip should wait briefly")
    let deadline = Date(timeIntervalSinceNow: 0.55)
    while window.childWindows?.isEmpty != false && Date() < deadline {
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
    }
    guard let panel = window.childWindows?.first else { throw WindowFailure("The icon tooltip did not show promptly") }
    let label = panel.contentView?.subviews.compactMap { $0 as? NSTextField }.first
    try require(label?.stringValue == anchor.message && panel.ignoresMouseEvents && !panel.canBecomeKey
                && anchor.hitTest(NSPoint(x: 16, y: 16)) == nil,
                "The tooltip should display the message without taking focus or intercepting a click")

    NotificationCenter.default.post(name: NSMenu.didBeginTrackingNotification, object: NSMenu())
    try require(window.childWindows?.isEmpty != false, "Opening a menu should dismiss the tooltip")
}
