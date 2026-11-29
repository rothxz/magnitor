// The Settings window grows no wider than its panes read well: past `maxWidth` the cards stop
// widening (their 45rem column) and the window only gained empty space on the right.
//
// Exact's manifest has a minimum size but no maximum, so the module's window hatch sets it. The
// hatch hears every session's window; Settings' is the one Exact makes without a minimize button
// and with its zoom button off (Apple's Settings window, main.swift's `openWindow(named:)`), which
// the popover's and the hidden main window's are not.
import AppKit

enum SettingsWindow {
    static let maxWidth: CGFloat = 886

    static func cap(_ window: NSWindow?) {
        guard let window, window.styleMask.contains(.titled), !window.styleMask.contains(.miniaturizable),
              window.standardWindowButton(.zoomButton)?.isEnabled == false else { return }
        window.contentMaxSize = NSSize(width: maxWidth, height: CGFloat.greatestFiniteMagnitude)
        // A frame kept from before the cap (its autosave) comes back within it, its top-left kept.
        let content = window.contentRect(forFrameRect: window.frame)
        guard content.width > maxWidth else { return }
        var frame = window.frameRect(forContentRect: NSRect(x: content.minX, y: content.minY, width: maxWidth, height: content.height))
        frame.origin.y = window.frame.maxY - frame.height
        window.setFrame(frame, display: true)
    }
}
