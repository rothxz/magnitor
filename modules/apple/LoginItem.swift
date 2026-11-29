// Open at Login: Magnitor as a login item of its own (SMAppService.mainApp, macOS 13 and later),
// listed in System Settings › General › Login Items, where the person can also turn it off.
//
// `login` without `on` reads it; with `on` it registers or unregisters first, then reads it.
// macOS may hold a new login item for the person's OK: then it is `approval`, and Login Items
// opens so they can allow it. Under the agent (tests) nothing is registered: the state is kept
// in memory, so Settings' switch can be exercised without changing the Mac's login items.
// Module.swift routes app.ts's requests here.
import Foundation
import ServiceManagement

enum LoginItem {
    // Only the agent's tests touch it, one request at a time.
    nonisolated(unsafe) private static var agentEnabled = false

    static func handle(_ on: Bool?, agent: Bool) -> [String: Any] {
        if agent {
            if let on { agentEnabled = on }
            return ["available": true, "enabled": agentEnabled, "approval": false, "error": ""]
        }
        let service = SMAppService.mainApp
        var failure = ""
        if let on {
            do {
                if on, service.status != .enabled {
                    try service.register()
                } else if !on, service.status != .notRegistered {
                    try service.unregister()
                }
            } catch {
                failure = on
                    ? "Magnitor couldn’t add itself to your login items: \(error.localizedDescription)"
                    : "Magnitor couldn’t remove itself from your login items: \(error.localizedDescription)"
            }
            if on, service.status == .requiresApproval {
                SMAppService.openSystemSettingsLoginItems()
            }
        }
        let status = service.status
        return [
            "available": true,
            "enabled": status == .enabled,
            "approval": status == .requiresApproval,
            "error": failure,
        ]
    }
}
