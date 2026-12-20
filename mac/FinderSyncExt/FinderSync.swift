import Cocoa
import FinderSync
import Foundation
import CoreGraphics

/// Menu-item payload kept as a real NSObject so it survives the
/// representedObject round-trip reliably inside the extension host.
final class FolderNoteMenuPayload: NSObject {
    let path: String
    let isBackground: Bool
    init(path: String, isBackground: Bool) {
        self.path = path
        self.isBackground = isBackground
    }
}

final class FolderNoteFinderSync: FIFinderSync {
    private let appGroupID = "group.com.foldernote.shared"
    private let badgeID = "foldernote.hasNote"
    private let triggerKey = "FNShortcutTrigger"
    private var notedPathsCache = Set<String>()
    private var lastMenuPath: String?
    private var lastMenuIsBackground: Bool = false

    override init() {
        super.init()
        let controller = FIFinderSyncController.default()
        // Monitor the whole filesystem so every folder gets FolderNote menu items & badges.
        controller.directoryURLs = [URL(fileURLWithPath: "/")]
        if let badgeImage = NSImage(systemSymbolName: "note.text", accessibilityDescription: "Has FolderNote") {
            badgeImage.isTemplate = true
            controller.setBadgeImage(badgeImage, label: "FolderNote", forBadgeIdentifier: badgeID)
        }
        NSLog("FNSYNC init: directoryURLs=%@", controller.directoryURLs.description)
    }

    // MARK: - Shortcut configuration

    /// Reads the user's chosen trigger written by the FolderNote app settings/onboarding.
    private var shortcutTrigger: String {
        // The app mirrors the chosen trigger into the shared App Group container
        // as a plain text file (reading UserDefaults(suiteName:) from an ad-hoc
        // signed sandboxed extension logs cfprefsd errors and returns nil).
        if let dir = FileManager.default
            .containerURL(forSecurityApplicationGroupIdentifier: appGroupID) {
            let url = dir.appendingPathComponent("shortcut-trigger.txt")
            if let raw = try? String(contentsOf: url, encoding: .utf8) {
                let v = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if !v.isEmpty { return v }
            }
        }
        let standardValue = UserDefaults.standard.string(forKey: triggerKey) ?? "always"
        let value = standardValue.lowercased()
        return value.isEmpty ? "always" : value
    }

    private func triggerSatisfied() -> Bool {
        switch shortcutTrigger {
        case "always":
            return true
        case "q":
            // Physical Q key (keycode 12) held down with the right-click.
            return CGEventSource.keyState(.combinedSessionState, key: CGKeyCode(12))
        case "option":
            return NSEvent.modifierFlags.contains(.option)
        case "control":
            return NSEvent.modifierFlags.contains(.control)
        case "command":
            return NSEvent.modifierFlags.contains(.command)
        case "shift":
            return NSEvent.modifierFlags.contains(.shift)
        default:
            return true
        }
    }

    override func requestBadgeIdentifier(for url: URL) {
        let path = url.standardizedFileURL.path
        if notedPathsCache.contains(path) || hasNoteIPC(paths: [path]).first == true {
            notedPathsCache.insert(path)
            FIFinderSyncController.default().setBadgeIdentifier(badgeID, for: url)
        } else {
            FIFinderSyncController.default().setBadgeIdentifier("", for: url)
        }
    }

    override var toolbarItemName: String { "FolderNote" }
    override var toolbarItemToolTip: String { "Add or edit FolderNote" }
    override var toolbarItemImage: NSImage {
        let img = NSImage(systemSymbolName: "note.text", accessibilityDescription: "FolderNote") ?? NSImage()
        img.isTemplate = true
        return img
    }

    private var triggerHint: String? {
        switch shortcutTrigger {
        case "q": return "Q + Right-click"
        case "option": return "Option + Right-click"
        case "control": return "Control + Right-click"
        case "command": return "Command + Right-click"
        case "shift": return "Shift + Right-click"
        default: return nil
        }
    }

