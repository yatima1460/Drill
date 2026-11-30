import SwiftUI

// AppKit's standard tooltips have a system-wide delay. Keep the shorter delay
// local to the cloud icon, and let mouse events reach the results table.
struct IconHoverTip: NSViewRepresentable {
    let message: String

    func makeNSView(context: Context) -> IconHoverTipAnchor {
        let view = IconHoverTipAnchor()
        view.message = message
        return view
    }

    func updateNSView(_ view: IconHoverTipAnchor, context: Context) {
        view.message = message
    }

    static func dismantleNSView(_ view: IconHoverTipAnchor, coordinator: ()) {
        view.hideTip()
    }
}

final class IconHoverTipAnchor: NSView {
    private static weak var visibleOwner: IconHoverTipAnchor?
    private var area: NSTrackingArea?
    private var pending: Timer?
    private var tip: NSPanel?

    var message = "" {
        didSet {
            guard oldValue != message else { return }
            hideTip()
            setAccessibilityHelp(message)
        }
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let area { removeTrackingArea(area) }
        let tracking = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                      owner: self, userInfo: nil)
        addTrackingArea(tracking)
        area = tracking
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        hideTip()
        let center = NotificationCenter.default
        center.removeObserver(self)
        super.viewWillMove(toWindow: newWindow)
        if let newWindow {
            center.addObserver(self, selector: #selector(dismissTip(_:)), name: NSWindow.didResignKeyNotification, object: newWindow)
            center.addObserver(self, selector: #selector(dismissTip(_:)), name: NSMenu.didBeginTrackingNotification, object: nil)
        }
    }

    override func mouseEntered(with event: NSEvent) {
        hideTip()
        pending = Timer.scheduledTimer(timeInterval: 0.2, target: self,
                                       selector: #selector(showTip(_:)), userInfo: nil, repeats: false)
    }

    override func mouseExited(with event: NSEvent) { hideTip() }

    @objc private func dismissTip(_ notification: Notification) { hideTip() }

    func hideTip() {
        pending?.invalidate()
        pending = nil
        if let tip {
            tip.parent?.removeChildWindow(tip)
            tip.orderOut(nil)
            self.tip = nil
        }
        if Self.visibleOwner === self { Self.visibleOwner = nil }
    }

    @objc private func showTip(_ timer: Timer) {
        guard timer === pending else { return }
        pending = nil
        guard let window, window.isKeyWindow, let screen = window.screen,
              visibleRect.contains(convert(window.mouseLocationOutsideOfEventStream, from: nil)) else { return }

        Self.visibleOwner?.hideTip()
        let label = NSTextField(labelWithString: message)
        label.font = .toolTipsFont(ofSize: 0)
        let inset: CGFloat = 6
        let size = NSSize(width: label.fittingSize.width + inset * 2, height: label.fittingSize.height + inset * 2)
        let anchor = window.convertToScreen(convert(bounds, to: nil))
        let screenFrame = screen.visibleFrame
        let x = min(max(anchor.minX, screenFrame.minX), screenFrame.maxX - size.width)
        let below = anchor.minY - size.height - 3
        let y = below >= screenFrame.minY ? below : anchor.maxY + 3
        let frame = NSRect(origin: NSPoint(x: x, y: y), size: size)
        let panel = NSPanel(contentRect: frame, styleMask: [.borderless, .nonactivatingPanel],
                            backing: .buffered, defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.ignoresMouseEvents = true
        let background = NSVisualEffectView(frame: NSRect(origin: .zero, size: size))
        background.material = .toolTip
        background.state = .active
        background.wantsLayer = true
        background.layer?.cornerRadius = 5
        background.layer?.masksToBounds = true
        label.frame = background.bounds.insetBy(dx: inset, dy: inset)
        background.addSubview(label)
        panel.contentView = background
        window.addChildWindow(panel, ordered: .above)
        panel.orderFront(nil)
        tip = panel
        Self.visibleOwner = self
    }
}