    override func menu(for menuKind: FIMenuKind) -> NSMenu? {
        guard menuKind == .contextualMenuForItems || menuKind == .contextualMenuForContainer else { return nil }
        let targetURL = (menuKind == .contextualMenuForContainer)
            ? FIFinderSyncController.default().targetedURL()
            : FIFinderSyncController.default().selectedItemURLs()?.first
        guard let url = targetURL else { return nil }
        let path = url.standardizedFileURL.path
        let hasNote = notedPathsCache.contains(path) || hasNoteIPC(paths: [path]).first == true
        if hasNote {
            notedPathsCache.insert(path)
        }
        let menu = NSMenu(title: "FolderNote")
        var title = hasNote ? "Edit FolderNote" : "Add FolderNote"
        // Always show the item; if a hold-key shortcut is configured, include it as a hint
        // when the key is not currently held.
        if !triggerSatisfied(), let hint = triggerHint {
            title = "\(title) (\(hint))"
        }
        NSLog("FNSYNC menu kind=%@ path=%@ hasNote=%d trigger=%@ title=%@", String(describing: menuKind), path, hasNote ? 1 : 0, shortcutTrigger, title)
        let item = NSMenuItem(
            title: title,
            action: #selector(handleEditNote(_:)),
            keyEquivalent: ""
        )
        item.target = self
        let isBackground = menuKind == .contextualMenuForContainer
        lastMenuPath = path
        lastMenuIsBackground = isBackground
        item.representedObject = FolderNoteMenuPayload(
            path: path,
            isBackground: isBackground
        )
        if let icon = NSImage(systemSymbolName: "note.text", accessibilityDescription: nil) {
            icon.isTemplate = true
            item.image = icon
        }
        menu.addItem(item)
        return menu
    }

    @objc private func handleEditNote(_ sender: NSMenuItem) {
        let controller = FIFinderSyncController.default()
        let path: String
        let isBackground: Bool
        if let payload = sender.representedObject as? FolderNoteMenuPayload {
            path = payload.path
            isBackground = payload.isBackground
        } else if let selected = controller.selectedItemURLs()?.first {
            path = selected.standardizedFileURL.path
            isBackground = false
            NSLog("FNSYNC handleEditNote: recovered selected item path=%@", path)
        } else if let cached = lastMenuPath {
            path = cached
            isBackground = lastMenuIsBackground
            NSLog("FNSYNC handleEditNote: recovered cached menu path=%@ background=%d", path, isBackground ? 1 : 0)
        } else if let target = controller.targetedURL() {
            path = target.standardizedFileURL.path
            isBackground = true
            NSLog("FNSYNC handleEditNote: recovered targetedURL path=%@", path)
        } else {
            NSLog("FNSYNC handleEditNote: no path available (representedObject=%@)", String(describing: sender.representedObject))
            return
        }
        NSLog("FNSYNC handleEditNote path=%@ background=%d", path, isBackground ? 1 : 0)
        // Prefer the instant native floating Quick Note panel inside fn-agent.
        // Only write pending-open.json and launch the full Tauri app if fn-agent is offline.
        let ipcResp = sendIPC(payload: [
            "type": "open_editor",
            "path": path,
            "is_background_click": isBackground,
        ])
        NSLog("FNSYNC open_editor IPC response=%@", ipcResp.map { String(describing: $0) } ?? "nil")
        let handledByAgent = (ipcResp?["type"] as? String) == "ack"
        if !handledByAgent {
            let wrote = writePendingOpen(path: path, isBackground: isBackground)
            NSLog("FNSYNC fallback openApp (wrote pending=%d)", wrote ? 1 : 0)
            openApp()
        }
    }

    private func writePendingOpen(path: String, isBackground: Bool) -> Bool {
        guard let dir = FileManager.default
            .containerURL(forSecurityApplicationGroupIdentifier: appGroupID) else {
            NSLog("FNSYNC writePendingOpen: no app group containerURL")
            return false
        }
        let url = dir.appendingPathComponent("pending-open.json")
        let payload: [String: Any] = ["path": path, "is_background_click": isBackground]
        do {
            let data = try JSONSerialization.data(withJSONObject: payload)
            try data.write(to: url, options: .atomic)
            NSLog("FNSYNC writePendingOpen wrote %@", url.path)
            return true
        } catch {
            NSLog("FNSYNC writePendingOpen FAILED %@: %@", url.path, String(describing: error))
            return false
        }
    }

    private func openApp() {
        if let appURL = NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.foldernote.app") {
            let config = NSWorkspace.OpenConfiguration()
            config.activates = true
            NSWorkspace.shared.openApplication(at: appURL, configuration: config) { _, error in
                if let error = error {
                    NSLog("FNSYNC openApplication error: %@", String(describing: error))
                } else {
                    NSLog("FNSYNC openApplication completed")
                }
            }
        } else if let url = URL(string: "foldernote://open") {
            NSLog("FNSYNC openApplication fallback url")
            NSWorkspace.shared.open(url)
        } else {
            NSLog("FNSYNC openApplication: app not found")
        }
    }

    private func hasNoteIPC(paths: [String]) -> [Bool] {
        guard let resp = sendIPC(payload: ["type": "has_note", "paths": paths]),
              let present = resp["present"] as? [Bool] else {
            return paths.map { _ in false }
        }
        return present
    }

    private func socketCandidates() -> [String] {
        var paths: [String] = []
        if let group = FileManager.default
            .containerURL(forSecurityApplicationGroupIdentifier: appGroupID) {
            paths.append(group.appendingPathComponent("foldernote.sock").path)
        }
        // Fallback for ad-hoc / local builds where the App Group container is unavailable.
        paths.append("/tmp/foldernote.sock")
        return paths
    }

    @discardableResult
    private func sendIPC(payload: [String: Any]) -> [String: Any]? {
        for path in socketCandidates() {
            if let resp = sendIPC(payload: payload, socketPath: path) {
                return resp
            }
            NSLog("FNSYNC sendIPC failed for socket %@", path)
        }
        return nil
    }

    private func sendIPC(payload: [String: Any], socketPath path: String) -> [String: Any]? {
        guard let body = try? JSONSerialization.data(withJSONObject: payload) else { return nil }
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        defer { close(fd) }
        var timeout = timeval(tv_sec: 0, tv_usec: 100_000)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))
        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let bytes = path.utf8CString
        guard bytes.count <= MemoryLayout.size(ofValue: addr.sun_path) else { return nil }
        withUnsafeMutablePointer(to: &addr.sun_path.0) { ptr in
            bytes.withUnsafeBufferPointer { buf in ptr.update(from: buf.baseAddress!, count: buf.count) }
        }
        let ok = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard ok == 0 else { return nil }
        var lenLE = UInt32(body.count).littleEndian
        guard withUnsafeBytes(of: &lenLE, { write(fd, $0.baseAddress, 4) }) == 4 else { return nil }
        guard body.withUnsafeBytes({ write(fd, $0.baseAddress, body.count) }) == body.count else { return nil }
        var respLenLE: UInt32 = 0
        guard withUnsafeMutableBytes(of: &respLenLE, { read(fd, $0.baseAddress, 4) }) == 4 else { return nil }
        let respLen = Int(UInt32(littleEndian: respLenLE))
        guard respLen > 0 && respLen <= 4_194_304 else { return nil }
        var respData = Data(count: respLen)
        guard respData.withUnsafeMutableBytes({ read(fd, $0.baseAddress, respLen) }) == respLen else { return nil }
        return (try? JSONSerialization.jsonObject(with: respData)) as? [String: Any]
    }
}
